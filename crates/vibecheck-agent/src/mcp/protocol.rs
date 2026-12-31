//! JSON-RPC 2.0 + MCP stdio framing, lifecycle state, and response writing.
//!
//! This module deliberately uses only `std` and `serde_json`. Messages are
//! processed in input order on one thread; no response is emitted for a
//! notification (a valid request envelope without an `id`).

use std::io::{self, BufRead, Write};

use serde_json::{Map, Value, json};

use super::tools::{self, ToolCallError};
use crate::service::AgentService;

/// Binary name printed by `--version` and used in help.
pub const BINARY_NAME: &str = "vibecheck-mcp";
/// MCP server implementation name exposed in `initialize.serverInfo.name`.
pub const SERVER_INFO_NAME: &str = "vibecheck";
/// Maximum UTF-8 bytes retained for one input line before returning `-32700`.
/// The newline delimiter is not counted. Oversized input is drained to the
/// next newline so later messages remain aligned.
pub const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

/// Protocol revisions this server understands, oldest to newest.
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] = ["2024-11-05", "2025-03-26", "2025-06-18"];
/// Version returned for unknown client proposals and used in tool docs.
pub const LATEST_PROTOCOL_VERSION: &str = "2025-06-18";

/// JSON-RPC/MCP error codes used by this adapter.
pub const PARSE_ERROR: i64 = -32700;
/// Invalid JSON-RPC envelope.
pub const INVALID_REQUEST: i64 = -32600;
/// Unknown JSON-RPC method.
pub const METHOD_NOT_FOUND: i64 = -32601;
/// Invalid method/tool parameters.
pub const INVALID_PARAMS: i64 = -32602;
/// Unexpected adapter failure.
pub const INTERNAL_ERROR: i64 = -32603;
/// MCP lifecycle error for `tools/*` before a successful `initialize`.
pub const SERVER_NOT_INITIALIZED: i64 = -32002;

/// Bilingual, static server instructions returned by `initialize`.
pub const SERVER_INSTRUCTIONS: &str = "VibeCheck MCP 服务器只提供只读、本地的静态诊断：检查环境、Coding 工具、Agent 位置与 Skills 清单，并静态分析显式指定的 MCP 配置文件。不会修改文件、历史、设置或任何用户配置；不会执行 MCP 配置中的命令，不启动或连接被检查的服务器，不访问网络。工具输出已经脱敏；诊断结果仅表示配置完整性，不代表安全性、性能或兼容性。每次调用独立，诊断发现环境问题仍属于成功返回。\nVibeCheck is a read-only local diagnostics server. It never writes user configuration or history, executes commands found in MCP configs, performs MCP handshakes, or accesses the network. Results are redacted and describe configuration completeness, not security or performance.";

/// Negotiates an MCP protocol version.
///
/// A version in [`SUPPORTED_PROTOCOL_VERSIONS`] is echoed unchanged; any other
/// string receives [`LATEST_PROTOCOL_VERSION`] as required for mismatched
/// client proposals.
pub fn negotiate_protocol_version(requested: &str) -> &'static str {
    SUPPORTED_PROTOCOL_VERSIONS
        .iter()
        .find(|version| **version == requested)
        .copied()
        .unwrap_or(LATEST_PROTOCOL_VERSION)
}

/// Per-connection JSON-RPC/MCP state. One instance serves one process's
/// sequential stdio session and retains only the shared [`AgentService`] plus
/// the `initialized` lifecycle bit.
pub struct McpServer {
    service: AgentService,
    initialized: bool,
}

impl McpServer {
    /// Creates a connection in the pre-initialize state around `service`.
    pub fn new(service: AgentService) -> Self {
        Self {
            service,
            initialized: false,
        }
    }

    /// Creates a connection around the full real read-only service.
    pub fn with_default_service() -> Self {
        Self::new(AgentService::new())
    }

    /// Whether a valid `initialize` request has completed on this connection.
    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Handles one input line (with its line ending already removed).
    ///
    /// Returns `None` only for blank lines, valid notifications, and no-op
    /// client notifications. Invalid UTF-8, malformed JSON, invalid request
    /// envelopes, and requests return one JSON-RPC response value.
    pub fn handle_line(&mut self, line: &[u8]) -> Option<Value> {
        if line.iter().all(u8::is_ascii_whitespace) {
            return None;
        }
        let Ok(text) = std::str::from_utf8(line) else {
            return Some(error_response(
                Value::Null,
                PARSE_ERROR,
                "Parse error: input is not valid UTF-8.",
            ));
        };
        let Ok(message) = serde_json::from_str::<Value>(text) else {
            return Some(error_response(
                Value::Null,
                PARSE_ERROR,
                "Parse error: input is not valid JSON.",
            ));
        };
        self.handle_value(message)
    }

    fn handle_value(&mut self, message: Value) -> Option<Value> {
        let Value::Object(object) = message else {
            return Some(error_response(
                Value::Null,
                INVALID_REQUEST,
                "Invalid Request: expected one JSON-RPC object.",
            ));
        };

        let id_present = object.contains_key("id");
        let raw_id = object.get("id").cloned().unwrap_or(Value::Null);
        let id_is_valid = matches!(raw_id, Value::Null | Value::String(_) | Value::Number(_));
        let id = if id_is_valid { raw_id } else { Value::Null };

        if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Some(error_response(
                id,
                INVALID_REQUEST,
                "Invalid Request: jsonrpc must be \"2.0\".",
            ));
        }
        if id_present && !id_is_valid {
            return Some(error_response(
                Value::Null,
                INVALID_REQUEST,
                "Invalid Request: id must be a string, number, or null.",
            ));
        }

        let Some(method) = object.get("method").and_then(Value::as_str) else {
            return Some(error_response(
                id,
                INVALID_REQUEST,
                "Invalid Request: method must be a string.",
            ));
        };

        // A valid request envelope without an id is a notification. This
        // includes notifications/initialized, cancelled, and unknown methods:
        // never emit a response (including for notification parameter errors).
        if !id_present {
            return None;
        }

        let params = object.get("params");
        match method {
            "initialize" => Some(self.initialize(id, params)),
            "ping" => Some(ping(id, params)),
            "tools/list" => Some(self.list_tools(id, params)),
            "tools/call" => Some(self.call_tool(id, params)),
            _ => Some(error_response(id, METHOD_NOT_FOUND, "Method not found.")),
        }
    }

    fn initialize(&mut self, id: Value, params: Option<&Value>) -> Value {
        if self.initialized {
            return error_response(
                id,
                INVALID_REQUEST,
                "Invalid Request: server is already initialized.",
            );
        }
        let Some(params) = params.and_then(Value::as_object) else {
            return invalid_params(
                id,
                "Invalid params: initialize requires a params object with a string protocolVersion.",
            );
        };
        let Some(requested) = params.get("protocolVersion").and_then(Value::as_str) else {
            return invalid_params(
                id,
                "Invalid params: params.protocolVersion must be a string.",
            );
        };
        let protocol_version = negotiate_protocol_version(requested);
        let result = json!({
            "protocolVersion": protocol_version,
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": SERVER_INFO_NAME, "version": env!("CARGO_PKG_VERSION")},
            "instructions": SERVER_INSTRUCTIONS
        });
        self.initialized = true;
        success_response(id, result)
    }

    fn list_tools(&self, id: Value, params: Option<&Value>) -> Value {
        if !self.initialized {
            return not_initialized(id);
        }
        if params.is_some_and(|value| !value.is_object()) {
            return invalid_params(
                id,
                "Invalid params: tools/list params must be an object when present.",
            );
        }
        success_response(id, json!({"tools": tools::tool_definitions()}))
    }

    fn call_tool(&self, id: Value, params: Option<&Value>) -> Value {
        if !self.initialized {
            return not_initialized(id);
        }
        let Some(params) = params.and_then(Value::as_object) else {
            return invalid_params(id, "Invalid params: tools/call requires a params object.");
        };
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return invalid_params(id, "Invalid params: params.name must be a string.");
        };
        let empty = Map::new();
        let arguments = match params.get("arguments") {
            None => &empty,
            Some(Value::Object(arguments)) => arguments,
            Some(_) => {
                return invalid_params(
                    id,
                    "Invalid params: params.arguments must be an object when present.",
                );
            }
        };

        match tools::call_tool(&self.service, name, arguments) {
            Ok(outcome) => success_response(id, outcome.into_mcp_result()),
            Err(ToolCallError::InvalidParams(message)) => {
                error_response(id, INVALID_PARAMS, &message)
            }
            Err(ToolCallError::Internal(message)) => error_response(id, INTERNAL_ERROR, &message),
        }
    }
}

fn ping(id: Value, params: Option<&Value>) -> Value {
    if params.is_some_and(|value| !value.is_object()) {
        return invalid_params(
            id,
            "Invalid params: ping params must be an object when present.",
        );
    }
    success_response(id, json!({}))
}

fn not_initialized(id: Value) -> Value {
    error_response(
        id,
        SERVER_NOT_INITIALIZED,
        "Server not initialized: send initialize before using tools.",
    )
}

fn invalid_params(id: Value, message: &str) -> Value {
    error_response(id, INVALID_PARAMS, message)
}

fn success_response(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message}
    })
}

enum InputLine {
    Bytes(Vec<u8>),
    TooLarge,
}

/// Serves one independent MCP stdio connection around the real read-only
/// [`AgentService`], returning `Ok(())` at clean EOF.
pub fn serve<R: BufRead + ?Sized, W: Write + ?Sized>(
    reader: &mut R,
    writer: &mut W,
) -> io::Result<()> {
    serve_with_service(reader, writer, AgentService::new())
}

/// Same as [`serve`] with an injected shared service (used by adapter tests).
///
/// Every response is serialized as one compact line and flushed before the
/// next input line is processed. Normal operation writes nothing else.
pub fn serve_with_service<R: BufRead + ?Sized, W: Write + ?Sized>(
    reader: &mut R,
    writer: &mut W,
    service: AgentService,
) -> io::Result<()> {
    let mut server = McpServer::new(service);
    loop {
        match read_bounded_line(reader, MAX_MESSAGE_BYTES)? {
            None => return Ok(()),
            Some(InputLine::TooLarge) => {
                let response = error_response(
                    Value::Null,
                    PARSE_ERROR,
                    "Parse error: input line exceeds the 4 MiB limit.",
                );
                write_response(writer, &response)?;
            }
            Some(InputLine::Bytes(line)) => {
                if let Some(response) = server.handle_line(&line) {
                    write_response(writer, &response)?;
                }
            }
        }
    }
}

fn write_response<W: Write + ?Sized>(writer: &mut W, response: &Value) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(response).map_err(io::Error::other)?;
    bytes.push(b'\n');
    writer.write_all(&bytes)?;
    writer.flush()
}

/// Reads one LF-terminated line with a hard retention limit. Oversized lines
/// are discarded through their delimiter instead of buffered, and a final
/// unterminated line at EOF is still handled. One optional trailing CR is
/// removed for CRLF compatibility.
fn read_bounded_line<R: BufRead + ?Sized>(
    reader: &mut R,
    max_bytes: usize,
) -> io::Result<Option<InputLine>> {
    let mut collected = Vec::new();
    let mut too_large = false;
    let mut saw_bytes = false;

    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if !saw_bytes {
                return Ok(None);
            }
            return Ok(Some(if too_large {
                InputLine::TooLarge
            } else {
                InputLine::Bytes(collected)
            }));
        }
        saw_bytes = true;

        if let Some(newline) = available.iter().position(|byte| *byte == b'\n') {
            let chunk = &available[..newline];
            if !too_large {
                if chunk.len() > max_bytes.saturating_sub(collected.len()) {
                    too_large = true;
                    collected.clear();
                } else {
                    collected.extend_from_slice(chunk);
                }
            }
            reader.consume(newline + 1);
            if too_large {
                return Ok(Some(InputLine::TooLarge));
            }
            if collected.last() == Some(&b'\r') {
                collected.pop();
            }
            return Ok(Some(InputLine::Bytes(collected)));
        }

        let length = available.len();
        if !too_large {
            if length > max_bytes.saturating_sub(collected.len()) {
                too_large = true;
                collected.clear();
            } else {
                collected.extend_from_slice(available);
            }
        }
        reader.consume(length);
    }
}
