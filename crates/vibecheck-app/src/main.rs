#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && (args[0] == "--version" || args[0] == "-V") {
        let mut output = io::stdout().lock();
        let written = writeln!(
            output,
            "{} {}",
            vibecheck_app::PRODUCT_NAME,
            vibecheck_app::PRODUCT_VERSION
        )
        .and_then(|()| output.flush());
        return if written.is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        };
    }
    vibecheck_app::run();
    ExitCode::SUCCESS
}
