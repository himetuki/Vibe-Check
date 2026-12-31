//! Shared, read-only VibeCheck services and the machine-readable CLI adapter.
//!
//! - [`AgentService`] is the reusable service layer for adapters. It composes
//!   the same real diagnostic checker factories as the desktop app plus the
//!   five optional Task-18 extended Agent checkers, and returns redacted typed
//!   results or typed safe errors. It never prints to stdout/stderr, never
//!   writes history/settings/config, and never executes commands found in an
//!   MCP configuration.
//! - [`cli`] is the dependency-free argument parser and renderer used by the
//!   `vibecheck-cli` binary. All output is written through explicit writers.
//! - [`mcp`] is the standard MCP stdio JSON-RPC 2.0 adapter used by the
//!   independent `vibecheck-mcp` binary. Its four read-only tools call
//!   [`AgentService`] directly rather than parsing CLI text; stdout carries
//!   only single-line protocol messages.
//!
//! JSON CLI outputs use the versioned [`Envelope`] (`schema_version`, `tool`,
//! `version`, `command`, `data`). `scan --format markdown` intentionally emits
//! the raw shared `ReportGenerator` Markdown document instead of an envelope.

pub mod cli;
pub mod mcp;
pub mod service;

pub use cli::{
    CliParseError, Command, HelpTopic, ParseOutcome, help_text, parse_args, render_command, run_cli,
};
pub use service::{
    AgentError, AgentService, AgentsResult, ENVELOPE_SCHEMA_VERSION, Envelope, McpLocationsResult,
    ScanFormat, ScanOptions, ScanResult, SkillsOptions, SkillsResult, TOOL_NAME, VERSION,
    context_for_home,
};
