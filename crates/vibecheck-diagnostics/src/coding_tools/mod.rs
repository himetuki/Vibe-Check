//! Built-in AI coding tool checkers: four required CLIs plus two optional GUIs.
//!
//! This module implements detection only. Task-08 owns registration in the app
//! bootstrap and the final Coding Tools page. The public [`coding_tool_checkers`]
//! factory returns all six checkers in stable display order as
//! `Vec<Arc<dyn DiagnosticChecker>>`.
//!
//! CLI and GUI results are deliberately independent. CLI checks only resolve a
//! bare command and run the fixed `--version` argument through the safe process
//! runner. GUI checks only inspect finite read-only file/registry locations and
//! never start the GUI executable or claim that any CLI works.

mod catalog;
mod cli;
mod extended;
mod gui;
mod parser;

use std::sync::Arc;

use vibecheck_core::DiagnosticChecker;

use crate::environment::{HostEnvironment, SystemHostEnvironment};
use crate::process::{
    ExecutableResolver, ProcessRunner, SafeProcessRunner, SystemExecutableResolver,
};

pub use catalog::{CodingCliTool, CodingGuiTool};
pub use cli::CodingCliChecker;
pub use extended::{
    EcosystemAgentChecker, ExtendedCodingAgent, ecosystem_agent_checkers,
    ecosystem_agent_checkers_with,
};
pub use gui::{
    GuiLocationProbe, GuiPathState, GuiProbeError, GuiToolChecker, SystemGuiLocationProbe,
};

/// The only version argument ever passed to a built-in CLI checker.
pub const CODING_TOOL_VERSION_ARGS: &[&str] = &["--version"];
/// Timeout passed explicitly to the runner for each CLI version probe.
pub const CODING_TOOL_TIMEOUT_MS: u64 = 8_000;
/// Per-stream output limit passed explicitly to the runner for each CLI probe.
pub const CODING_TOOL_MAX_OUTPUT_CHARS: usize = 4_096;

fn system_cli_dependencies() -> (Arc<dyn ExecutableResolver>, Arc<dyn ProcessRunner>) {
    let resolver: Arc<dyn ExecutableResolver> = Arc::new(SystemExecutableResolver::new());
    let runner: Arc<dyn ProcessRunner> = Arc::new(SafeProcessRunner::with_shared_resolver(
        Arc::clone(&resolver),
    ));
    (resolver, runner)
}

/// All six built-in coding tool checkers with real host dependencies.
///
/// Registration order: Codex CLI, Claude Code, Gemini CLI, OpenCode, Trae,
/// ZCode. Each entry implements [`DiagnosticChecker`] and is `Send + Sync`.
/// This is the factory Task-08 should append to the orchestrator registration.
pub fn coding_tool_checkers() -> Vec<Arc<dyn DiagnosticChecker>> {
    let (resolver, runner) = system_cli_dependencies();
    coding_tool_checkers_with_gui_probe(
        resolver,
        runner,
        Arc::new(SystemHostEnvironment),
        Arc::new(SystemGuiLocationProbe),
    )
}

/// All six checkers with injected CLI dependencies and real host GUI probe.
pub fn coding_tool_checkers_with(
    resolver: Arc<dyn ExecutableResolver>,
    runner: Arc<dyn ProcessRunner>,
) -> Vec<Arc<dyn DiagnosticChecker>> {
    coding_tool_checkers_with_gui_probe(
        resolver,
        runner,
        Arc::new(SystemHostEnvironment),
        Arc::new(SystemGuiLocationProbe),
    )
}

/// All six checkers with every host dependency injectable for deterministic
/// tests. Production code normally uses [`coding_tool_checkers`].
pub fn coding_tool_checkers_with_gui_probe(
    resolver: Arc<dyn ExecutableResolver>,
    runner: Arc<dyn ProcessRunner>,
    host: Arc<dyn HostEnvironment>,
    gui_probe: Arc<dyn GuiLocationProbe>,
) -> Vec<Arc<dyn DiagnosticChecker>> {
    let mut checkers = coding_cli_checkers_with(resolver, runner);
    checkers.extend(coding_gui_checkers_with(host, gui_probe));
    checkers
}

/// Four required CLI checkers backed by the real host PATH resolver and runner.
pub fn coding_cli_checkers() -> Vec<Arc<dyn DiagnosticChecker>> {
    let (resolver, runner) = system_cli_dependencies();
    coding_cli_checkers_with(resolver, runner)
}

/// Four required CLI checkers sharing the supplied resolver and runner.
pub fn coding_cli_checkers_with(
    resolver: Arc<dyn ExecutableResolver>,
    runner: Arc<dyn ProcessRunner>,
) -> Vec<Arc<dyn DiagnosticChecker>> {
    CodingCliTool::ALL
        .iter()
        .map(|&tool| {
            Arc::new(CodingCliChecker::with_dependencies(
                tool,
                Arc::clone(&resolver),
                Arc::clone(&runner),
            )) as Arc<dyn DiagnosticChecker>
        })
        .collect()
}

/// Two optional GUI checkers backed by the real read-only host probe.
pub fn coding_gui_checkers() -> Vec<Arc<dyn DiagnosticChecker>> {
    coding_gui_checkers_with(
        Arc::new(SystemHostEnvironment),
        Arc::new(SystemGuiLocationProbe),
    )
}

/// Two optional GUI checkers sharing the supplied environment and location
/// probe. No resolver or process runner is involved.
pub fn coding_gui_checkers_with(
    host: Arc<dyn HostEnvironment>,
    gui_probe: Arc<dyn GuiLocationProbe>,
) -> Vec<Arc<dyn DiagnosticChecker>> {
    CodingGuiTool::ALL
        .iter()
        .map(|&tool| {
            Arc::new(GuiToolChecker::with_dependencies(
                tool,
                Arc::clone(&host),
                Arc::clone(&gui_probe),
            )) as Arc<dyn DiagnosticChecker>
        })
        .collect()
}
