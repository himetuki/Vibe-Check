//! `vibecheck-mcp`: thin binary adapter around `vibecheck_agent::mcp`.
//! It supplies real argv/stdio and the process exit code only.

use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let stdin = io::stdin();
    let stdout = io::stdout();
    let stderr = io::stderr();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    let mut error = stderr.lock();
    let code = vibecheck_agent::mcp::run_mcp_cli(&args, &mut input, &mut output, &mut error);
    let _ = output.flush();
    let _ = error.flush();
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
