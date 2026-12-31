//! Read-only format adapters for known MCP configuration families.
//!
//! Each adapter extracts only privacy-safe server fields and delegates server
//! validation to the existing 1.0 analyzer. OpenCode `environment`/`remote`
//! values, ZCode `env`/`headers`/`url` values, unknown fields and other
//! top-level JSON keys never enter the returned report, errors, Debug output or
//! logs. No network or process execution is available here.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value};
use vibecheck_core::{
    CancellationToken, MCP_STATIC_BOUNDARY_ZH, McpCheck, McpCheckKind, McpCheckOutcome,
    McpDiagnosticReport, McpServerReport,
};

use super::analyzer::{
    aggregate_server_status, analyze_server, analyze_text, display_safe, finish_report_for_format,
    finish_report_with_description, has_remote_endpoint, parse_jsonc_value, server_summary,
};
use super::codex_toml::{analyze_codex_toml, analyze_grok_toml};
use super::{McpAnalysisError, McpEnvironmentProbe};
use crate::ecosystem::McpConfigFormat;
use crate::process::ExecutableResolver;

pub(super) fn analyze_with_format(
    path_label: &str,
    path: Option<&Path>,
    text: &str,
    format_hint: Option<McpConfigFormat>,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
    cancel: Option<&CancellationToken>,
) -> Result<McpDiagnosticReport, McpAnalysisError> {
    if is_cancelled(cancel) {
        return Err(McpAnalysisError::Cancelled);
    }
    let format = format_hint.unwrap_or_else(|| detect_format(path, text));
    match format {
        McpConfigFormat::Unsupported => Ok(unsupported_format_report(path_label)),
        McpConfigFormat::JsonStandard => {
            analyze_text(path_label, text, resolver, environment, cancel)
        }
        McpConfigFormat::CodexToml => {
            analyze_codex_toml(path_label, text, resolver, environment, cancel)
        }
        McpConfigFormat::OpenCodeJson => {
            analyze_opencode_json(path_label, text, resolver, environment, cancel)
        }
        McpConfigFormat::ZCodeJson => {
            analyze_zcode_json(path_label, text, resolver, environment, cancel)
        }
        McpConfigFormat::CrushJson => {
            analyze_flat_mcp_json(path_label, text, "Crush", resolver, environment, cancel)
        }
        McpConfigFormat::ClineJson => {
            analyze_cline_json(path_label, text, resolver, environment, cancel)
        }
        McpConfigFormat::ZedJson => {
            analyze_zed_json(path_label, text, resolver, environment, cancel)
        }
        McpConfigFormat::LiveAgentJson => {
            analyze_live_agent_json(path_label, text, resolver, environment, cancel)
        }
        McpConfigFormat::OiJson => analyze_oi_json(path_label, text, resolver, environment, cancel),
        McpConfigFormat::FxJson => analyze_fx_json(path_label, text, resolver, environment, cancel),
        McpConfigFormat::OpenClawJson => {
            analyze_flat_mcp_json(path_label, text, "OpenClaw", resolver, environment, cancel)
        }
        McpConfigFormat::GrokToml => {
            analyze_grok_toml(path_label, text, resolver, environment, cancel)
        }
    }
}

pub(super) fn unsupported_format_report(path_label: &str) -> McpDiagnosticReport {
    let check = McpCheck::new(
        McpCheckKind::FormatSupport,
        "配置格式适配",
        McpCheckOutcome::Failed,
        "该 MCP 配置位置声明的格式不在静态只读适配范围内，未读取或解析配置内容；不能据此判断服务器是否已配置。",
    )
    .with_recommendation(
        "请选择明确受支持的格式；VibeCheck 不会猜测 YAML、patch 或专有形状，也不会自动改写配置。",
    );
    finish_report_with_description(
        path_label,
        vec![check],
        Vec::new(),
        "未解析该配置内容：该格式不在自动只读适配范围内；未执行配置中的 command 或 args，未读取或保存 env、headers 或 URL，未访问网络，未进行 MCP 协议握手。",
    )
}

fn detect_format(path: Option<&Path>, text: &str) -> McpConfigFormat {
    if let Some(path) = path {
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let has_ancestor = |name: &str| {
            path.components().any(|component| {
                component
                    .as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(name)
            })
        };
        if path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("toml"))
        {
            if has_ancestor(".grok") || has_ancestor(".kigi") || has_ancestor("agent-home") {
                return McpConfigFormat::GrokToml;
            }
            return McpConfigFormat::CodexToml;
        }
        if file_name.eq_ignore_ascii_case("opencode.json")
            || file_name.eq_ignore_ascii_case("opencode.jsonc")
        {
            return McpConfigFormat::OpenCodeJson;
        }
        if file_name.eq_ignore_ascii_case("config.json") && has_ancestor(".zcode") {
            return McpConfigFormat::ZCodeJson;
        }
        if file_name.eq_ignore_ascii_case("crush.json") {
            return McpConfigFormat::CrushJson;
        }
        if file_name.eq_ignore_ascii_case("cline_mcp_settings.json") {
            return McpConfigFormat::ClineJson;
        }
        if file_name.eq_ignore_ascii_case("config.json.live-mcp.json") {
            return McpConfigFormat::LiveAgentJson;
        }
        if file_name.eq_ignore_ascii_case("openclaw.json") {
            return McpConfigFormat::OpenClawJson;
        }
        if file_name.eq_ignore_ascii_case("settings.json") && has_ancestor(".zed") {
            return McpConfigFormat::ZedJson;
        }
        if file_name.eq_ignore_ascii_case("mcp.json") && has_ancestor(".fx") {
            return McpConfigFormat::FxJson;
        }
        if file_name.eq_ignore_ascii_case("mcp.json") && has_ancestor("oi") {
            return McpConfigFormat::OiJson;
        }
    }

    if let Ok(Value::Object(root)) = parse_jsonc_value(text) {
        if root.contains_key("context_servers") {
            return McpConfigFormat::ZedJson;
        }
        if root.get("servers").is_some_and(|servers| {
            servers.as_array().is_some_and(|items| {
                items.iter().any(|item| {
                    item.as_object().is_some_and(|object| {
                        object.contains_key("id")
                            && (object.contains_key("transport")
                                || object.contains_key("command")
                                || object.contains_key("url"))
                    })
                })
            })
        }) {
            return McpConfigFormat::LiveAgentJson;
        }
        if root.contains_key("mcpServers") || root.contains_key("servers") {
            return McpConfigFormat::JsonStandard;
        }
        if let Some(mcp) = root.get("mcp") {
            let Value::Object(mcp) = mcp else {
                // A present `mcp` field is an OpenCode-shaped config even when
                // its type is wrong; the adapter reports an explicit failure.
                return McpConfigFormat::OpenCodeJson;
            };
            if looks_like_opencode(mcp) {
                return McpConfigFormat::OpenCodeJson;
            }
            if mcp.contains_key("servers") {
                return McpConfigFormat::ZCodeJson;
            }
            // An `mcp` object with neither shape is reported by the OpenCode
            // adapter as an explicit format/shape failure, never as empty.
            return McpConfigFormat::OpenCodeJson;
        }
    }
    McpConfigFormat::JsonStandard
}

fn looks_like_opencode(mcp: &Map<String, Value>) -> bool {
    for (name, value) in mcp {
        let Some(object) = value.as_object() else {
            continue;
        };
        if name == "servers"
            && !object.contains_key("type")
            && !object.contains_key("command")
            && !object.contains_key("url")
        {
            // OpenCode 2's `mcp.servers` map has no type/command/url at the
            // map level; ZCode uses this same key for its server map. Inspect
            // the map's entries so an OpenCode 2 file with an arbitrary name
            // is still detected by content.
            if object.values().any(|entry| {
                entry.as_object().is_some_and(|entry| {
                    matches!(
                        entry.get("type").and_then(Value::as_str),
                        Some("local" | "remote")
                    ) || entry.get("command").is_some_and(Value::is_array)
                        || entry.contains_key("environment")
                })
            }) {
                return true;
            }
            continue;
        }
        if matches!(
            object.get("type").and_then(Value::as_str),
            Some("local" | "remote")
        ) || object.get("command").is_some_and(Value::is_array)
            || object.contains_key("environment")
        {
            return true;
        }
    }
    false
}

fn json_syntax_failed_report(
    path_label: &str,
    text: &str,
    format_label: &str,
) -> McpDiagnosticReport {
    let (line, column, reason) = match serde_json::from_str::<Value>(text) {
        Ok(_) => (1, 1, "数据类型不符合 JSON 规则"),
        Err(error) => (
            error.line(),
            error.column(),
            match error.classify() {
                serde_json::error::Category::Io => "读取文本失败",
                serde_json::error::Category::Syntax => "语法不符合 JSON 规则",
                serde_json::error::Category::Data => "数据类型不符合 JSON 规则",
                serde_json::error::Category::Eof => "JSON 文本提前结束",
            },
        ),
    };
    let check = McpCheck::new(
        McpCheckKind::JsonSyntax,
        "JSON 语法",
        McpCheckOutcome::Failed,
        format!("JSON 语法错误：第 {line} 行，第 {column} 列（{reason}）。未回显配置内容。"),
    )
    .with_recommendation(
        "请用 JSON 编辑器修正语法并确认文件完整；VibeCheck 不会执行或自动改写配置。",
    );
    finish_report_for_format(path_label, vec![check], Vec::new(), format_label)
}

fn parse_adapter_json(
    path_label: &str,
    text: &str,
    format_label: &str,
) -> Result<Value, Box<McpDiagnosticReport>> {
    parse_jsonc_value(text)
        .map_err(|_| Box::new(json_syntax_failed_report(path_label, text, format_label)))
}

fn analyze_opencode_json(
    path_label: &str,
    text: &str,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
    cancel: Option<&CancellationToken>,
) -> Result<McpDiagnosticReport, McpAnalysisError> {
    const FORMAT_LABEL: &str = "OpenCode JSON 的 mcp 字段";
    if is_cancelled(cancel) {
        return Err(McpAnalysisError::Cancelled);
    }
    let parsed = match parse_adapter_json(path_label, text, FORMAT_LABEL) {
        Ok(value) => value,
        Err(report) => return Ok(*report),
    };
    if is_cancelled(cancel) {
        return Err(McpAnalysisError::Cancelled);
    }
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
                "请使用包含 mcp（服务器名称 → 配置对象）字段的 OpenCode JSON 配置。",
            ),
        );
        return Ok(finish_report_for_format(
            path_label,
            file_checks,
            Vec::new(),
            FORMAT_LABEL,
        ));
    };
    file_checks.push(McpCheck::new(
        McpCheckKind::RootStructure,
        "顶层配置对象",
        McpCheckOutcome::Passed,
        "顶层是 JSON 对象。",
    ));
    let Some(mcp_value) = root.get("mcp") else {
        file_checks.push(
            McpCheck::new(
                McpCheckKind::ServerCollection,
                "OpenCode mcp 服务器集合",
                McpCheckOutcome::Failed,
                "顶层对象缺少 mcp 字段，无法定位 OpenCode 服务器集合。",
            )
            .with_recommendation(
                "请添加 mcp 对象，并在其中配置 type 为 local 或 remote 的服务器条目。",
            ),
        );
        return Ok(finish_report_for_format(
            path_label,
            file_checks,
            Vec::new(),
            FORMAT_LABEL,
        ));
    };
    let Value::Object(mcp) = mcp_value else {
        file_checks.push(
            McpCheck::new(
                McpCheckKind::ServerCollection,
                "OpenCode mcp 服务器集合",
                McpCheckOutcome::Failed,
                format!(
                    "OpenCode 的 mcp 必须是对象（服务器名称 → 配置对象），实际为{}。",
                    json_type_name(mcp_value)
                ),
            )
            .with_recommendation("请将 mcp 修正为 JSON 对象后重新分析。"),
        );
        return Ok(finish_report_for_format(
            path_label,
            file_checks,
            Vec::new(),
            FORMAT_LABEL,
        ));
    };

    let v2_active = mcp
        .get("servers")
        .and_then(Value::as_object)
        .is_some_and(|servers| {
            !servers.contains_key("type")
                && !servers.contains_key("command")
                && !servers.contains_key("url")
        });
    let mut entries: BTreeMap<String, &Value> = BTreeMap::new();
    for (name, value) in mcp {
        if v2_active && name == "servers" {
            continue;
        }
        entries.insert(name.clone(), value);
    }
    if v2_active && let Some(Value::Object(servers)) = mcp.get("servers") {
        for (name, value) in servers {
            entries.insert(name.clone(), value);
        }
    }

    if entries.is_empty() {
        file_checks.push(
            McpCheck::new(
                McpCheckKind::ServerCollection,
                "OpenCode mcp 服务器集合为空",
                McpCheckOutcome::Warning,
                "配置可以解析且找到了 mcp 对象，但其中没有任何服务器条目；空集合不视为静态检查通过。",
            )
            .with_recommendation(
                "请添加至少一个 MCP 服务器配置，或确认导入了正确的 OpenCode 配置文件。",
            ),
        );
    } else {
        file_checks.push(McpCheck::new(
            McpCheckKind::ServerCollection,
            "OpenCode mcp 服务器集合",
            McpCheckOutcome::Passed,
            format!(
                "OpenCode mcp 是 JSON 对象，包含 {} 个服务器条目。",
                entries.len()
            ),
        ));
    }

    let mut servers = Vec::with_capacity(entries.len());
    for (name, value) in entries {
        if is_cancelled(cancel) {
            return Err(McpAnalysisError::Cancelled);
        }
        servers.push(analyze_opencode_server(&name, value, resolver, environment));
    }
    if is_cancelled(cancel) {
        return Err(McpAnalysisError::Cancelled);
    }
    Ok(finish_report_for_format(
        path_label,
        file_checks,
        servers,
        FORMAT_LABEL,
    ))
}

fn analyze_opencode_server(
    name: &str,
    value: &Value,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
) -> McpServerReport {
    let safe_name = display_safe(name);
    let Some(object) = value.as_object() else {
        return analyze_server(&safe_name, value, resolver, environment);
    };
    match object.get("type").and_then(Value::as_str) {
        Some("local") => analyze_opencode_local(&safe_name, object, resolver, environment),
        Some("remote") => remote_server_report(&safe_name),
        _ => failed_format_server(
            &safe_name,
            format!(
                "OpenCode MCP 服务器“{safe_name}”的 type 缺失或不是受支持的 local / remote；未猜测命令形状，也未执行任何进程。"
            ),
        ),
    }
}

fn analyze_opencode_local(
    safe_name: &str,
    object: &Map<String, Value>,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
) -> McpServerReport {
    let mut normalized = Map::new();
    match object.get("command") {
        Some(Value::Array(items)) => {
            let Some(Value::String(first)) = items.first() else {
                return failed_format_server(
                    safe_name,
                    format!(
                        "OpenCode local 服务器“{safe_name}”的 command 数组首项必须是非空字符串程序名；未执行任何进程。"
                    ),
                );
            };
            if first.trim().is_empty() {
                return failed_format_server(
                    safe_name,
                    format!(
                        "OpenCode local 服务器“{safe_name}”的 command 数组首项不能为空或仅包含空白；未执行任何进程。"
                    ),
                );
            }
            normalized.insert("command".to_owned(), Value::String(first.clone()));
            let arguments = items[1..]
                .iter()
                .map(|item| match item {
                    Value::String(value) => Value::String(value.clone()),
                    other => placeholder_for(other),
                })
                .collect::<Vec<_>>();
            normalized.insert("args".to_owned(), Value::Array(arguments));
        }
        Some(_) => {
            return failed_format_server(
                safe_name,
                format!(
                    "OpenCode local 服务器“{safe_name}”的 command 必须是字符串数组（首项程序、其余参数）；未猜测其它形状，也未执行任何进程。"
                ),
            );
        }
        None => {}
    }
    if let Some(environment_value) = object.get("environment") {
        let sanitized = match environment_value {
            Value::Object(values) => Value::Object(sanitize_string_map(values)),
            other => placeholder_for(other),
        };
        normalized.insert("env".to_owned(), sanitized);
    }
    if let Some(cwd) = object.get("cwd") {
        let sanitized = match cwd {
            Value::String(value) => Value::String(value.clone()),
            other => placeholder_for(other),
        };
        normalized.insert("cwd".to_owned(), sanitized);
    }
    let normalized_value = Value::Object(normalized);
    analyze_server(safe_name, &normalized_value, resolver, environment)
}

fn analyze_zcode_json(
    path_label: &str,
    text: &str,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
    cancel: Option<&CancellationToken>,
) -> Result<McpDiagnosticReport, McpAnalysisError> {
    const FORMAT_LABEL: &str = "ZCode JSON 的 mcp.servers 字段";
    if is_cancelled(cancel) {
        return Err(McpAnalysisError::Cancelled);
    }
    let parsed = match parse_adapter_json(path_label, text, FORMAT_LABEL) {
        Ok(value) => value,
        Err(report) => return Ok(*report),
    };
    if is_cancelled(cancel) {
        return Err(McpAnalysisError::Cancelled);
    }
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
            .with_recommendation("请使用包含 mcp.servers 对象的 ZCode JSON 配置。"),
        );
        return Ok(finish_report_for_format(
            path_label,
            file_checks,
            Vec::new(),
            FORMAT_LABEL,
        ));
    };
    file_checks.push(McpCheck::new(
        McpCheckKind::RootStructure,
        "顶层配置对象",
        McpCheckOutcome::Passed,
        "顶层是 JSON 对象。",
    ));
    let Some(Value::Object(mcp)) = root.get("mcp") else {
        let (outcome, explanation) = if root.contains_key("mcp") {
            (
                McpCheckOutcome::Failed,
                "ZCode 的 mcp 必须是 JSON 对象，实际类型无效，无法定位 mcp.servers。",
            )
        } else {
            (
                McpCheckOutcome::Failed,
                "顶层对象缺少 mcp 字段，无法定位 ZCode mcp.servers 服务器集合。",
            )
        };
        file_checks.push(
            McpCheck::new(
                McpCheckKind::ServerCollection,
                "ZCode mcp.servers 服务器集合",
                outcome,
                explanation,
            )
            .with_recommendation(
                "请使用参考格式的 mcp.servers 对象配置 ZCode 本地 MCP 服务器后重新分析。",
            ),
        );
        return Ok(finish_report_for_format(
            path_label,
            file_checks,
            Vec::new(),
            FORMAT_LABEL,
        ));
    };
    let Some(Value::Object(entries)) = mcp.get("servers") else {
        let explanation = if mcp.contains_key("servers") {
            "ZCode 的 mcp.servers 必须是对象（服务器名称 → 配置对象），实际类型无效。"
        } else {
            "ZCode 的 mcp 对象缺少 servers 字段，无法定位服务器集合。"
        };
        file_checks.push(
            McpCheck::new(
                McpCheckKind::ServerCollection,
                "ZCode mcp.servers 服务器集合",
                McpCheckOutcome::Failed,
                explanation,
            )
            .with_recommendation("请将 mcp.servers 配置为服务器名称到配置对象的 JSON 对象。"),
        );
        return Ok(finish_report_for_format(
            path_label,
            file_checks,
            Vec::new(),
            FORMAT_LABEL,
        ));
    };
    if entries.is_empty() {
        file_checks.push(
            McpCheck::new(
                McpCheckKind::ServerCollection,
                "ZCode mcp.servers 服务器集合为空",
                McpCheckOutcome::Warning,
                "配置可以解析且找到了 mcp.servers，但其中没有任何服务器条目；空集合不视为静态检查通过。",
            )
            .with_recommendation(
                "请添加至少一个 MCP 服务器配置，或确认导入了正确的 ZCode 配置文件。",
            ),
        );
    } else {
        file_checks.push(McpCheck::new(
            McpCheckKind::ServerCollection,
            "ZCode mcp.servers 服务器集合",
            McpCheckOutcome::Passed,
            format!(
                "ZCode mcp.servers 是 JSON 对象，包含 {} 个服务器条目。",
                entries.len()
            ),
        ));
    }

    let mut servers = Vec::with_capacity(entries.len());
    for (name, value) in entries {
        if is_cancelled(cancel) {
            return Err(McpAnalysisError::Cancelled);
        }
        let safe_name = display_safe(name);
        servers.push(match value.as_object() {
            Some(object) => analyze_zcode_server(&safe_name, object, resolver, environment),
            None => analyze_server(&safe_name, value, resolver, environment),
        });
    }
    if is_cancelled(cancel) {
        return Err(McpAnalysisError::Cancelled);
    }
    Ok(finish_report_for_format(
        path_label,
        file_checks,
        servers,
        FORMAT_LABEL,
    ))
}

fn analyze_zcode_server(
    safe_name: &str,
    object: &Map<String, Value>,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
) -> McpServerReport {
    let url_present = match object.get("url") {
        None | Some(Value::Null) => false,
        Some(Value::String(url)) => !url.trim().is_empty(),
        Some(_) => {
            return failed_format_server(
                safe_name,
                format!(
                    "ZCode 服务器“{safe_name}”的 url 字段类型无效；未保存 URL，也未猜测远程或本地配置。"
                ),
            );
        }
    };
    if url_present {
        return remote_server_report(safe_name);
    }
    match object.get("type") {
        None | Some(Value::Null) => {}
        Some(Value::String(kind))
            if kind.eq_ignore_ascii_case("stdio") || kind.eq_ignore_ascii_case("local") => {}
        Some(Value::String(_)) => {
            return failed_format_server(
                safe_name,
                format!(
                    "ZCode 服务器“{safe_name}”的 type 不匹配受支持的本地 stdio 形状或缺少可用 url；未猜测命令形状，也未执行任何进程。"
                ),
            );
        }
        Some(_) => {
            return failed_format_server(
                safe_name,
                format!(
                    "ZCode 服务器“{safe_name}”的 type 字段不是字符串；未猜测命令形状，也未执行任何进程。"
                ),
            );
        }
    }
    let mut normalized = Map::new();
    if let Some(command) = object.get("command") {
        normalized.insert(
            "command".to_owned(),
            match command {
                Value::String(value) => Value::String(value.clone()),
                other => placeholder_for(other),
            },
        );
    }
    if let Some(args) = object.get("args") {
        normalized.insert(
            "args".to_owned(),
            match args {
                Value::Array(items) => Value::Array(
                    items
                        .iter()
                        .map(|item| match item {
                            Value::String(value) => Value::String(value.clone()),
                            other => placeholder_for(other),
                        })
                        .collect(),
                ),
                other => placeholder_for(other),
            },
        );
    }
    if let Some(env) = object.get("env") {
        normalized.insert(
            "env".to_owned(),
            match env {
                Value::Object(values) => Value::Object(sanitize_string_map(values)),
                other => placeholder_for(other),
            },
        );
    }
    if let Some(cwd) = object.get("cwd") {
        normalized.insert(
            "cwd".to_owned(),
            match cwd {
                Value::String(value) => Value::String(value.clone()),
                other => placeholder_for(other),
            },
        );
    }
    let normalized_value = Value::Object(normalized);
    analyze_server(safe_name, &normalized_value, resolver, environment)
}

fn sanitize_string_map(values: &Map<String, Value>) -> Map<String, Value> {
    values
        .iter()
        .map(|(name, value)| {
            let sanitized = match value {
                Value::String(text) => Value::String(text.clone()),
                other => placeholder_for(other),
            };
            (name.clone(), sanitized)
        })
        .collect()
}

fn placeholder_for(value: &Value) -> Value {
    match value {
        Value::Null => Value::Null,
        Value::Bool(_) => Value::Bool(false),
        Value::Number(_) => Value::from(0_i64),
        Value::String(_) => Value::String(String::new()),
        Value::Array(_) => Value::Array(Vec::new()),
        Value::Object(_) => Value::Object(Map::new()),
    }
}

fn failed_format_server(safe_name: &str, explanation: String) -> McpServerReport {
    let checks = vec![
        McpCheck::new(
            McpCheckKind::FormatSupport,
            "配置格式适配",
            McpCheckOutcome::Failed,
            explanation,
        )
        .with_recommendation(
            "请按该客户端的 MCP 配置格式修正此服务器条目后重新分析；VibeCheck 不会猜测命令或执行配置。",
        ),
        McpCheck::new(
            McpCheckKind::CommandField,
            "command 字段",
            McpCheckOutcome::Unknown,
            "服务器配置格式不受支持或形状无效，未解析 command 字段。",
        ),
        McpCheck::new(
            McpCheckKind::CommandResolution,
            "启动命令解析",
            McpCheckOutcome::Unknown,
            "命令字段无效或格式不受支持，未执行文件系统路径解析。",
        ),
        McpCheck::new(
            McpCheckKind::WorkingDirectory,
            "工作目录",
            McpCheckOutcome::Unknown,
            "服务器配置格式无效，未检查工作目录。",
        ),
        McpCheck::new(
            McpCheckKind::EnvironmentReferences,
            "环境变量引用",
            McpCheckOutcome::Unknown,
            "服务器配置格式无效，未扫描环境变量引用。",
        ),
    ];
    let status = aggregate_server_status(&checks);
    McpServerReport {
        name: safe_name.to_owned(),
        command: None,
        argument_count: 0,
        environment_variable_names: Vec::new(),
        environment_references: Vec::new(),
        resolved_command_path: None,
        working_directory: None,
        status,
        summary: server_summary(status),
        checks,
    }
}

fn local_fields(entry: &Map<String, Value>) -> Value {
    let mut normalized = Map::new();
    for key in ["command", "args", "env", "cwd"] {
        if let Some(value) = entry.get(key) {
            normalized.insert(key.to_owned(), value.clone());
        }
    }
    Value::Object(normalized)
}

fn remote_marker() -> Value {
    let mut normalized = Map::new();
    normalized.insert(
        "url".to_owned(),
        Value::String("https://remote.invalid/mcp".to_owned()),
    );
    Value::Object(normalized)
}

fn shape_failure_report(
    path_label: &str,
    format_label: &str,
    explanation: &'static str,
) -> McpDiagnosticReport {
    let check = McpCheck::new(
        McpCheckKind::RootStructure,
        "配置结构",
        McpCheckOutcome::Failed,
        explanation,
    )
    .with_recommendation(
        "请按对应 Agent 的 MCP 配置格式修正；VibeCheck 不猜测顶层结构，也不执行或改写配置。",
    );
    finish_report_for_format(path_label, vec![check], Vec::new(), format_label)
}

fn analyze_normalized_entries(
    path_label: &str,
    entries: Map<String, Value>,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
    cancel: Option<&CancellationToken>,
) -> Result<McpDiagnosticReport, McpAnalysisError> {
    let mut root = Map::new();
    root.insert("mcpServers".to_owned(), Value::Object(entries));
    analyze_text(
        path_label,
        &Value::Object(root).to_string(),
        resolver,
        environment,
        cancel,
    )
}

fn analyze_flat_mcp_json(
    path_label: &str,
    text: &str,
    flavor: &str,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
    cancel: Option<&CancellationToken>,
) -> Result<McpDiagnosticReport, McpAnalysisError> {
    let format_label = [flavor, " JSON"].concat();
    let parsed = match parse_adapter_json(path_label, text, &format_label) {
        Ok(value) => value,
        Err(report) => return Ok(*report),
    };
    let Some(root) = parsed.as_object() else {
        return Ok(shape_failure_report(
            path_label,
            &format_label,
            "配置顶层必须是 JSON 对象。",
        ));
    };
    let entries = if flavor == "OpenClaw" {
        root.get("mcp")
            .and_then(Value::as_object)
            .and_then(|mcp| mcp.get("servers"))
            .and_then(Value::as_object)
    } else {
        root.get("mcp").and_then(Value::as_object)
    };
    let Some(entries) = entries else {
        return Ok(shape_failure_report(
            path_label,
            &format_label,
            if flavor == "OpenClaw" {
                "缺少对象字段 mcp.servers。"
            } else {
                "缺少对象字段 mcp。"
            },
        ));
    };
    let mut normalized = Map::new();
    for (name, value) in entries {
        let safe_value = match value.as_object() {
            Some(object) if has_remote_endpoint(object) => remote_marker(),
            Some(object) => local_fields(object),
            None => value.clone(),
        };
        normalized.insert(name.clone(), safe_value);
    }
    analyze_normalized_entries(path_label, normalized, resolver, environment, cancel)
}

fn analyze_cline_json(
    path_label: &str,
    text: &str,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
    cancel: Option<&CancellationToken>,
) -> Result<McpDiagnosticReport, McpAnalysisError> {
    let parsed = match parse_adapter_json(path_label, text, "Cline JSON") {
        Ok(value) => value,
        Err(report) => return Ok(*report),
    };
    let Some(entries) = parsed
        .as_object()
        .and_then(|root| root.get("mcpServers"))
        .and_then(Value::as_object)
    else {
        return Ok(shape_failure_report(
            path_label,
            "Cline JSON",
            "缺少对象字段 mcpServers。",
        ));
    };
    let mut normalized = Map::new();
    for (name, value) in entries {
        let safe_value = match value.as_object() {
            Some(object) => {
                let source = object
                    .get("transport")
                    .and_then(Value::as_object)
                    .unwrap_or(object);
                if has_remote_endpoint(source) || has_remote_endpoint(object) {
                    remote_marker()
                } else {
                    local_fields(source)
                }
            }
            None => value.clone(),
        };
        normalized.insert(name.clone(), safe_value);
    }
    analyze_normalized_entries(path_label, normalized, resolver, environment, cancel)
}

fn analyze_zed_json(
    path_label: &str,
    text: &str,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
    cancel: Option<&CancellationToken>,
) -> Result<McpDiagnosticReport, McpAnalysisError> {
    let parsed = match parse_adapter_json(path_label, text, "Zed JSON") {
        Ok(value) => value,
        Err(report) => return Ok(*report),
    };
    let Some(entries) = parsed
        .as_object()
        .and_then(|root| root.get("context_servers"))
        .and_then(Value::as_object)
    else {
        return Ok(shape_failure_report(
            path_label,
            "Zed JSON",
            "缺少对象字段 context_servers。",
        ));
    };
    let mut normalized = Map::new();
    for (name, value) in entries {
        let safe_value = match value.as_object() {
            Some(object) if has_remote_endpoint(object) => remote_marker(),
            Some(object) => local_fields(object),
            None => value.clone(),
        };
        normalized.insert(name.clone(), safe_value);
    }
    analyze_normalized_entries(path_label, normalized, resolver, environment, cancel)
}

fn analyze_live_agent_json(
    path_label: &str,
    text: &str,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
    cancel: Option<&CancellationToken>,
) -> Result<McpDiagnosticReport, McpAnalysisError> {
    let parsed = match parse_adapter_json(path_label, text, "LiveAgent JSON") {
        Ok(value) => value,
        Err(report) => return Ok(*report),
    };
    let Some(entries) = parsed
        .as_object()
        .and_then(|root| root.get("servers"))
        .and_then(Value::as_array)
    else {
        return Ok(shape_failure_report(
            path_label,
            "LiveAgent JSON",
            "缺少数组字段 servers。",
        ));
    };
    let mut normalized = Map::new();
    for value in entries {
        let Some(object) = value.as_object() else {
            continue;
        };
        let Some(name) = object
            .get("id")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        if normalized.contains_key(name) {
            continue;
        }
        let transport = object
            .get("transport")
            .and_then(Value::as_str)
            .map(|value| value.trim().to_ascii_lowercase());
        let is_remote = match transport.as_deref() {
            Some("http") => true,
            Some("stdio") => false,
            _ => has_remote_endpoint(object),
        };
        let safe_value = if is_remote {
            remote_marker()
        } else {
            local_fields(object)
        };
        normalized.insert(name.to_owned(), safe_value);
    }
    analyze_normalized_entries(path_label, normalized, resolver, environment, cancel)
}

fn analyze_oi_json(
    path_label: &str,
    text: &str,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
    cancel: Option<&CancellationToken>,
) -> Result<McpDiagnosticReport, McpAnalysisError> {
    let parsed = match parse_adapter_json(path_label, text, "oi JSON") {
        Ok(value) => value,
        Err(report) => return Ok(*report),
    };
    let Some(root) = parsed.as_object() else {
        return Ok(shape_failure_report(
            path_label,
            "oi JSON",
            "配置顶层必须是 JSON 对象。",
        ));
    };
    let entries = if let Some(servers) = root.get("servers") {
        servers.as_object()
    } else if let Some(servers) = root.get("mcpServers") {
        servers.as_object()
    } else {
        None
    };
    let Some(entries) = entries else {
        return Ok(shape_failure_report(
            path_label,
            "oi JSON",
            "缺少对象字段 servers（或回退的 mcpServers）。",
        ));
    };
    let mut normalized = Map::new();
    for (name, value) in entries {
        let safe_value = match value.as_object() {
            Some(object) if has_remote_endpoint(object) => remote_marker(),
            Some(object) => {
                let mut fields = local_fields(object);
                if let (Some(fields), Some(Value::Object(env))) =
                    (fields.as_object_mut(), object.get("env"))
                {
                    let mut refs = Map::new();
                    for (env_name, env_value) in env {
                        let normalized_value = match env_value {
                            Value::Object(reference)
                                if reference
                                    .get("env")
                                    .and_then(Value::as_str)
                                    .is_some_and(|name| !name.trim().is_empty()) =>
                            {
                                let referenced = reference
                                    .get("env")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default();
                                Value::String(["${", referenced, "}"].concat())
                            }
                            other => other.clone(),
                        };
                        refs.insert(env_name.clone(), normalized_value);
                    }
                    fields.insert("env".to_owned(), Value::Object(refs));
                }
                fields
            }
            None => value.clone(),
        };
        normalized.insert(name.clone(), safe_value);
    }
    analyze_normalized_entries(path_label, normalized, resolver, environment, cancel)
}

fn analyze_fx_json(
    path_label: &str,
    text: &str,
    resolver: &dyn ExecutableResolver,
    environment: &dyn McpEnvironmentProbe,
    cancel: Option<&CancellationToken>,
) -> Result<McpDiagnosticReport, McpAnalysisError> {
    let parsed = match parse_adapter_json(path_label, text, "fx JSON") {
        Ok(value) => value,
        Err(report) => return Ok(*report),
    };
    let Some(root) = parsed.as_object() else {
        return Ok(shape_failure_report(
            path_label,
            "fx JSON",
            "配置顶层必须是 JSON 对象。",
        ));
    };
    let entries = if let Some(mcp) = root.get("mcp") {
        mcp.as_object()
    } else if let Some(servers) = root.get("mcpServers") {
        servers.as_object()
    } else {
        None
    };
    let Some(entries) = entries else {
        return Ok(shape_failure_report(
            path_label,
            "fx JSON",
            "缺少对象字段 mcp 或 mcpServers。",
        ));
    };
    let mut normalized = Map::new();
    for (name, value) in entries {
        let Some(object) = value.as_object() else {
            normalized.insert(name.clone(), value.clone());
            continue;
        };
        let kind = object
            .get("type")
            .and_then(Value::as_str)
            .map(|value| value.trim().to_ascii_lowercase());
        if matches!(
            kind.as_deref(),
            Some("http" | "streamable-http" | "streamablehttp" | "sse")
        ) {
            normalized.insert(name.clone(), remote_marker());
            continue;
        }
        if kind.is_none() && has_remote_endpoint(object) {
            continue;
        }
        let mut fields = local_fields(object);
        if let Some(fields_object) = fields.as_object_mut() {
            fields_object.remove("env");
            if let Some(env) = object.get("environment").or_else(|| object.get("env")) {
                fields_object.insert("env".to_owned(), env.clone());
            }
            if let Some(Value::Array(parts)) = object.get("command")
                && !parts.is_empty()
                && parts.iter().all(Value::is_string)
                && let Some(first) = parts.first().and_then(Value::as_str)
            {
                fields_object.insert("command".to_owned(), Value::String(first.to_owned()));
                let mut args = parts.iter().skip(1).cloned().collect::<Vec<_>>();
                match object.get("args") {
                    Some(Value::Array(extra)) => args.extend(extra.iter().cloned()),
                    Some(_) => {}
                    None => {}
                }
                fields_object.insert("args".to_owned(), Value::Array(args));
            }
        }
        normalized.insert(name.clone(), fields);
    }
    analyze_normalized_entries(path_label, normalized, resolver, environment, cancel)
}

pub(super) fn remote_server_report(safe_name: &str) -> McpServerReport {
    let checks = vec![
        McpCheck::new(
            McpCheckKind::RemoteTransport,
            "远程 MCP（非本地命令）",
            McpCheckOutcome::Warning,
            "远程 MCP，不在本地命令静态检查范围；未读取或保存 URL、headers，未发起网络请求，也不代表已连接或服务器正常。",
        ),
        McpCheck::new(
            McpCheckKind::CommandField,
            "command 字段（远程不适用）",
            McpCheckOutcome::Unknown,
            "远程 MCP 不使用本地 command；未验证远程可用性，也不把此条目标记为正常命令。",
        ),
        McpCheck::new(
            McpCheckKind::CommandResolution,
            "启动命令解析（远程不适用）",
            McpCheckOutcome::Unknown,
            "远程 MCP 不执行本地可执行文件路径解析，也不进行网络探测。",
        ),
        McpCheck::new(
            McpCheckKind::WorkingDirectory,
            "工作目录（远程不适用）",
            McpCheckOutcome::Unknown,
            "远程 MCP 不适用本地工作目录检查。",
        ),
        McpCheck::new(
            McpCheckKind::EnvironmentReferences,
            "环境变量引用（远程未检查）",
            McpCheckOutcome::Unknown,
            "远程 MCP 的 URL 与 headers 不进入静态模型，未扫描或保存其中可能存在的变量或凭据。",
        ),
    ];
    let status = aggregate_server_status(&checks);
    McpServerReport {
        name: safe_name.to_owned(),
        command: None,
        argument_count: 0,
        environment_variable_names: Vec::new(),
        environment_references: Vec::new(),
        resolved_command_path: None,
        working_directory: None,
        status,
        summary: format!(
            "静态检查发现警告（未启动服务器）：远程 MCP，不在本地命令静态检查范围；未访问网络，也不代表已连接。{MCP_STATIC_BOUNDARY_ZH}"
        ),
        checks,
    }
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

fn is_cancelled(cancel: Option<&CancellationToken>) -> bool {
    cancel.is_some_and(CancellationToken::is_cancelled)
}
