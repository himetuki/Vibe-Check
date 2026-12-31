//! Dependency-free MCP stdio server for VibeCheck's read-only Agent tools.
//!
//! `vibecheck-mcp` speaks newline-delimited JSON-RPC 2.0 over stdin/stdout.
//! Every non-blank input line is one UTF-8 message (at most 4 MiB); blank
//! lines are ignored, and every response is one compact JSON line flushed
//! immediately. The server is single-threaded and sequential, writes no log
//! output in normal operation, exits 0 at EOF, and never formats raw input
//! into errors.
//!
//! The non-server CLI surface is intentionally tiny: `-h/--help`, `-V/--version`
//! (both exit 0), no arguments for stdio serving, and exit 2 for any other
//! invocation. The server exposes only read-only VibeCheck diagnostics; it
//! never accepts commands, writes configuration, opens windows, or connects
//! to the MCP servers described by an inspected configuration.

pub mod protocol;
pub mod tools;

use std::ffi::OsString;
use std::io::{BufRead, Write};

pub use protocol::{
    BINARY_NAME, INTERNAL_ERROR, INVALID_PARAMS, INVALID_REQUEST, LATEST_PROTOCOL_VERSION,
    MAX_MESSAGE_BYTES, METHOD_NOT_FOUND, McpServer, PARSE_ERROR, SERVER_INFO_NAME,
    SERVER_INSTRUCTIONS, SERVER_NOT_INITIALIZED, SUPPORTED_PROTOCOL_VERSIONS,
    negotiate_protocol_version, serve, serve_with_service,
};
pub use tools::{TOOL_NAMES, ToolCallError, ToolOutcome, call_tool, tool_definitions};

use crate::service::VERSION;

/// Runs the `vibecheck-mcp` CLI with explicit stdio writers and returns its
/// process exit code.
///
/// No arguments enters the stdio server. A single `-h/--help` or `-V/--version`
/// prints human-readable text and exits 0. Every other argument list is a safe
/// usage error (exit 2, empty stdout, no argument echoed). Transport failures
/// return 1 with a fixed one-line stderr message; normal EOF returns 0.
pub fn run_mcp_cli(
    args: &[OsString],
    input: &mut dyn BufRead,
    output: &mut dyn Write,
    error: &mut dyn Write,
) -> i32 {
    if args.is_empty() {
        return match serve(input, output) {
            Ok(()) => 0,
            Err(_) => {
                let _ = write_and_flush(error, b"vibecheck-mcp: stdio transport failed.\n");
                1
            }
        };
    }

    if let [only] = args {
        match only.to_str() {
            Some("-h" | "--help") => {
                return if write_and_flush(output, HELP.as_bytes()).is_ok() {
                    0
                } else {
                    let _ = write_and_flush(error, b"vibecheck-mcp: failed to write help.\n");
                    1
                };
            }
            Some("-V" | "--version") => {
                let text = format!("{BINARY_NAME} {VERSION}\n");
                return if write_and_flush(output, text.as_bytes()).is_ok() {
                    0
                } else {
                    let _ = write_and_flush(error, b"vibecheck-mcp: failed to write version.\n");
                    1
                };
            }
            _ => {}
        }
    }

    let _ = write_and_flush(
        error,
        b"vibecheck-mcp: invalid arguments. Use --help for usage.\n",
    );
    2
}

fn write_and_flush(writer: &mut dyn Write, bytes: &[u8]) -> std::io::Result<()> {
    writer.write_all(bytes)?;
    writer.flush()
}

const HELP: &str = concat!(
    "vibecheck-mcp ",
    env!("CARGO_PKG_VERSION"),
    r#" — VibeCheck 只读 MCP stdio 服务器

用法:
  vibecheck-mcp                  从 stdin 读取 MCP JSON-RPC，stdout 输出响应
  vibecheck-mcp --help | -h      显示本帮助并退出 0
  vibecheck-mcp --version | -V   显示版本并退出 0

传输约定:
  - 每行一条 UTF-8 JSON-RPC 2.0 消息；单行最多 4 MiB；仅含空白的行被忽略。
  - stdout 每条响应为一行紧凑 JSON 并立即 flush；正常服务模式不写 stderr。
  - 不支持批量数组、HTTP、OAuth、resources/prompts/sampling；不发起网络请求。
  - stdin EOF 正常退出 0；无后台线程或残留子进程；诊断工具可能耗时数秒。

会话与协议:
  - 支持的协议版本: 2024-11-05、2025-03-26、2025-06-18（最新）。
  - initialize 收到支持的版本时原样协商；其他值返回最新支持版本 2025-06-18。
  - serverInfo.name 为 "vibecheck"；version 来自编译时包版本。
  - initialized 客户端通知和任何其他无 id 通知都不产生响应。
  - ping 在 initialize 前后都可调用；initialize 前调用 tools/* 返回 -32002。
  - 初始化后重复 initialize 返回 -32600；未知方法 -32601，参数错误 -32602。
  - 畸形 JSON/非法 UTF-8/超长行返回 -32700，id 为 null；处理后可继续会话。

只读工具:
  vibecheck_scan          可选 mcp_config；运行完整只读诊断（29 项，返回脱敏报告）
  vibecheck_agents        无参数；列出当前用户环境中的 Agent 位置元数据
  vibecheck_skills        可选 include_invalid；清点用户级 Skills（脱敏）
  vibecheck_inspect_mcp   必填 path；静态分析本地 MCP 配置（不执行、不握手）

隐私边界:
  所有输出经 VibeCheck 统一脱敏；不接受任意命令或配置写入。不会执行 MCP
  配置中的命令，不启动或连接其中的服务器，不修改历史、设置或用户配置。

退出码:
  0  正常 EOF，或 --help/--version
  1  stdio 传输/输出失败
  2  无效命令行参数（未知参数不会回显到 stderr）
"#
);
