//! Fixed MCP tool catalog and dispatch to the shared [`AgentService`].
//!
//! Tool names and arguments are a closed set. Invalid names, missing required
//! fields, wrong types, and unknown arguments are JSON-RPC `-32602` invalid
//! params; they are rejected before any service call. Runtime/service errors
//! become MCP tool results with `isError: true` and a redacted structured text
//! body. No raw argument value is ever interpolated into an error.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value, json};
use vibecheck_infrastructure::Redactor;

use crate::service::{
    AgentError, AgentService, ScanFormat, ScanOptions, SkillsOptions, context_for_home,
};

/// Exact closed set of tools exposed by `vibecheck-mcp`, in list order.
pub const TOOL_NAMES: [&str; 4] = [
    "vibecheck_scan",
    "vibecheck_agents",
    "vibecheck_skills",
    "vibecheck_inspect_mcp",
];

/// Returns the four MCP tool definitions (name/title/description/inputSchema
/// and read-only annotations). The result is rebuilt from constants on every
/// call and contains no user or environment data.
pub fn tool_definitions() -> Vec<Value> {
    let annotations = json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false
    });

    vec![
        json!({
            "name": "vibecheck_scan",
            "title": "VibeCheck 完整只读诊断",
            "description": "运行与 `vibecheck-cli scan --format json` 同源的完整只读诊断（系统、环境、Coding 工具、Agent 生态与 MCP 静态检查，共 29 项），返回脱敏的 Report JSON。会启动本机固定工具的只读版本探测，可能耗时数秒；不写历史或设置，不执行 MCP 配置中的命令，不访问网络。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mcp_config": {
                        "type": "string",
                        "description": "可选：一个本地 MCP 配置文件的路径。仅在本次诊断中由共享静态适配器分析并纳入报告；不执行其中配置的命令。"
                    }
                },
                "required": [],
                "additionalProperties": false
            },
            "annotations": annotations.clone()
        }),
        json!({
            "name": "vibecheck_agents",
            "title": "VibeCheck Agent 位置清单",
            "description": "列出 VibeCheck 已支持的固定本地 Agent/客户端位置元数据（id、名称、配置根、Skills 根目录、共享/跨读归属与 MCP 位置的存在性），共 69 项。只使用当前进程的用户环境，不读取配置文件内容、不启动任何 CLI、不写文件；输出已脱敏。",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": [],
                "additionalProperties": false
            },
            "annotations": annotations.clone()
        }),
        json!({
            "name": "vibecheck_skills",
            "title": "VibeCheck Skills 只读清点",
            "description": "只读清点当前用户环境中已支持 Agent 的用户级 Skills，返回脱敏 inventory（摘要、技能元数据与问题）。默认排除 status=invalid 记录并计入 excluded_invalid；将 include_invalid 设为 true 可包含。不会执行技能脚本、不写文件、不访问网络。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "include_invalid": {
                        "type": "boolean",
                        "description": "可选，默认 false。为 true 时同时返回 status=invalid 的 Skill 记录。"
                    }
                },
                "required": [],
                "additionalProperties": false
            },
            "annotations": annotations.clone()
        }),
        json!({
            "name": "vibecheck_inspect_mcp",
            "title": "VibeCheck MCP 配置静态分析",
            "description": "对一个显式本地 MCP 配置文件做静态只读分析（自动识别标准 JSON/JSONC、Codex/Grok TOML、OpenCode、ZCode、Crush、Cline、Zed、LiveAgent、oi、fx、OpenClaw 等；YAML/patch 等专有形状明确失败而不猜测），返回脱敏诊断报告。不执行配置中的 command/args，不启动服务器、不握手、不访问网络、不写文件；语法或结构错误作为 status=failed 的静态报告返回，文件不可读等业务错误通过 isError=true 返回。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "必填：要静态分析的本地 MCP 配置文件路径。"
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            },
            "annotations": annotations
        }),
    ]
}

/// Result of a successful argument-validation pass and tool dispatch.
#[derive(Clone, Debug, PartialEq)]
pub enum ToolOutcome {
    /// Tool completed (including diagnostic warning/failed reports, which are
    /// normal read-only results). `text` is compact JSON of `structured`.
    Success {
        /// Compact, redacted JSON text for MCP `content`.
        text: String,
        /// Full redacted result object for MCP `structuredContent`.
        structured: Value,
    },
    /// The service rejected the operation for a business/runtime reason.
    /// `text` is a compact, redacted `AgentError` JSON object.
    Error {
        /// Redacted error text for MCP `content`.
        text: String,
    },
}

impl ToolOutcome {
    /// Converts this outcome into the MCP `tools/call` result object.
    pub fn into_mcp_result(self) -> Value {
        match self {
            Self::Success { text, structured } => json!({
                "content": [{"type": "text", "text": text}],
                "structuredContent": structured,
                "isError": false
            }),
            Self::Error { text } => json!({
                "content": [{"type": "text", "text": text}],
                "isError": true
            }),
        }
    }
}

/// Errors detected by the MCP adapter itself (not VibeCheck diagnostics).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolCallError {
    /// Unknown tool, unknown argument, missing argument, or wrong type.
    InvalidParams(String),
    /// Unexpected adapter failure while serializing an already-safe result.
    Internal(String),
}

/// Validates `arguments` for `name` and executes exactly one read-only tool.
///
/// Error strings are generated only from constant tool/field names; argument
/// names and values from the request are never echoed.
pub fn call_tool(
    service: &AgentService,
    name: &str,
    arguments: &Map<String, Value>,
) -> Result<ToolOutcome, ToolCallError> {
    match name {
        "vibecheck_scan" => {
            only_arguments(arguments, &["mcp_config"], name)?;
            let mcp_config = optional_string(arguments, "mcp_config", name)?.map(PathBuf::from);
            let options = ScanOptions {
                format: ScanFormat::Json,
                mcp_config,
            };
            match service.scan(&options) {
                Ok(result) => {
                    let report = result.report_json.ok_or_else(|| {
                        ToolCallError::Internal("scan returned no JSON report".to_owned())
                    })?;
                    success(report)
                }
                Err(error) => Ok(business_error(error)),
            }
        }
        "vibecheck_agents" => {
            only_arguments(arguments, &[], name)?;
            let context = context_for_home(None);
            let result = service.agents(&context);
            success_from_serializable(result)
        }
        "vibecheck_skills" => {
            only_arguments(arguments, &["include_invalid"], name)?;
            let include_invalid =
                optional_bool(arguments, "include_invalid", name)?.unwrap_or(false);
            let context = context_for_home(None);
            let result = service.skills(&context, &SkillsOptions { include_invalid });
            success_from_serializable(result)
        }
        "vibecheck_inspect_mcp" => {
            only_arguments(arguments, &["path"], name)?;
            let path = required_string(arguments, "path", name)?;
            match service.inspect_mcp(Path::new(path)) {
                Ok(report) => success_from_serializable(report),
                Err(error) => Ok(business_error(error)),
            }
        }
        _ => Err(ToolCallError::InvalidParams("unknown tool".to_owned())),
    }
}

fn only_arguments(
    arguments: &Map<String, Value>,
    allowed: &[&str],
    tool: &str,
) -> Result<(), ToolCallError> {
    if arguments.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(ToolCallError::InvalidParams(if allowed.is_empty() {
            format!("{tool} takes no arguments")
        } else {
            format!(
                "unknown argument for {tool}; allowed fields: {}",
                allowed.join(", ")
            )
        }));
    }
    Ok(())
}

fn optional_string<'a>(
    arguments: &'a Map<String, Value>,
    field: &'static str,
    tool: &str,
) -> Result<Option<&'a str>, ToolCallError> {
    match arguments.get(field) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => Err(ToolCallError::InvalidParams(format!(
            "argument {field} for {tool} must be a string"
        ))),
    }
}

fn optional_bool(
    arguments: &Map<String, Value>,
    field: &'static str,
    tool: &str,
) -> Result<Option<bool>, ToolCallError> {
    match arguments.get(field) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(ToolCallError::InvalidParams(format!(
            "argument {field} for {tool} must be a boolean"
        ))),
    }
}

fn required_string<'a>(
    arguments: &'a Map<String, Value>,
    field: &'static str,
    tool: &str,
) -> Result<&'a str, ToolCallError> {
    match arguments.get(field) {
        Some(Value::String(value)) => Ok(value.as_str()),
        Some(_) => Err(ToolCallError::InvalidParams(format!(
            "argument {field} for {tool} must be a string"
        ))),
        None => Err(ToolCallError::InvalidParams(format!(
            "missing required argument {field} for {tool}"
        ))),
    }
}

fn success(value: Value) -> Result<ToolOutcome, ToolCallError> {
    if !value.is_object() {
        return Err(ToolCallError::Internal(
            "tool result is not a JSON object".to_owned(),
        ));
    }
    let text = serde_json::to_string(&value)
        .map_err(|_| ToolCallError::Internal("failed to serialize tool result".to_owned()))?;
    Ok(ToolOutcome::Success {
        text,
        structured: value,
    })
}

fn success_from_serializable<T: Serialize>(value: T) -> Result<ToolOutcome, ToolCallError> {
    let value = serde_json::to_value(value)
        .map_err(|_| ToolCallError::Internal("failed to serialize tool result".to_owned()))?;
    success(value)
}

fn business_error(error: AgentError) -> ToolOutcome {
    let payload = error.to_json();
    let text = Redactor::new().redact(&payload.to_string());
    ToolOutcome::Error { text }
}
