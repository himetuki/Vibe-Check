//! Bounded, read-only MCP JSON parsing and static validation.
//!
//! Raw argument values and environment-variable values are used only inside
//! this module's stack frames while a single server is being analyzed. They
//! are never cloned into the returned model, formatted into errors, or logged.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use chrono::{SecondsFormat, Utc};
use serde_json::{Map, Value};
use vibecheck_core::{
    CancellationToken, MCP_STATIC_BOUNDARY_ZH, McpCheck, McpCheckKind, McpCheckOutcome,
    McpDiagnosticReport, McpEnvReference, McpServerReport, mcp_static_faq,
};

use super::{DEFAULT_MCP_CONFIG_MAX_BYTES, McpEnvironmentProbe, SystemEnvironmentProbe};
use crate::ecosystem::McpConfigFormat;
use crate::process::{ExecutableResolver, SystemExecutableResolver};

const READ_CHUNK_BYTES: usize = 64 * 1024;
const MAX_ENV_REFERENCE_NAME_BYTES: usize = 128;
const MAX_LISTED_ITEMS: usize = 8;

/// Safe failures to read or decode an explicitly selected MCP configuration
/// file. Parse and structural problems are represented as a `Failed` report
/// instead; these errors never contain file contents, argument values, or env
/// values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpAnalysisError {
    Cancelled,
    NotFound,
    PermissionDenied,
    TooLarge { max_bytes: usize },
    InvalidUtf8,
    ReadFailed,
}

impl fmt::Display for McpAnalysisError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str("MCP 配置分析已取消，未更新选择或报告。"),
            Self::NotFound => formatter.write_str("无法读取 MCP 配置文件：文件不存在。"),
            Self::PermissionDenied => formatter.write_str("无法读取 MCP 配置文件：没有读取权限。"),
            Self::TooLarge { max_bytes } => write!(
                formatter,
                "MCP 配置文件超过静态分析大小上限（最多 {max_bytes} 字节），未解析内容。"
            ),
            Self::InvalidUtf8 => {
                formatter.write_str("MCP 配置文件不是有效的 UTF-8 文本，未解析内容。")
            }
            Self::ReadFailed => formatter.write_str("读取 MCP 配置文件时发生文件系统错误。"),
        }
    }
}

impl std::error::Error for McpAnalysisError {}

/// Analyzes one file using the real read-only filesystem/PATH resolver and
/// process-environment existence probe. This function has no service state
/// and cannot execute the configured command or arguments.
pub fn analyze_path(path: &Path) -> Result<McpDiagnosticReport, McpAnalysisError> {
    let text = read_bounded_text(path, DEFAULT_MCP_CONFIG_MAX_BYTES, None)?;
    let resolver = SystemExecutableResolver::new();
    let environment = SystemEnvironmentProbe;
    analyze_text(
        &display_safe(&path.to_string_lossy()),
        &text,
        &resolver,
        &environment,
        None,
    )
}

/// Analyzes an explicitly selected known-format MCP configuration using the
/// real read-only filesystem/PATH resolver and process-environment existence
/// probe. This pure function holds no service state and never executes any
/// configured command or arguments.
///
/// `format_hint`:
/// - `Some(format)` selects that adapter explicitly (`JsonStandard`,
///   `CodexToml`, `OpenCodeJson`, `ZCodeJson`); `Unsupported` returns a safe
///   `Failed` report without opening the file.
/// - `None` auto-detects `.toml` as Codex TOML, known OpenCode/ZCode file names
///   or JSON content shapes, and otherwise keeps the 1.0 standard JSON behavior.
///
/// Read/size/UTF-8/cancellation failures are `Err(McpAnalysisError)`; syntax,
/// shape and unsupported-format problems are `Ok(McpDiagnosticReport)` with a
/// `Failed` status and privacy-safe checks.
pub fn analyze_known_file(
    path: &Path,
    format_hint: Option<McpConfigFormat>,
    cancel: Option<&CancellationToken>,
) -> Result<McpDiagnosticReport, McpAnalysisError> {
    let resolver = SystemExecutableResolver::new();
    let environment = SystemEnvironmentProbe;
    analyze_known_file_with_dependencies(
        path,
        format_hint,
        &resolver,
        &environment,
        DEFAULT_MCP_CONFIG_MAX_BYTES,
        cancel,
    )
}

/// Same as [`analyze_known_file`] with injected read-only dependencies and an
/// explicit byte cap. Useful for deterministic callers and tests.
pub fn analyze_known_file_with_dependencies(
    path: &Path,
    format_hint: Option<McpConfigFormat>,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
    max_config_bytes: usize,
    cancel: Option<&CancellationToken>,
) -> Result<McpDiagnosticReport, McpAnalysisError> {
    if is_cancelled(cancel) {
        return Err(McpAnalysisError::Cancelled);
    }
    let path_label = display_safe(&path.to_string_lossy());
    if format_hint == Some(McpConfigFormat::Unsupported) {
        return Ok(super::formats::unsupported_format_report(&path_label));
    }
    let text = read_bounded_text(path, max_config_bytes, cancel)?;
    let report = super::formats::analyze_with_format(
        &path_label,
        Some(path),
        &text,
        format_hint,
        resolver,
        environment,
        cancel,
    )?;
    if is_cancelled(cancel) {
        return Err(McpAnalysisError::Cancelled);
    }
    Ok(report)
}

pub(super) fn read_bounded_text(
    path: &Path,
    max_bytes: usize,
    cancel: Option<&CancellationToken>,
) -> Result<String, McpAnalysisError> {
    if is_cancelled(cancel) {
        return Err(McpAnalysisError::Cancelled);
    }
    let mut file = File::open(path).map_err(|error| map_io_error(error.kind()))?;
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; READ_CHUNK_BYTES];
    loop {
        if is_cancelled(cancel) {
            return Err(McpAnalysisError::Cancelled);
        }
        let count = file
            .read(&mut buffer)
            .map_err(|error| map_io_error(error.kind()))?;
        if count == 0 {
            break;
        }
        if bytes.len().saturating_add(count) > max_bytes {
            return Err(McpAnalysisError::TooLarge { max_bytes });
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
    if is_cancelled(cancel) {
        return Err(McpAnalysisError::Cancelled);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| McpAnalysisError::InvalidUtf8)?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(text).to_owned())
}

pub(super) fn analyze_text(
    path_label: &str,
    text: &str,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
    cancel: Option<&CancellationToken>,
) -> Result<McpDiagnosticReport, McpAnalysisError> {
    if is_cancelled(cancel) {
        return Err(McpAnalysisError::Cancelled);
    }

    let parsed: Value = match parse_jsonc_value(text) {
        Ok(value) => value,
        Err(error) => {
            let line = error.line();
            let column = error.column();
            let reason = match error.classify() {
                serde_json::error::Category::Io => "读取文本失败",
                serde_json::error::Category::Syntax => "语法不符合 JSON 规则",
                serde_json::error::Category::Data => "数据类型不符合 JSON 规则",
                serde_json::error::Category::Eof => "JSON 文本提前结束",
            };
            let check = McpCheck::new(
                McpCheckKind::JsonSyntax,
                "JSON 语法",
                McpCheckOutcome::Failed,
                format!(
                    "JSON 语法错误：第 {line} 行，第 {column} 列（{reason}）。未回显配置内容。"
                ),
            )
            .with_recommendation(
                "请用 JSON 编辑器修正语法并确认文件完整；VibeCheck 不会执行或自动改写配置。",
            );
            return Ok(finish_report(path_label, vec![check], Vec::new()));
        }
    };

    let mut file_checks = vec![McpCheck::new(
        McpCheckKind::JsonSyntax,
        "JSON 语法",
        McpCheckOutcome::Passed,
        "JSON 文本可以解析，未回显配置内容。",
    )];

    let Some(root) = parsed.as_object() else {
        file_checks.push(
            McpCheck::new(
                McpCheckKind::RootStructure,
                "顶层配置对象",
                McpCheckOutcome::Failed,
                format!(
                    "MCP 配置顶层必须是 JSON 对象，实际为{}。",
                    json_type_name(&parsed)
                ),
            )
            .with_recommendation(
                "请使用包含 mcpServers（或受支持的 servers）对象字段的 JSON 配置。",
            ),
        );
        return Ok(finish_report(path_label, file_checks, Vec::new()));
    };
    file_checks.push(McpCheck::new(
        McpCheckKind::RootStructure,
        "顶层配置对象",
        McpCheckOutcome::Passed,
        "顶层是 JSON 对象。",
    ));

    let has_mcp_servers = root.contains_key("mcpServers");
    let has_servers = root.contains_key("servers");
    if !has_mcp_servers && !has_servers {
        file_checks.push(
            McpCheck::new(
                McpCheckKind::ServerCollection,
                "服务器集合字段",
                McpCheckOutcome::Failed,
                "顶层对象缺少 mcpServers 或 servers 字段，无法定位服务器集合。",
            )
            .with_recommendation(
                "请添加 mcpServers（Claude 等常见格式）或结构相同的 servers 对象字段。",
            ),
        );
        return Ok(finish_report(path_label, file_checks, Vec::new()));
    }

    let mut mcp_collection: Option<&Map<String, Value>> = None;
    let mut servers_collection: Option<&Map<String, Value>> = None;
    for (key, target) in [
        ("mcpServers", &mut mcp_collection),
        ("servers", &mut servers_collection),
    ] {
        let Some(value) = root.get(key) else {
            continue;
        };
        match value.as_object() {
            Some(object) => {
                *target = Some(object);
                file_checks.push(McpCheck::new(
                    McpCheckKind::ServerCollection,
                    format!("{key} 服务器集合"),
                    McpCheckOutcome::Passed,
                    format!("{key} 是 JSON 对象，包含 {} 个服务器条目。", object.len()),
                ));
            }
            None => {
                file_checks.push(
                    McpCheck::new(
                        McpCheckKind::ServerCollection,
                        format!("{key} 服务器集合"),
                        McpCheckOutcome::Failed,
                        format!(
                            "{key} 必须是对象（服务器名称 → 配置对象），实际为{}。",
                            json_type_name(value)
                        ),
                    )
                    .with_recommendation(format!("请将 {key} 修正为 JSON 对象后重新分析。")),
                );
            }
        }
    }

    let both_collections_present = mcp_collection.is_some() && servers_collection.is_some();
    let mut merged: BTreeMap<String, &Value> = BTreeMap::new();
    if let Some(object) = mcp_collection {
        for (name, value) in object {
            merged.insert(name.clone(), value);
        }
    }
    let mut overridden = 0_usize;
    if let Some(object) = servers_collection {
        for (name, value) in object {
            if merged.contains_key(name) {
                overridden = overridden.saturating_add(1);
            } else {
                merged.insert(name.clone(), value);
            }
        }
    }
    if both_collections_present {
        file_checks.push(
            McpCheck::new(
                McpCheckKind::RootStructure,
                "mcpServers 与 servers 并存",
                McpCheckOutcome::Warning,
                format!(
                    "配置同时包含 mcpServers 与 servers；已按 mcpServers 优先合并，先采用 mcpServers 的全部条目，再补充 servers 中未重名的条目。同名条目共 {overridden} 项，仅保留 mcpServers 中的配置。"
                ),
            )
            .with_recommendation(
                "建议只保留一个服务器集合字段，避免不同客户端对并存字段的解释不一致。",
            ),
        );
    }
    if merged.is_empty() && (mcp_collection.is_some() || servers_collection.is_some()) {
        file_checks.push(
            McpCheck::new(
                McpCheckKind::ServerCollection,
                "服务器集合为空",
                McpCheckOutcome::Warning,
                "配置可以解析且找到了服务器集合，但其中没有任何服务器条目；空集合不视为静态检查通过。",
            )
            .with_recommendation(
                "请添加至少一个 MCP 服务器配置，或确认是否导入了正确的配置文件。",
            ),
        );
    }

    let mut servers = Vec::with_capacity(merged.len());
    for (name, value) in merged {
        if is_cancelled(cancel) {
            return Err(McpAnalysisError::Cancelled);
        }
        servers.push(analyze_server(&name, value, resolver, environment));
    }
    if is_cancelled(cancel) {
        return Err(McpAnalysisError::Cancelled);
    }
    Ok(finish_report(path_label, file_checks, servers))
}

pub(super) fn analyze_server(
    name: &str,
    value: &Value,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
) -> McpServerReport {
    let safe_name = display_safe(name);
    let Some(object) = value.as_object() else {
        let checks = vec![
            McpCheck::new(
                McpCheckKind::ServerStructure,
                "服务器配置结构",
                McpCheckOutcome::Failed,
                format!(
                    "服务器“{safe_name}”的配置必须是 JSON 对象（包含 command 等字段），实际为{}。",
                    json_type_name(value)
                ),
            )
            .with_recommendation("请将该服务器的值修正为对象，并至少提供非空字符串 command。"),
            McpCheck::new(
                McpCheckKind::CommandField,
                "command 字段",
                McpCheckOutcome::Unknown,
                "服务器配置不是对象，无法检查 command 字段。",
            ),
            McpCheck::new(
                McpCheckKind::CommandResolution,
                "启动命令解析",
                McpCheckOutcome::Unknown,
                "服务器配置不是对象，未执行命令路径解析。",
            ),
            McpCheck::new(
                McpCheckKind::WorkingDirectory,
                "工作目录",
                McpCheckOutcome::Unknown,
                "服务器配置不是对象，未检查工作目录。",
            ),
            McpCheck::new(
                McpCheckKind::EnvironmentReferences,
                "环境变量引用",
                McpCheckOutcome::Unknown,
                "服务器配置不是对象，未扫描环境变量引用。",
            ),
        ];
        return McpServerReport {
            name: safe_name,
            command: None,
            argument_count: 0,
            environment_variable_names: Vec::new(),
            environment_references: Vec::new(),
            resolved_command_path: None,
            working_directory: None,
            status: McpCheckOutcome::Failed,
            summary: server_summary(McpCheckOutcome::Failed),
            checks,
        };
    };
    if has_remote_endpoint(object) {
        return super::formats::remote_server_report(&safe_name);
    }

    let (command, command_for_resolution, command_check) = match object.get("command") {
        Some(Value::String(command)) if !command.trim().is_empty() => (
            Some(display_safe(command)),
            Some(command.as_str()),
            McpCheck::new(
                McpCheckKind::CommandField,
                "command 字段",
                McpCheckOutcome::Passed,
                "command 是非空字符串。",
            ),
        ),
        Some(Value::String(_)) => (
            None,
            None,
            McpCheck::new(
                McpCheckKind::CommandField,
                "command 字段",
                McpCheckOutcome::Failed,
                "command 不能为空字符串或仅包含空白字符。",
            )
            .with_recommendation("请填写有效的可执行文件名称或路径。"),
        ),
        Some(other) => (
            None,
            None,
            McpCheck::new(
                McpCheckKind::CommandField,
                "command 字段",
                McpCheckOutcome::Failed,
                format!("command 必须是字符串，实际为{}。", json_type_name(other)),
            )
            .with_recommendation("请将 command 改为非空字符串。"),
        ),
        None => (
            None,
            None,
            McpCheck::new(
                McpCheckKind::CommandField,
                "command 字段",
                McpCheckOutcome::Failed,
                "缺少 command 字段。",
            )
            .with_recommendation("请为该服务器配置非空字符串 command 字段。"),
        ),
    };

    let mut structure_failures: Vec<String> = Vec::new();
    let mut string_arguments: Vec<&str> = Vec::new();
    let mut argument_count = 0_usize;
    match object.get("args") {
        None => {}
        Some(Value::Array(items)) => {
            argument_count = items.len();
            let mut invalid_count = 0_usize;
            let mut samples = Vec::new();
            for (index, item) in items.iter().enumerate() {
                match item.as_str() {
                    Some(argument) => string_arguments.push(argument),
                    None => {
                        invalid_count = invalid_count.saturating_add(1);
                        if samples.len() < MAX_LISTED_ITEMS {
                            samples.push(format!("args[{index}]（{}）", json_type_name(item)));
                        }
                    }
                }
            }
            if invalid_count > 0 {
                structure_failures.push(format!(
                    "args 必须是字符串数组，发现 {invalid_count} 个非字符串元素：{}。",
                    samples.join("、")
                ));
            }
        }
        Some(other) => structure_failures.push(format!(
            "args 必须是字符串数组，实际为{}。",
            json_type_name(other)
        )),
    }

    let mut environment_variable_names: Vec<String> = Vec::new();
    let mut string_env_values: Vec<&str> = Vec::new();
    match object.get("env") {
        None => {}
        Some(Value::Object(values)) => {
            let mut entries: Vec<(&String, &Value)> = values.iter().collect();
            entries.sort_by(|left, right| left.0.cmp(right.0));
            let mut invalid_count = 0_usize;
            let mut samples = Vec::new();
            for (key, value) in entries {
                let safe_key = display_safe(key);
                environment_variable_names.push(safe_key.clone());
                match value.as_str() {
                    Some(text) => string_env_values.push(text),
                    None => {
                        invalid_count = invalid_count.saturating_add(1);
                        if samples.len() < MAX_LISTED_ITEMS {
                            samples.push(format!("{safe_key}（{}）", json_type_name(value)));
                        }
                    }
                }
            }
            if invalid_count > 0 {
                structure_failures.push(format!(
                    "env 的值必须是字符串，发现 {invalid_count} 个非字符串值：{}；未回显值。",
                    samples.join("、")
                ));
            }
        }
        Some(other) => structure_failures.push(format!(
            "env 必须是对象（环境变量名 → 字符串值），实际为{}。",
            json_type_name(other)
        )),
    }

    let structure_check = if structure_failures.is_empty() {
        McpCheck::new(
            McpCheckKind::ServerStructure,
            "服务器配置结构",
            McpCheckOutcome::Passed,
            format!(
                "服务器“{safe_name}”是 JSON 对象；args 为字符串数组（或未设置），env 为字符串值对象（或未设置）。"
            ),
        )
    } else {
        McpCheck::new(
            McpCheckKind::ServerStructure,
            "服务器配置结构",
            McpCheckOutcome::Failed,
            format!(
                "{}；未回显任何参数或环境变量值。",
                structure_failures.join("；")
            ),
        )
        .with_recommendation(
            "请将 args 修正为字符串数组、env 修正为“变量名 → 字符串值”的对象后重新分析。",
        )
    };

    let (resolved_command_path, resolution_check) = match command_for_resolution {
        Some(command) => resolve_command_check(command, resolver),
        None => (
            None,
            McpCheck::new(
                McpCheckKind::CommandResolution,
                "启动命令解析",
                McpCheckOutcome::Unknown,
                "command 字段无效或缺失，未执行文件系统路径解析。",
            ),
        ),
    };

    let (working_directory, working_directory_check) = check_working_directory(object.get("cwd"));

    let (environment_references, environment_check) =
        check_environment_references(&string_arguments, &string_env_values, environment);

    let checks = vec![
        structure_check,
        command_check,
        resolution_check,
        working_directory_check,
        environment_check,
    ];
    let status = aggregate_server_status(&checks);
    McpServerReport {
        name: safe_name,
        command,
        argument_count,
        environment_variable_names,
        environment_references,
        resolved_command_path,
        working_directory,
        status,
        summary: server_summary(status),
        checks,
    }
}

/// Parses strict JSON first, then falls back to a length-preserving JSONC
/// normalization: comments become spaces and a trailing comma before `}`/`]`
/// becomes a space. String contents are copied verbatim; no value is rewritten.
pub(super) fn parse_jsonc_value(text: &str) -> Result<Value, serde_json::Error> {
    match serde_json::from_str(text) {
        Ok(value) => Ok(value),
        Err(original) => {
            let normalized = normalize_jsonc(text);
            serde_json::from_str(&normalized).map_err(|_| original)
        }
    }
}

fn normalize_jsonc(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut without_comments = bytes.to_vec();
    let mut index = 0;
    let mut in_string = false;
    let mut escaped = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if byte == b'"' {
            in_string = true;
            index += 1;
            continue;
        }
        if byte == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'/' {
            without_comments[index] = b' ';
            without_comments[index + 1] = b' ';
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' && bytes[index] != b'\r' {
                if without_comments[index] != b' ' {
                    without_comments[index] = b' ';
                }
                index += 1;
            }
            continue;
        }
        if byte == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'*' {
            without_comments[index] = b' ';
            without_comments[index + 1] = b' ';
            index += 2;
            while index < bytes.len() {
                if bytes[index] == b'*' && index + 1 < bytes.len() && bytes[index + 1] == b'/' {
                    without_comments[index] = b' ';
                    without_comments[index + 1] = b' ';
                    index += 2;
                    break;
                }
                if bytes[index] != b'\n' && bytes[index] != b'\r' {
                    without_comments[index] = b' ';
                }
                index += 1;
            }
            continue;
        }
        index += 1;
    }
    let mut output = without_comments.clone();
    index = 0;
    in_string = false;
    escaped = false;
    while index < without_comments.len() {
        let byte = without_comments[index];
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if byte == b'"' {
            in_string = true;
            index += 1;
            continue;
        }
        if byte == b',' {
            let mut next = index + 1;
            while next < without_comments.len()
                && matches!(without_comments[next], b' ' | b'\t' | b'\r' | b'\n')
            {
                next += 1;
            }
            if next < without_comments.len() && matches!(without_comments[next], b'}' | b']') {
                output[index] = b' ';
            }
        }
        index += 1;
    }
    String::from_utf8(output).unwrap_or_else(|_| text.to_owned())
}

pub(super) fn has_remote_endpoint(object: &Map<String, Value>) -> bool {
    ["url", "httpUrl", "serverUrl", "uri"].iter().any(|key| {
        object
            .get(*key)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty())
    })
}

fn resolve_command_check(
    command: &str,
    resolver: &dyn ExecutableResolver,
) -> (Option<String>, McpCheck) {
    match catch_unwind(AssertUnwindSafe(|| resolver.resolve(command))) {
        Ok(Some(path)) => {
            let resolved = display_safe(&path.to_string_lossy());
            (
                Some(resolved.clone()),
                McpCheck::new(
                    McpCheckKind::CommandResolution,
                    "启动命令解析",
                    McpCheckOutcome::Passed,
                    format!(
                        "已在文件系统中静态解析到候选可执行文件：{resolved}。仅确认文件存在，未执行该文件。"
                    ),
                ),
            )
        }
        Ok(None) => (
            None,
            McpCheck::new(
                McpCheckKind::CommandResolution,
                "启动命令解析",
                McpCheckOutcome::Failed,
                "未能在当前 PATH 或显式路径中解析到启动命令对应的现有文件。仅执行文件系统解析，未执行任何命令。",
            )
            .with_recommendation(
                "请检查 command 的拼写、安装位置或 PATH；静态解析结果也不代表进程可以成功启动。",
            ),
        ),
        Err(_) => (
            None,
            McpCheck::new(
                McpCheckKind::CommandResolution,
                "启动命令解析",
                McpCheckOutcome::Failed,
                "命令解析器发生内部异常，未形成有效结论，也未执行任何命令。",
            )
            .with_recommendation("请稍后重新分析；若问题持续，请重启 VibeCheck。"),
        ),
    }
}

fn check_working_directory(value: Option<&Value>) -> (Option<String>, McpCheck) {
    match value {
        None => (
            None,
            McpCheck::new(
                McpCheckKind::WorkingDirectory,
                "工作目录未配置（未验证）",
                McpCheckOutcome::Warning,
                "cwd 字段缺失；未配置不等于已验证，静态检查无法确认服务器实际工作目录。",
            )
            .with_recommendation(
                "如果服务器依赖项目目录，请在配置中设置可访问的绝对 cwd 路径后重新分析。",
            ),
        ),
        Some(Value::Null) => (
            None,
            McpCheck::new(
                McpCheckKind::WorkingDirectory,
                "工作目录未配置（未验证）",
                McpCheckOutcome::Warning,
                "cwd 为 null；未配置不等于已验证，静态检查无法确认服务器实际工作目录。",
            )
            .with_recommendation(
                "如果服务器依赖项目目录，请在配置中设置可访问的绝对 cwd 路径后重新分析。",
            ),
        ),
        Some(Value::String(raw)) => {
            let shown = display_safe(raw);
            if raw.trim().is_empty() {
                return (
                    Some(shown),
                    McpCheck::new(
                        McpCheckKind::WorkingDirectory,
                        "工作目录无效",
                        McpCheckOutcome::Failed,
                        "cwd 不能为空字符串或仅包含空白字符。",
                    )
                    .with_recommendation("请将 cwd 设置为存在且可访问的绝对目录路径。"),
                );
            }
            let path = Path::new(raw);
            if !path.is_absolute() {
                let check = McpCheck::new(
                    McpCheckKind::WorkingDirectory,
                    "工作目录未验证（相对路径）",
                    McpCheckOutcome::Warning,
                    format!(
                        "cwd 是相对路径（{shown}）；静态检查不推断 MCP 客户端的实际启动目录，因此不视为通过。"
                    ),
                )
                .with_recommendation(
                    "请改用明确的绝对目录路径，或在目标客户端中实际验证相对路径语义。",
                );
                return (Some(shown), check);
            }
            let check = check_absolute_directory(path, &shown);
            (Some(shown), check)
        }
        Some(other) => (
            None,
            McpCheck::new(
                McpCheckKind::WorkingDirectory,
                "工作目录无效",
                McpCheckOutcome::Failed,
                format!("cwd 必须是字符串路径，实际为{}。", json_type_name(other)),
            )
            .with_recommendation("请将 cwd 设置为存在且可访问的绝对目录路径。"),
        ),
    }
}

fn check_absolute_directory(path: &Path, shown: &str) -> McpCheck {
    match fs::metadata(path) {
        Err(error) => McpCheck::new(
            McpCheckKind::WorkingDirectory,
            "工作目录无效",
            McpCheckOutcome::Failed,
            format!(
                "配置的 cwd 不存在或不可访问：{shown}（{}）。",
                io_kind_label(error.kind())
            ),
        )
        .with_recommendation("请确认 cwd 路径正确、目录存在，且当前用户有访问权限。"),
        Ok(metadata) if !metadata.is_dir() => McpCheck::new(
            McpCheckKind::WorkingDirectory,
            "工作目录无效",
            McpCheckOutcome::Failed,
            format!("配置的 cwd 不是目录：{shown}。"),
        )
        .with_recommendation("请将 cwd 指向目录，而不是文件。"),
        Ok(_) => match fs::read_dir(path) {
            Ok(_directory) => McpCheck::new(
                McpCheckKind::WorkingDirectory,
                "工作目录有效",
                McpCheckOutcome::Passed,
                format!("配置的 cwd 存在且目录可访问：{shown}。未读取目录内容。"),
            ),
            Err(error) => McpCheck::new(
                McpCheckKind::WorkingDirectory,
                "工作目录无效",
                McpCheckOutcome::Failed,
                format!(
                    "配置的 cwd 存在但不可访问：{shown}（{}）。",
                    io_kind_label(error.kind())
                ),
            )
            .with_recommendation("请检查目录访问权限后重新分析。"),
        },
    }
}

fn check_environment_references(
    arguments: &[&str],
    env_values: &[&str],
    environment: &dyn McpEnvironmentProbe,
) -> (Vec<McpEnvReference>, McpCheck) {
    let mut found_names = Vec::new();
    for argument in arguments {
        collect_env_references(argument, &mut found_names);
    }
    for value in env_values {
        collect_env_references(value, &mut found_names);
    }

    let mut unique: BTreeMap<String, (String, bool)> = BTreeMap::new();
    for raw_name in found_names {
        let key = raw_name.to_ascii_uppercase();
        if unique.contains_key(&key) {
            continue;
        }
        let defined =
            catch_unwind(AssertUnwindSafe(|| environment.is_defined(&raw_name))).unwrap_or(false);
        unique.insert(key, (display_safe(&raw_name), defined));
    }
    let references: Vec<McpEnvReference> = unique
        .into_values()
        .map(|(name, defined)| McpEnvReference { name, defined })
        .collect();

    if references.is_empty() {
        return (
            references,
            McpCheck::new(
                McpCheckKind::EnvironmentReferences,
                "环境变量引用",
                McpCheckOutcome::Passed,
                "未在 args 或 env 值中发现 ${VAR} 或 %VAR% 形式的环境变量引用；env 仅保留变量名，不保存值。",
            ),
        );
    }

    let undefined: Vec<&McpEnvReference> = references
        .iter()
        .filter(|reference| !reference.defined)
        .collect();
    let check = if undefined.is_empty() {
        let listed = list_reference_names(references.iter());
        McpCheck::new(
            McpCheckKind::EnvironmentReferences,
            "环境变量引用",
            McpCheckOutcome::Passed,
            format!(
                "发现 {} 个环境变量引用，均已在当前环境中定义：{listed}。仅检查变量是否存在，未读取或保存变量值。",
                references.len()
            ),
        )
    } else {
        let listed = list_reference_names(undefined.iter().copied());
        McpCheck::new(
            McpCheckKind::EnvironmentReferences,
            "环境变量引用",
            McpCheckOutcome::Warning,
            format!(
                "发现 {} 个环境变量引用，其中 {} 个在当前环境中未定义：{listed}。仅检查变量是否存在，未读取或保存变量值。",
                references.len(),
                undefined.len()
            ),
        )
        .with_recommendation(
            "请设置缺失的环境变量或修正配置中的引用名称后重新分析；VibeCheck 不会读取变量值或自动修改环境。",
        )
    };
    (references, check)
}

fn list_reference_names<'a>(references: impl Iterator<Item = &'a McpEnvReference>) -> String {
    let references: Vec<&McpEnvReference> = references.collect();
    let listed = references
        .iter()
        .take(MAX_LISTED_ITEMS)
        .map(|reference| reference.name.as_str())
        .collect::<Vec<_>>()
        .join("、");
    if references.len() > MAX_LISTED_ITEMS {
        format!("{listed} 等")
    } else {
        listed
    }
}

fn collect_env_references(text: &str, output: &mut Vec<String>) {
    let bytes = text.as_bytes();
    let mut index = 0_usize;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                let start = index + 1;
                let limit = start
                    .saturating_add(MAX_ENV_REFERENCE_NAME_BYTES)
                    .min(bytes.len());
                let mut end = start;
                while end < limit && is_reference_name_byte(bytes[end]) {
                    end += 1;
                }
                if end > start && end < bytes.len() && bytes[end] == b'%' {
                    output.push(text[start..end].to_owned());
                    index = end + 1;
                    continue;
                }
            }
            b'$' if index + 1 < bytes.len() && bytes[index + 1] == b'{' => {
                let start = index + 2;
                let limit = start
                    .saturating_add(MAX_ENV_REFERENCE_NAME_BYTES)
                    .min(bytes.len());
                let mut end = start;
                while end < limit && is_reference_name_byte(bytes[end]) {
                    end += 1;
                }
                if end > start && end < bytes.len() && bytes[end] == b'}' {
                    output.push(text[start..end].to_owned());
                    index = end + 1;
                    continue;
                }
            }
            _ => {}
        }
        index += 1;
    }
}

fn is_reference_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'(' | b')' | b'-' | b'.')
}

pub(super) fn aggregate_server_status(checks: &[McpCheck]) -> McpCheckOutcome {
    if checks
        .iter()
        .any(|check| check.outcome == McpCheckOutcome::Failed)
    {
        McpCheckOutcome::Failed
    } else if checks
        .iter()
        .any(|check| check.outcome == McpCheckOutcome::Warning)
    {
        McpCheckOutcome::Warning
    } else if checks
        .iter()
        .any(|check| check.outcome == McpCheckOutcome::Unknown)
    {
        McpCheckOutcome::Unknown
    } else {
        McpCheckOutcome::Passed
    }
}

pub(super) fn server_summary(status: McpCheckOutcome) -> String {
    let prefix = match status {
        McpCheckOutcome::Passed => "静态检查通过（未启动服务器）",
        McpCheckOutcome::Warning => "静态检查发现警告（未启动服务器）",
        McpCheckOutcome::Failed => "静态检查未通过（未启动服务器）",
        McpCheckOutcome::Unknown => "静态检查未完成（未启动服务器）",
    };
    format!("{prefix}。{MCP_STATIC_BOUNDARY_ZH}")
}

fn finish_report(
    path_label: &str,
    file_checks: Vec<McpCheck>,
    servers: Vec<McpServerReport>,
) -> McpDiagnosticReport {
    let clause = "只读解析 JSON，并执行文件系统、目录可访问性与环境变量引用存在性检查；未执行配置中的 command 或 args，未保存或导出 env 值，未进行 MCP 协议握手。";
    finish_report_with_description(path_label, file_checks, servers, clause)
}

/// Completes a report for a format adapter while keeping the same aggregation,
/// static boundary, counts and privacy-safe models as the 1.0 JSON analyzer.
pub(super) fn finish_report_for_format(
    path_label: &str,
    file_checks: Vec<McpCheck>,
    servers: Vec<McpServerReport>,
    format_label: &str,
) -> McpDiagnosticReport {
    let clause = format!(
        "只读解析 {format_label}，并执行文件系统、目录可访问性与环境变量引用存在性检查；未执行配置中的 command 或 args，未保存或导出 env 值，未进行 MCP 协议握手。"
    );
    finish_report_with_description(path_label, file_checks, servers, &clause)
}

pub(super) fn finish_report_with_description(
    path_label: &str,
    file_checks: Vec<McpCheck>,
    servers: Vec<McpServerReport>,
    analysis_clause: &str,
) -> McpDiagnosticReport {
    let status = aggregate_report_status(&file_checks, &servers);
    let file_failures = count_outcome(
        file_checks.iter().map(|check| check.outcome),
        McpCheckOutcome::Failed,
    );
    let file_warnings = count_outcome(
        file_checks.iter().map(|check| check.outcome),
        McpCheckOutcome::Warning,
    );
    let passed = servers
        .iter()
        .filter(|server| server.status == McpCheckOutcome::Passed)
        .count();
    let warning = servers
        .iter()
        .filter(|server| server.status == McpCheckOutcome::Warning)
        .count();
    let failed = servers
        .iter()
        .filter(|server| server.status == McpCheckOutcome::Failed)
        .count();
    let unknown = servers
        .iter()
        .filter(|server| server.status == McpCheckOutcome::Unknown)
        .count();
    let counts = format!(
        "服务器 {} 个（通过 {}、警告 {}、失败 {}、未验证 {}），文件级检查失败 {} 项、警告 {} 项",
        servers.len(),
        passed,
        warning,
        failed,
        unknown,
        file_failures,
        file_warnings
    );
    let summary = match status {
        McpCheckOutcome::Passed => {
            format!("静态检查通过（未启动服务器）：{counts}。{MCP_STATIC_BOUNDARY_ZH}")
        }
        McpCheckOutcome::Warning => {
            format!("静态检查发现警告（未启动服务器）：{counts}。{MCP_STATIC_BOUNDARY_ZH}")
        }
        McpCheckOutcome::Failed => {
            format!("静态检查未通过（未启动服务器）：{counts}。{MCP_STATIC_BOUNDARY_ZH}")
        }
        McpCheckOutcome::Unknown => {
            format!("静态检查未完成（未启动服务器）：{counts}。{MCP_STATIC_BOUNDARY_ZH}")
        }
    };
    let explanation = format!(
        "本次分析对象为“{}”。VibeCheck {analysis_clause}{MCP_STATIC_BOUNDARY_ZH}",
        display_safe(path_label)
    );
    McpDiagnosticReport {
        config_path: display_safe(path_label),
        analyzed_at: Utc::now().to_rfc3339_opts(SecondsFormat::AutoSi, true),
        status,
        summary,
        explanation,
        file_checks,
        servers,
        static_notice: MCP_STATIC_BOUNDARY_ZH.to_owned(),
        faq: mcp_static_faq(),
    }
}

fn aggregate_report_status(
    file_checks: &[McpCheck],
    servers: &[McpServerReport],
) -> McpCheckOutcome {
    let check_outcomes = file_checks.iter().map(|check| check.outcome);
    let server_outcomes = servers.iter().map(|server| server.status);
    let mut has_warning_or_unknown = false;
    for outcome in check_outcomes.chain(server_outcomes) {
        match outcome {
            McpCheckOutcome::Failed => return McpCheckOutcome::Failed,
            McpCheckOutcome::Warning | McpCheckOutcome::Unknown => {
                has_warning_or_unknown = true;
            }
            McpCheckOutcome::Passed => {}
        }
    }
    if servers.is_empty() || has_warning_or_unknown {
        McpCheckOutcome::Warning
    } else {
        McpCheckOutcome::Passed
    }
}

fn count_outcome(
    outcomes: impl Iterator<Item = McpCheckOutcome>,
    expected: McpCheckOutcome,
) -> usize {
    outcomes.filter(|outcome| *outcome == expected).count()
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "布尔值",
        Value::Number(_) => "数字",
        Value::String(_) => "字符串",
        Value::Array(_) => "数组",
        Value::Object(_) => "对象",
    }
}

fn io_kind_label(kind: io::ErrorKind) -> &'static str {
    match kind {
        io::ErrorKind::NotFound => "路径不存在",
        io::ErrorKind::PermissionDenied => "权限不足",
        _ => "文件系统访问失败",
    }
}

fn map_io_error(kind: io::ErrorKind) -> McpAnalysisError {
    match kind {
        io::ErrorKind::NotFound => McpAnalysisError::NotFound,
        io::ErrorKind::PermissionDenied => McpAnalysisError::PermissionDenied,
        _ => McpAnalysisError::ReadFailed,
    }
}

fn is_cancelled(cancel: Option<&CancellationToken>) -> bool {
    cancel.is_some_and(CancellationToken::is_cancelled)
}

pub(super) fn display_safe(text: &str) -> String {
    text.chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}
