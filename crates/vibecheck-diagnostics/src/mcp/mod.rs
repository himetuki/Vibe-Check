//! Static-only MCP configuration import, finite discovery, and diagnosis.
//!
//! 1.0 never starts configured MCP servers or negotiates a protocol session.
//! This module has no process-runner dependency; it only parses a bounded JSON
//! file, resolves command existence, checks directory accessibility, and tests
//! whether referenced environment-variable names are defined.

mod analyzer;
mod codex_toml;
mod discovery;
mod formats;
mod known_locations;
mod service;

/// Maximum accepted MCP configuration size: 2 MiB.
pub const DEFAULT_MCP_CONFIG_MAX_BYTES: usize = 2 * 1024 * 1024;

pub use analyzer::{
    McpAnalysisError, analyze_known_file, analyze_known_file_with_dependencies, analyze_path,
};
pub use discovery::{McpDiscoveryRoots, discover_candidates, discover_candidates_with_roots};
pub use known_locations::{
    DiscoveredMcpLocation, McpLocationSource, discover_known_mcp_locations,
    discover_known_mcp_locations_from_process,
};
pub use service::{McpDiagnosticChecker, McpDiagnosticsService, McpDiagnosticsState};

/// Existence-only environment probe. Implementations must never return or log
/// the referenced value; tests inject a deterministic implementation.
pub trait McpEnvironmentProbe: Send + Sync {
    fn is_defined(&self, name: &str) -> bool;
}

/// Production probe using only presence (`var_os(...).is_some()`).
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemEnvironmentProbe;

impl McpEnvironmentProbe for SystemEnvironmentProbe {
    fn is_defined(&self, name: &str) -> bool {
        std::env::var_os(name).is_some()
    }
}
