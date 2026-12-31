//! Minimal, non-executing YAML frontmatter reader for `SKILL.md`.
//!
//! Only top-level `name:` and `description:` scalars are interpreted. Other
//! fields are ignored; tags/anchors are never resolved or executed. The parser
//! intentionally returns fixed, content-free error messages.

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Frontmatter {
    pub(crate) name: Option<String>,
    pub(crate) description: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrontmatterError {
    MissingOpeningDelimiter,
    Unterminated,
    InvalidField,
}

impl FrontmatterError {
    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::MissingOpeningDelimiter => "缺少 YAML frontmatter（首行必须为 ---）。",
            Self::Unterminated => "YAML frontmatter 缺少结束标记 ---。",
            Self::InvalidField => "YAML frontmatter 字段语法无效。",
        }
    }
}

#[derive(Clone, Copy)]
enum BlockStyle {
    Literal,
    Folded,
}

#[derive(Clone, Copy)]
enum Chomp {
    Clip,
    Strip,
    Keep,
}

/// Parses the first frontmatter block. The Markdown body after the closing
/// delimiter is ignored completely.
pub(crate) fn parse_frontmatter(text: &str) -> Result<Frontmatter, FrontmatterError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text.lines().collect();
    let Some(first) = lines.first() else {
        return Err(FrontmatterError::MissingOpeningDelimiter);
    };
    if !is_delimiter(first) {
        return Err(FrontmatterError::MissingOpeningDelimiter);
    }

    let mut name = None;
    let mut description = None;
    let mut index = 1;
    let mut closed = false;
    while index < lines.len() {
        let line = lines[index];
        if is_delimiter(line) {
            closed = true;
            break;
        }
        if let Some(raw) = field_value(line, "name") {
            let value = parse_value(&lines, &mut index, raw)?;
            name = Some(value);
            continue;
        }
        if let Some(raw) = field_value(line, "description") {
            let value = parse_value(&lines, &mut index, raw)?;
            description = Some(value);
            continue;
        }
        index += 1;
    }
    if !closed {
        return Err(FrontmatterError::Unterminated);
    }
    Ok(Frontmatter { name, description })
}

fn is_delimiter(line: &str) -> bool {
    line.trim_end_matches([' ', '\t', '\r']) == "---"
}

fn field_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(key)?;
    rest.strip_prefix(':')
}

fn parse_value(
    lines: &[&str],
    index: &mut usize,
    raw_after_colon: &str,
) -> Result<String, FrontmatterError> {
    let raw = raw_after_colon.trim();
    let current = *index;
    if let Some((style, chomp)) = block_header(raw)? {
        let mut next = current + 1;
        let mut block_lines = Vec::new();
        while next < lines.len() {
            let line = lines[next];
            if line.trim().is_empty() || line.starts_with(' ') || line.starts_with('\t') {
                block_lines.push(line);
                next += 1;
            } else {
                break;
            }
        }
        *index = next;
        return Ok(render_block(&block_lines, style, chomp));
    }

    *index = current + 1;
    parse_inline(raw)
}

fn block_header(raw: &str) -> Result<Option<(BlockStyle, Chomp)>, FrontmatterError> {
    let Some(first) = raw.chars().next() else {
        return Ok(None);
    };
    let style = match first {
        '|' => BlockStyle::Literal,
        '>' => BlockStyle::Folded,
        _ => return Ok(None),
    };
    let mut rest = &raw[first.len_utf8()..];
    let chomp = if let Some(after) = rest.strip_prefix('-') {
        rest = after;
        Chomp::Strip
    } else if let Some(after) = rest.strip_prefix('+') {
        rest = after;
        Chomp::Keep
    } else {
        Chomp::Clip
    };
    let rest = rest.trim_start();
    if !rest.is_empty() && !rest.starts_with('#') {
        return Err(FrontmatterError::InvalidField);
    }
    Ok(Some((style, chomp)))
}

fn render_block(lines: &[&str], style: BlockStyle, chomp: Chomp) -> String {
    let indent = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| leading_indent(line))
        .min()
        .unwrap_or(0);
    let stripped: Vec<&str> = lines
        .iter()
        .map(|line| {
            if line.trim().is_empty() {
                ""
            } else {
                &line[indent..]
            }
        })
        .collect();
    let has_content = stripped.iter().any(|line| !line.is_empty());
    let mut output = match style {
        BlockStyle::Literal => stripped.join("\n"),
        BlockStyle::Folded => fold_lines(&stripped),
    };
    if has_content {
        output.push('\n');
    }
    match chomp {
        Chomp::Strip => output.trim_end_matches('\n').to_owned(),
        Chomp::Keep => output,
        Chomp::Clip => {
            let trimmed = output.trim_end_matches('\n');
            if trimmed.is_empty() {
                String::new()
            } else {
                format!("{trimmed}\n")
            }
        }
    }
}

fn leading_indent(line: &str) -> usize {
    line.bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count()
}

fn fold_lines(lines: &[&str]) -> String {
    let mut output = String::new();
    let mut have_content = false;
    let mut pending_blank = 0_usize;
    for line in lines {
        if line.is_empty() {
            if have_content {
                pending_blank += 1;
            }
            continue;
        }
        if have_content {
            if pending_blank > 0 {
                for _ in 0..pending_blank {
                    output.push('\n');
                }
            } else {
                output.push(' ');
            }
        }
        output.push_str(line);
        have_content = true;
        pending_blank = 0;
    }
    output
}

fn parse_inline(raw: &str) -> Result<String, FrontmatterError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.starts_with('"') {
        return parse_double_quoted(trimmed);
    }
    if trimmed.starts_with('\'') {
        return parse_single_quoted(trimmed);
    }

    let mut end = trimmed.len();
    for (index, ch) in trimmed.char_indices() {
        if ch == '#'
            && (index == 0
                || trimmed[..index]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_whitespace))
        {
            end = index;
            break;
        }
    }
    Ok(trimmed[..end].trim_end().to_owned())
}

fn parse_double_quoted(raw: &str) -> Result<String, FrontmatterError> {
    let bytes = raw.as_bytes();
    if bytes.first() != Some(&b'"') {
        return Err(FrontmatterError::InvalidField);
    }
    let mut output = String::new();
    let mut index = 1;
    while index < bytes.len() {
        let ch = raw[index..]
            .chars()
            .next()
            .ok_or(FrontmatterError::InvalidField)?;
        if ch == '"' {
            ensure_only_comment_after(&raw[index + 1..])?;
            return Ok(output);
        }
        if ch != '\\' {
            output.push(ch);
            index += ch.len_utf8();
            continue;
        }
        index += 1;
        let escaped = raw[index..]
            .chars()
            .next()
            .ok_or(FrontmatterError::InvalidField)?;
        index += escaped.len_utf8();
        match escaped {
            '"' => output.push('"'),
            '\\' => output.push('\\'),
            '/' => output.push('/'),
            ' ' => output.push(' '),
            'n' => output.push('\n'),
            'r' => output.push('\r'),
            't' => output.push('\t'),
            '0' => output.push('\0'),
            'a' => output.push('\u{0007}'),
            'b' => output.push('\u{0008}'),
            'v' => output.push('\u{000b}'),
            'f' => output.push('\u{000c}'),
            'e' => output.push('\u{001b}'),
            'N' => output.push('\u{0085}'),
            '_' => output.push('\u{00a0}'),
            'L' => output.push('\u{2028}'),
            'P' => output.push('\u{2029}'),
            'x' => {
                let (ch, used) = parse_hex_scalar(raw, index, 2)?;
                output.push(ch);
                index += used;
            }
            'u' => {
                let (ch, used) = parse_hex_scalar(raw, index, 4)?;
                output.push(ch);
                index += used;
            }
            'U' => {
                let (ch, used) = parse_hex_scalar(raw, index, 8)?;
                output.push(ch);
                index += used;
            }
            _ => return Err(FrontmatterError::InvalidField),
        }
    }
    Err(FrontmatterError::InvalidField)
}

fn parse_hex_scalar(
    raw: &str,
    start: usize,
    digits: usize,
) -> Result<(char, usize), FrontmatterError> {
    let end = start
        .checked_add(digits)
        .filter(|end| *end <= raw.len())
        .ok_or(FrontmatterError::InvalidField)?;
    let bytes = raw
        .as_bytes()
        .get(start..end)
        .ok_or(FrontmatterError::InvalidField)?;
    if !bytes.iter().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(FrontmatterError::InvalidField);
    }
    let value = bytes.iter().fold(0_u32, |value, byte| {
        value * 16
            + match byte {
                b'0'..=b'9' => u32::from(*byte - b'0'),
                b'a'..=b'f' => u32::from(*byte - b'a' + 10),
                b'A'..=b'F' => u32::from(*byte - b'A' + 10),
                _ => 0,
            }
    });
    let ch = char::from_u32(value).ok_or(FrontmatterError::InvalidField)?;
    Ok((ch, digits))
}

fn parse_single_quoted(raw: &str) -> Result<String, FrontmatterError> {
    let bytes = raw.as_bytes();
    if bytes.first() != Some(&b'\'') {
        return Err(FrontmatterError::InvalidField);
    }
    let mut output = String::new();
    let mut index = 1;
    while index < bytes.len() {
        let ch = raw[index..]
            .chars()
            .next()
            .ok_or(FrontmatterError::InvalidField)?;
        if ch != '\'' {
            output.push(ch);
            index += ch.len_utf8();
            continue;
        }
        if bytes.get(index + 1) == Some(&b'\'') {
            output.push('\'');
            index += 2;
        } else {
            ensure_only_comment_after(&raw[index + 1..])?;
            return Ok(output);
        }
    }
    Err(FrontmatterError::InvalidField)
}

fn ensure_only_comment_after(rest: &str) -> Result<(), FrontmatterError> {
    let trimmed = rest.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        Ok(())
    } else {
        Err(FrontmatterError::InvalidField)
    }
}
