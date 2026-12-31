//! Minimal read-only Codex TOML extraction for `[mcp_servers.<name>]`.
//!
//! This is intentionally not a general TOML object model. Only the supported
//! MCP fields (`command`, `args`, `cwd`, `env` and the `env` subtable) are
//! materialized, and only for conversion into the existing privacy-safe JSON
//! analyzer. All other top-level keys/tables and unknown server fields are
//! skipped lexically: their values never enter a model, an error, or a log.

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use vibecheck_core::{CancellationToken, McpCheck, McpCheckKind, McpCheckOutcome};

use super::analyzer::{analyze_server, display_safe, finish_report_for_format};
use super::{McpAnalysisError, McpEnvironmentProbe};
use crate::process::ExecutableResolver;

const UNSUPPORTED_MULTILINE: &str = "MCP 受支持字段中的多行字符串超出最小只读解析器范围";
const UNTERMINATED_STRING: &str = "字符串未闭合";
const INVALID_ESCAPE: &str = "字符串包含无效转义";
const INVALID_STRING_CONTROL: &str = "字符串包含未转义的控制字符";
const INVALID_KEY: &str = "键名语法无效";
const MISSING_EQUALS: &str = "键名后缺少等号";
const MISSING_VALUE: &str = "等号后缺少值";
const UNTERMINATED_ARRAY: &str = "数组未闭合";
const ARRAY_DELIMITER: &str = "数组缺少逗号或右方括号";
const UNTERMINATED_INLINE: &str = "内联表未闭合";
const INLINE_DELIMITER: &str = "内联表缺少逗号、等号或右花括号";
const UNEXPECTED_AFTER_VALUE: &str = "值之后存在意外内容";
const INVALID_HEADER: &str = "TOML 表头语法无效";
const DUPLICATE_MCP_KEY: &str = "出现重复的 MCP 字段或表定义";
const UNSUPPORTED_MCP_SHAPE: &str =
    "该 MCP 表结构超出最小只读解析器范围（请使用 [mcp_servers.<name>] 与 env 表/内联表）";
const MAX_TOML_NESTING_DEPTH: usize = 32;
const NESTING_TOO_DEEP: &str = "嵌套层级超过最小只读解析器上限";

#[derive(Clone, Debug)]
struct TomlError {
    line: usize,
    column: usize,
    reason: &'static str,
}

struct Cursor<'a> {
    source: &'a str,
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(source: &'a str) -> Self {
        Self { source, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.source[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let character = self.peek()?;
        self.pos += character.len_utf8();
        Some(character)
    }

    fn starts_with(&self, text: &str) -> bool {
        self.rest().starts_with(text)
    }

    fn error(&self, reason: &'static str) -> TomlError {
        self.error_at(self.pos, reason)
    }

    fn error_at(&self, position: usize, reason: &'static str) -> TomlError {
        let prefix = &self.source[..position.min(self.source.len())];
        let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
        let column = prefix
            .rsplit('\n')
            .next()
            .unwrap_or_default()
            .chars()
            .count()
            + 1;
        TomlError {
            line,
            column,
            reason,
        }
    }

    fn skip_space_tab(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.bump();
        }
    }

    fn skip_comment(&mut self) {
        while let Some(character) = self.peek() {
            if character == '\n' {
                break;
            }
            self.bump();
        }
    }

    fn consume_newline(&mut self) -> bool {
        match self.peek() {
            Some('\r') => {
                self.bump();
                if self.peek() == Some('\n') {
                    self.bump();
                }
                true
            }
            Some('\n') => {
                self.bump();
                true
            }
            _ => false,
        }
    }

    fn skip_ws_comments_newlines(&mut self) {
        loop {
            while matches!(self.peek(), Some(' ' | '\t' | '\r' | '\n')) {
                self.bump();
            }
            if self.peek() == Some('#') {
                self.skip_comment();
            } else {
                break;
            }
        }
    }
}

fn finish_statement(cursor: &mut Cursor<'_>) -> Result<(), TomlError> {
    cursor.skip_space_tab();
    if cursor.peek() == Some('#') {
        cursor.skip_comment();
    }
    if cursor.consume_newline() || cursor.peek().is_none() {
        Ok(())
    } else {
        Err(cursor.error(UNEXPECTED_AFTER_VALUE))
    }
}

fn parse_hex_escape(cursor: &mut Cursor<'_>, digits: usize) -> Result<char, TomlError> {
    let mut value = 0_u32;
    for _ in 0..digits {
        let character = cursor.bump().ok_or_else(|| cursor.error(INVALID_ESCAPE))?;
        let digit = character
            .to_digit(16)
            .ok_or_else(|| cursor.error(INVALID_ESCAPE))?;
        value = value
            .checked_mul(16)
            .and_then(|value| value.checked_add(digit))
            .ok_or_else(|| cursor.error(INVALID_ESCAPE))?;
    }
    char::from_u32(value).ok_or_else(|| cursor.error(INVALID_ESCAPE))
}

fn parse_single_line_string(cursor: &mut Cursor<'_>) -> Result<String, TomlError> {
    if cursor.starts_with("\"\"\"") || cursor.starts_with("'''") {
        return Err(cursor.error(UNSUPPORTED_MULTILINE));
    }
    match cursor.peek() {
        Some('"') => parse_basic_string(cursor),
        Some('\'') => parse_literal_string(cursor),
        _ => Err(cursor.error(MISSING_VALUE)),
    }
}

fn parse_basic_string(cursor: &mut Cursor<'_>) -> Result<String, TomlError> {
    cursor.bump();
    let mut output = String::new();
    loop {
        let character = cursor
            .bump()
            .ok_or_else(|| cursor.error(UNTERMINATED_STRING))?;
        match character {
            '"' => return Ok(output),
            '\n' | '\r' => return Err(cursor.error(UNTERMINATED_STRING)),
            '\\' => {
                let escaped = cursor.bump().ok_or_else(|| cursor.error(INVALID_ESCAPE))?;
                match escaped {
                    'b' => output.push('\u{0008}'),
                    't' => output.push('\t'),
                    'n' => output.push('\n'),
                    'f' => output.push('\u{000c}'),
                    'r' => output.push('\r'),
                    '"' => output.push('"'),
                    '\\' => output.push('\\'),
                    'u' => output.push(parse_hex_escape(cursor, 4)?),
                    'U' => output.push(parse_hex_escape(cursor, 8)?),
                    _ => return Err(cursor.error(INVALID_ESCAPE)),
                }
            }
            character if character.is_control() && character != '\t' => {
                return Err(cursor.error(INVALID_STRING_CONTROL));
            }
            _ => output.push(character),
        }
    }
}

fn parse_literal_string(cursor: &mut Cursor<'_>) -> Result<String, TomlError> {
    cursor.bump();
    let mut output = String::new();
    loop {
        let character = cursor
            .bump()
            .ok_or_else(|| cursor.error(UNTERMINATED_STRING))?;
        match character {
            '\'' => return Ok(output),
            '\n' | '\r' => return Err(cursor.error(UNTERMINATED_STRING)),
            character if character.is_control() && character != '\t' => {
                return Err(cursor.error(INVALID_STRING_CONTROL));
            }
            _ => output.push(character),
        }
    }
}

fn parse_key_segment(cursor: &mut Cursor<'_>) -> Result<String, TomlError> {
    cursor.skip_space_tab();
    match cursor.peek() {
        Some('"') => parse_basic_string(cursor),
        Some('\'') => parse_literal_string(cursor),
        Some(character) if is_bare_key_char(character) => {
            let mut segment = String::new();
            while let Some(character) = cursor.peek() {
                if !is_bare_key_char(character) {
                    break;
                }
                segment.push(character);
                cursor.bump();
            }
            Ok(segment)
        }
        _ => Err(cursor.error(INVALID_KEY)),
    }
}

fn is_bare_key_char(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '-')
}

fn parse_key_path(cursor: &mut Cursor<'_>) -> Result<Vec<String>, TomlError> {
    let mut path = Vec::new();
    loop {
        path.push(parse_key_segment(cursor)?);
        cursor.skip_space_tab();
        if cursor.peek() == Some('.') {
            cursor.bump();
        } else {
            break;
        }
    }
    Ok(path)
}

fn skip_generic_multiline_basic(cursor: &mut Cursor<'_>) -> Result<(), TomlError> {
    cursor.pos += 3;
    loop {
        let Some(character) = cursor.bump() else {
            return Err(cursor.error(UNTERMINATED_STRING));
        };
        match character {
            '\\' => {
                if cursor.bump().is_none() {
                    return Err(cursor.error(UNTERMINATED_STRING));
                }
            }
            '"' => {
                let mut quotes = 1_usize;
                while cursor.peek() == Some('"') {
                    cursor.bump();
                    quotes += 1;
                }
                if quotes >= 3 {
                    return Ok(());
                }
            }
            _ => {}
        }
    }
}

fn skip_generic_multiline_literal(cursor: &mut Cursor<'_>) -> Result<(), TomlError> {
    cursor.pos += 3;
    loop {
        let Some(character) = cursor.bump() else {
            return Err(cursor.error(UNTERMINATED_STRING));
        };
        if character == '\'' {
            let mut quotes = 1_usize;
            while cursor.peek() == Some('\'') {
                cursor.bump();
                quotes += 1;
            }
            if quotes >= 3 {
                return Ok(());
            }
        }
    }
}

fn skip_generic_basic(cursor: &mut Cursor<'_>) -> Result<(), TomlError> {
    cursor.bump();
    loop {
        let character = cursor
            .bump()
            .ok_or_else(|| cursor.error(UNTERMINATED_STRING))?;
        match character {
            '"' => return Ok(()),
            '\n' | '\r' => return Err(cursor.error(UNTERMINATED_STRING)),
            '\\' => {
                if cursor.bump().is_none() {
                    return Err(cursor.error(UNTERMINATED_STRING));
                }
            }
            _ => {}
        }
    }
}

fn skip_generic_literal(cursor: &mut Cursor<'_>) -> Result<(), TomlError> {
    cursor.bump();
    loop {
        let character = cursor
            .bump()
            .ok_or_else(|| cursor.error(UNTERMINATED_STRING))?;
        match character {
            '\'' => return Ok(()),
            '\n' | '\r' => return Err(cursor.error(UNTERMINATED_STRING)),
            _ => {}
        }
    }
}

fn skip_bare_token(cursor: &mut Cursor<'_>) -> Result<(), TomlError> {
    let start = cursor.pos;
    while let Some(character) = cursor.peek() {
        if character.is_whitespace() || matches!(character, ',' | ']' | '}' | '#') {
            break;
        }
        cursor.bump();
    }
    if cursor.pos == start {
        Err(cursor.error(MISSING_VALUE))
    } else {
        Ok(())
    }
}

/// Skips an arbitrary TOML value without retaining its text.
fn skip_generic_value(cursor: &mut Cursor<'_>, depth: usize) -> Result<(), TomlError> {
    if depth > MAX_TOML_NESTING_DEPTH {
        return Err(cursor.error(NESTING_TOO_DEEP));
    }
    cursor.skip_space_tab();
    if cursor.starts_with("\"\"\"") {
        return skip_generic_multiline_basic(cursor);
    }
    if cursor.starts_with("'''") {
        return skip_generic_multiline_literal(cursor);
    }
    match cursor.peek() {
        Some('"') => skip_generic_basic(cursor),
        Some('\'') => skip_generic_literal(cursor),
        Some('[') => skip_generic_array(cursor, depth + 1),
        Some('{') => skip_generic_inline_table(cursor, depth + 1),
        Some(_) => skip_bare_token(cursor),
        None => Err(cursor.error(MISSING_VALUE)),
    }
}

fn skip_generic_array(cursor: &mut Cursor<'_>, depth: usize) -> Result<(), TomlError> {
    if cursor.peek() != Some('[') {
        return Err(cursor.error(MISSING_VALUE));
    }
    cursor.bump();
    loop {
        cursor.skip_ws_comments_newlines();
        if cursor.peek() == Some(']') {
            cursor.bump();
            return Ok(());
        }
        if cursor.peek().is_none() {
            return Err(cursor.error(UNTERMINATED_ARRAY));
        }
        skip_generic_value(cursor, depth)?;
        cursor.skip_ws_comments_newlines();
        match cursor.peek() {
            Some(',') => {
                cursor.bump();
            }
            Some(']') => {
                cursor.bump();
                return Ok(());
            }
            _ => return Err(cursor.error(ARRAY_DELIMITER)),
        }
    }
}

fn skip_generic_inline_table(cursor: &mut Cursor<'_>, depth: usize) -> Result<(), TomlError> {
    if cursor.peek() != Some('{') {
        return Err(cursor.error(MISSING_VALUE));
    }
    cursor.bump();
    loop {
        cursor.skip_ws_comments_newlines();
        if cursor.peek() == Some('}') {
            cursor.bump();
            return Ok(());
        }
        if cursor.peek().is_none() {
            return Err(cursor.error(UNTERMINATED_INLINE));
        }
        let _ = parse_key_path(cursor)?;
        cursor.skip_space_tab();
        if cursor.peek() != Some('=') {
            return Err(cursor.error(INLINE_DELIMITER));
        }
        cursor.bump();
        cursor.skip_ws_comments_newlines();
        skip_generic_value(cursor, depth)?;
        cursor.skip_ws_comments_newlines();
        match cursor.peek() {
            Some(',') => {
                cursor.bump();
            }
            Some('}') => {
                cursor.bump();
                return Ok(());
            }
            _ => return Err(cursor.error(INLINE_DELIMITER)),
        }
    }
}

fn bare_placeholder(token: &str) -> Value {
    if matches!(token, "true" | "false") {
        Value::Bool(false)
    } else if token.parse::<i64>().is_ok()
        || token.parse::<u64>().is_ok()
        || token.parse::<f64>().is_ok()
    {
        Value::from(0_i64)
    } else {
        Value::Object(Map::new())
    }
}

/// Parses a value that is invalid for the target field (or a non-string array
/// element) into a type-preserving placeholder. String contents are discarded.
fn parse_placeholder_value(cursor: &mut Cursor<'_>, depth: usize) -> Result<Value, TomlError> {
    if depth > MAX_TOML_NESTING_DEPTH {
        return Err(cursor.error(NESTING_TOO_DEEP));
    }
    cursor.skip_space_tab();
    if cursor.starts_with("\"\"\"") || cursor.starts_with("'''") {
        return Err(cursor.error(UNSUPPORTED_MULTILINE));
    }
    match cursor.peek() {
        Some('"') | Some('\'') => {
            if cursor.peek() == Some('"') {
                skip_generic_basic(cursor)?;
            } else {
                skip_generic_literal(cursor)?;
            }
            Ok(Value::String(String::new()))
        }
        Some('[') => {
            skip_generic_array(cursor, depth + 1)?;
            Ok(Value::Array(Vec::new()))
        }
        Some('{') => {
            skip_generic_inline_table(cursor, depth + 1)?;
            Ok(Value::Object(Map::new()))
        }
        Some(_) => {
            let start = cursor.pos;
            skip_bare_token(cursor)?;
            let token = &cursor.source[start..cursor.pos];
            Ok(bare_placeholder(token))
        }
        None => Err(cursor.error(MISSING_VALUE)),
    }
}

fn parse_string_or_placeholder(cursor: &mut Cursor<'_>) -> Result<Value, TomlError> {
    cursor.skip_space_tab();
    if cursor.starts_with("\"\"\"") || cursor.starts_with("'''") {
        return Err(cursor.error(UNSUPPORTED_MULTILINE));
    }
    match cursor.peek() {
        Some('"') | Some('\'') => Ok(Value::String(parse_single_line_string(cursor)?)),
        _ => parse_placeholder_value(cursor, 0),
    }
}

fn parse_args_value(cursor: &mut Cursor<'_>) -> Result<Value, TomlError> {
    cursor.skip_space_tab();
    if cursor.peek() != Some('[') {
        return parse_placeholder_value(cursor, 0);
    }
    cursor.bump();
    let mut items = Vec::new();
    loop {
        cursor.skip_ws_comments_newlines();
        if cursor.peek() == Some(']') {
            cursor.bump();
            return Ok(Value::Array(items));
        }
        if cursor.peek().is_none() {
            return Err(cursor.error(UNTERMINATED_ARRAY));
        }
        if cursor.starts_with("\"\"\"") || cursor.starts_with("'''") {
            return Err(cursor.error(UNSUPPORTED_MULTILINE));
        }
        match cursor.peek() {
            Some('"') | Some('\'') => items.push(Value::String(parse_single_line_string(cursor)?)),
            _ => items.push(parse_placeholder_value(cursor, 1)?),
        }
        cursor.skip_ws_comments_newlines();
        match cursor.peek() {
            Some(',') => {
                cursor.bump();
                cursor.skip_ws_comments_newlines();
                if cursor.peek() == Some(']') {
                    cursor.bump();
                    return Ok(Value::Array(items));
                }
            }
            Some(']') => {
                cursor.bump();
                return Ok(Value::Array(items));
            }
            None => return Err(cursor.error(UNTERMINATED_ARRAY)),
            _ => return Err(cursor.error(ARRAY_DELIMITER)),
        }
    }
}

fn parse_env_entry_value(cursor: &mut Cursor<'_>, depth: usize) -> Result<Value, TomlError> {
    cursor.skip_ws_comments_newlines();
    if cursor.starts_with("\"\"\"") || cursor.starts_with("'''") {
        return Err(cursor.error(UNSUPPORTED_MULTILINE));
    }
    match cursor.peek() {
        Some('"') | Some('\'') => Ok(Value::String(parse_single_line_string(cursor)?)),
        _ => parse_placeholder_value(cursor, depth),
    }
}

fn parse_env_inline_table(cursor: &mut Cursor<'_>) -> Result<Value, TomlError> {
    if cursor.peek() != Some('{') {
        return Err(cursor.error(MISSING_VALUE));
    }
    cursor.bump();
    let mut map = Map::new();
    loop {
        cursor.skip_ws_comments_newlines();
        if cursor.peek() == Some('}') {
            cursor.bump();
            return Ok(Value::Object(map));
        }
        if cursor.peek().is_none() {
            return Err(cursor.error(UNTERMINATED_INLINE));
        }
        let path = parse_key_path(cursor)?;
        if path.len() != 1 {
            return Err(cursor.error(UNSUPPORTED_MCP_SHAPE));
        }
        cursor.skip_space_tab();
        if cursor.peek() != Some('=') {
            return Err(cursor.error(INLINE_DELIMITER));
        }
        cursor.bump();
        let value = parse_env_entry_value(cursor, 1)?;
        let key = path.into_iter().next().unwrap_or_default();
        if map.contains_key(&key) {
            return Err(cursor.error(DUPLICATE_MCP_KEY));
        }
        map.insert(key, value);
        cursor.skip_ws_comments_newlines();
        match cursor.peek() {
            Some(',') => {
                cursor.bump();
                cursor.skip_ws_comments_newlines();
                if cursor.peek() == Some('}') {
                    cursor.bump();
                    return Ok(Value::Object(map));
                }
            }
            Some('}') => {
                cursor.bump();
                return Ok(Value::Object(map));
            }
            _ => return Err(cursor.error(INLINE_DELIMITER)),
        }
    }
}

#[derive(Clone, Debug)]
enum Header {
    Table(Vec<String>),
    ArrayTable(Vec<String>),
}

fn parse_header(cursor: &mut Cursor<'_>) -> Result<Header, TomlError> {
    if cursor.peek() != Some('[') {
        return Err(cursor.error(INVALID_HEADER));
    }
    cursor.bump();
    let array = if cursor.peek() == Some('[') {
        cursor.bump();
        true
    } else {
        false
    };
    let path = parse_key_path(cursor).map_err(|_| cursor.error(INVALID_HEADER))?;
    cursor.skip_space_tab();
    if cursor.peek() != Some(']') {
        return Err(cursor.error(INVALID_HEADER));
    }
    cursor.bump();
    if array {
        if cursor.peek() != Some(']') {
            return Err(cursor.error(INVALID_HEADER));
        }
        cursor.bump();
    }
    Ok(if array {
        Header::ArrayTable(path)
    } else {
        Header::Table(path)
    })
}

#[derive(Default)]
struct ServerDraft {
    command: Option<Value>,
    url: Option<Value>,
    args: Option<Value>,
    cwd: Option<Value>,
    env_inline: Option<Value>,
    env_table: BTreeMap<String, Value>,
    explicit_table_seen: bool,
    inline_env_seen: bool,
    env_table_seen: bool,
    env_header_seen: bool,
}

impl ServerDraft {
    fn into_object(self) -> Value {
        let mut object = Map::new();
        if let Some(command) = self.command {
            object.insert("command".to_owned(), command);
        }
        if let Some(url) = self.url {
            object.insert("url".to_owned(), url);
        }
        if let Some(args) = self.args {
            object.insert("args".to_owned(), args);
        }
        if let Some(cwd) = self.cwd {
            object.insert("cwd".to_owned(), cwd);
        }
        if let Some(env) = self.env_inline {
            object.insert("env".to_owned(), env);
        } else if self.env_table_seen {
            let mut env = Map::new();
            for (name, value) in self.env_table {
                env.insert(name, value);
            }
            object.insert("env".to_owned(), Value::Object(env));
        }
        Value::Object(object)
    }
}

#[derive(Clone, Debug)]
enum TableContext {
    Root,
    Unknown,
    McpRoot,
    Server(String),
    ServerEnv(String),
}

struct Parser<'a> {
    cursor: Cursor<'a>,
    servers: BTreeMap<String, ServerDraft>,
    context: TableContext,
}

impl<'a> Parser<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            cursor: Cursor::new(source),
            servers: BTreeMap::new(),
            context: TableContext::Root,
        }
    }

    fn parse_document(mut self) -> Result<BTreeMap<String, ServerDraft>, TomlError> {
        loop {
            self.cursor.skip_space_tab();
            match self.cursor.peek() {
                None => break,
                Some('\r' | '\n') => {
                    self.cursor.consume_newline();
                }
                Some('#') => self.cursor.skip_comment(),
                Some('[') => self.parse_table_header()?,
                Some(_) => self.parse_key_value()?,
            }
        }
        Ok(self.servers)
    }

    fn parse_table_header(&mut self) -> Result<(), TomlError> {
        let header = parse_header(&mut self.cursor)?;
        finish_statement(&mut self.cursor)?;
        match header {
            Header::ArrayTable(path) => {
                if path.first().map(String::as_str) == Some("mcp_servers") {
                    return Err(self.cursor.error(UNSUPPORTED_MCP_SHAPE));
                }
                self.context = TableContext::Unknown;
            }
            Header::Table(path) => {
                if path.first().map(String::as_str) != Some("mcp_servers") {
                    self.context = TableContext::Unknown;
                    return Ok(());
                }
                match path.as_slice() {
                    [_] => self.context = TableContext::McpRoot,
                    [_, name] => {
                        let draft = self.servers.entry(name.clone()).or_default();
                        if draft.explicit_table_seen {
                            return Err(self.cursor.error(DUPLICATE_MCP_KEY));
                        }
                        draft.explicit_table_seen = true;
                        self.context = TableContext::Server(name.clone());
                    }
                    [_, name, field] if field == "env" => {
                        let draft = self.servers.entry(name.clone()).or_default();
                        if draft.inline_env_seen || draft.env_header_seen {
                            return Err(self.cursor.error(DUPLICATE_MCP_KEY));
                        }
                        draft.env_header_seen = true;
                        draft.env_table_seen = true;
                        self.context = TableContext::ServerEnv(name.clone());
                    }
                    [_, _, field]
                        if matches!(field.as_str(), "command" | "args" | "cwd" | "url") =>
                    {
                        return Err(self.cursor.error(UNSUPPORTED_MCP_SHAPE));
                    }
                    [_, _, field, ..]
                        if matches!(field.as_str(), "command" | "args" | "cwd" | "url" | "env") =>
                    {
                        return Err(self.cursor.error(UNSUPPORTED_MCP_SHAPE));
                    }
                    _ => self.context = TableContext::Unknown,
                }
            }
        }
        Ok(())
    }

    fn parse_key_value(&mut self) -> Result<(), TomlError> {
        let key_path = parse_key_path(&mut self.cursor)?;
        self.cursor.skip_space_tab();
        if self.cursor.peek() != Some('=') {
            return Err(self.cursor.error(MISSING_EQUALS));
        }
        self.cursor.bump();
        self.cursor.skip_space_tab();
        let context = self.context.clone();
        match context {
            TableContext::Root => {
                if key_path.first().map(String::as_str) == Some("mcp_servers") {
                    return Err(self.cursor.error(UNSUPPORTED_MCP_SHAPE));
                }
                skip_generic_value(&mut self.cursor, 0)?;
            }
            TableContext::Unknown => skip_generic_value(&mut self.cursor, 0)?,
            TableContext::McpRoot => {
                return Err(self.cursor.error(UNSUPPORTED_MCP_SHAPE));
            }
            TableContext::Server(name) => {
                self.parse_server_key_value(&name, &key_path)?;
            }
            TableContext::ServerEnv(name) => {
                if key_path.len() != 1 {
                    return Err(self.cursor.error(UNSUPPORTED_MCP_SHAPE));
                }
                let key = key_path.first().cloned().unwrap_or_default();
                let duplicate = self
                    .servers
                    .get(&name)
                    .is_some_and(|draft| draft.env_table.contains_key(&key));
                if duplicate {
                    return Err(self.cursor.error(DUPLICATE_MCP_KEY));
                }
                let value = parse_env_entry_value(&mut self.cursor, 0)?;
                let draft = self.servers.entry(name).or_default();
                draft.env_table_seen = true;
                draft.env_table.insert(key, value);
            }
        }
        finish_statement(&mut self.cursor)
    }

    fn parse_server_key_value(&mut self, name: &str, key_path: &[String]) -> Result<(), TomlError> {
        if key_path.len() >= 2 && key_path[0] == "env" {
            if key_path.len() != 2 {
                return Err(self.cursor.error(UNSUPPORTED_MCP_SHAPE));
            }
            let key = &key_path[1];
            let duplicate_or_inline = self
                .servers
                .get(name)
                .is_some_and(|draft| draft.inline_env_seen || draft.env_table.contains_key(key));
            if duplicate_or_inline {
                return Err(self.cursor.error(DUPLICATE_MCP_KEY));
            }
            let value = parse_env_entry_value(&mut self.cursor, 0)?;
            let draft = self.servers.entry(name.to_owned()).or_default();
            draft.env_table_seen = true;
            draft.env_table.insert(key.clone(), value);
            return Ok(());
        }
        let key = key_path.first().map(String::as_str).unwrap_or_default();
        if key_path.len() != 1 {
            if matches!(key, "command" | "args" | "cwd" | "url") {
                return Err(self.cursor.error(UNSUPPORTED_MCP_SHAPE));
            }
            skip_generic_value(&mut self.cursor, 0)?;
            return Ok(());
        }
        match key {
            "command" | "url" | "args" | "cwd" => {
                let duplicate = self.servers.get(name).is_some_and(|draft| match key {
                    "command" => draft.command.is_some(),
                    "url" => draft.url.is_some(),
                    "args" => draft.args.is_some(),
                    "cwd" => draft.cwd.is_some(),
                    _ => false,
                });
                if duplicate {
                    return Err(self.cursor.error(DUPLICATE_MCP_KEY));
                }
                let value = if key == "args" {
                    parse_args_value(&mut self.cursor)?
                } else {
                    parse_string_or_placeholder(&mut self.cursor)?
                };
                let draft = self.servers.entry(name.to_owned()).or_default();
                match key {
                    "command" => draft.command = Some(value),
                    "url" => draft.url = Some(value),
                    "args" => draft.args = Some(value),
                    "cwd" => draft.cwd = Some(value),
                    _ => {}
                }
            }
            "env" => {
                let duplicate = self
                    .servers
                    .get(name)
                    .is_some_and(|draft| draft.inline_env_seen || draft.env_table_seen);
                if duplicate {
                    return Err(self.cursor.error(DUPLICATE_MCP_KEY));
                }
                let value = if self.cursor.peek() == Some('{') {
                    parse_env_inline_table(&mut self.cursor)?
                } else {
                    parse_placeholder_value(&mut self.cursor, 0)?
                };
                let draft = self.servers.entry(name.to_owned()).or_default();
                draft.inline_env_seen = true;
                draft.env_inline = Some(value);
            }
            _ => skip_generic_value(&mut self.cursor, 0)?,
        }
        Ok(())
    }
}

/// Parses and statically analyzes a Codex TOML configuration. Raw values stay
/// in parser/analyzer stack frames and are dropped before this function returns.
pub(super) fn analyze_codex_toml(
    path_label: &str,
    text: &str,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
    cancel: Option<&CancellationToken>,
) -> Result<vibecheck_core::McpDiagnosticReport, McpAnalysisError> {
    analyze_toml_with_label(
        path_label,
        text,
        resolver,
        environment,
        cancel,
        "Codex TOML",
    )
}

pub(super) fn analyze_grok_toml(
    path_label: &str,
    text: &str,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
    cancel: Option<&CancellationToken>,
) -> Result<vibecheck_core::McpDiagnosticReport, McpAnalysisError> {
    analyze_toml_with_label(path_label, text, resolver, environment, cancel, "Grok TOML")
}

fn analyze_toml_with_label(
    path_label: &str,
    text: &str,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
    cancel: Option<&CancellationToken>,
    format_label: &str,
) -> Result<vibecheck_core::McpDiagnosticReport, McpAnalysisError> {
    if is_cancelled(cancel) {
        return Err(McpAnalysisError::Cancelled);
    }
    let format_description = [format_label, " 的 mcp_servers 字段"].concat();
    let drafts = match Parser::new(text).parse_document() {
        Ok(drafts) => drafts,
        Err(error) => {
            let check = McpCheck::new(
                McpCheckKind::TomlSyntax,
                "TOML 最小只读解析",
                McpCheckOutcome::Failed,
                format!(
                    "TOML 解析未完成：第 {} 行，第 {} 列附近（{}）。未回显配置内容或任何值。",
                    error.line, error.column, error.reason
                ),
            )
            .with_recommendation(
                "请修正 TOML 语法或改用受支持的 [mcp_servers.<name>] 字段；VibeCheck 不会执行或自动改写配置。",
            );
            return Ok(finish_report_for_format(
                path_label,
                vec![check],
                Vec::new(),
                &format_description,
            ));
        }
    };

    let mut file_checks = vec![McpCheck::new(
        McpCheckKind::TomlSyntax,
        "TOML 语法",
        McpCheckOutcome::Passed,
        "TOML 文本通过最小只读解析；仅提取 mcp_servers 中受支持的字段，未回显配置内容。",
    )];
    if drafts.is_empty() {
        file_checks.push(
            McpCheck::new(
                McpCheckKind::ServerCollection,
                "mcp_servers 服务器表",
                McpCheckOutcome::Failed,
                "未找到 [mcp_servers.<name>] 服务器表，无法定位 MCP 服务器配置；未回显配置内容。",
            )
            .with_recommendation("请使用 [mcp_servers.<name>] 表配置本地 MCP 服务器后重新分析。"),
        );
        return Ok(finish_report_for_format(
            path_label,
            file_checks,
            Vec::new(),
            &format_description,
        ));
    }
    file_checks.push(McpCheck::new(
        McpCheckKind::ServerCollection,
        "mcp_servers 服务器表",
        McpCheckOutcome::Passed,
        format!(
            "已识别 {} 个 [mcp_servers.<name>] 服务器表；仅提取 command/url/args/cwd/env 字段。",
            drafts.len()
        ),
    ));

    let mut servers = Vec::with_capacity(drafts.len());
    for (name, draft) in drafts {
        if is_cancelled(cancel) {
            return Err(McpAnalysisError::Cancelled);
        }
        let normalized = draft.into_object();
        servers.push(analyze_server(
            &display_safe(&name),
            &normalized,
            resolver,
            environment,
        ));
    }
    if is_cancelled(cancel) {
        return Err(McpAnalysisError::Cancelled);
    }
    Ok(finish_report_for_format(
        path_label,
        file_checks,
        servers,
        &format_description,
    ))
}

fn is_cancelled(cancel: Option<&CancellationToken>) -> bool {
    cancel.is_some_and(CancellationToken::is_cancelled)
}
