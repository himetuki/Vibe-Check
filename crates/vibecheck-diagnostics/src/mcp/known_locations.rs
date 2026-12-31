//! Known user-level MCP configuration locations derived from the Task-17
//! ecosystem registry. Existence is metadata-only; no file content is read.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::ecosystem::{EcosystemContext, McpConfigFormat, path_key, resolve_agent_locations};

/// One Agent/client source that resolves to a known MCP config path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpLocationSource {
    /// Registered Agent/client id, e.g. `kimi` or `vscode`.
    pub agent_id: String,
    /// Human-readable source label from the registry entry.
    pub label: String,
}

/// One deduplicated known MCP location with all contributing sources.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredMcpLocation {
    /// Path to the user-level MCP configuration candidate.
    pub path: String,
    /// Configuration family recorded by the registry for this path.
    pub format: McpConfigFormat,
    /// Whether the path currently exists as a regular file. Metadata only.
    pub exists: bool,
    /// First source in registry order, kept as a convenience primary view.
    pub agent_id: String,
    /// First source label in registry order.
    pub label: String,
    /// Every source that resolves to this path, deduplicated in registry order.
    pub sources: Vec<McpLocationSource>,
}

impl DiscoveredMcpLocation {
    /// All contributing Agent/client ids in registry order.
    pub fn agent_ids(&self) -> Vec<&str> {
        self.sources
            .iter()
            .map(|source| source.agent_id.as_str())
            .collect()
    }

    /// All contributing source labels in registry order.
    pub fn labels(&self) -> Vec<&str> {
        self.sources
            .iter()
            .map(|source| source.label.as_str())
            .collect()
    }
}

/// Flattens the Task-17 Agent registry into known MCP locations.
///
/// Paths are deduplicated with the same lexical/case normalization used by the
/// registry. When multiple sources resolve to one path (for example a Kimi
/// override sharing VS Code's `mcp.json`), `sources` keeps every distinct
/// `(agent_id, label)` in registry order; the first source is also exposed as
/// `agent_id`/`label` and its `format` is used. Missing candidates are retained
/// with `exists = false`. Only file metadata is checked; contents are never
/// opened.
pub fn discover_known_mcp_locations(ctx: &EcosystemContext) -> Vec<DiscoveredMcpLocation> {
    let mut locations: Vec<DiscoveredMcpLocation> = Vec::new();
    let mut by_path: BTreeMap<String, usize> = BTreeMap::new();
    for agent in resolve_agent_locations(ctx) {
        for location in agent.mcp_locations {
            let key = path_key(Path::new(&location.path));
            let source = McpLocationSource {
                agent_id: location.agent_id.clone(),
                label: location.label.clone(),
            };
            if let Some(&index) = by_path.get(&key) {
                let existing = &mut locations[index];
                if !existing
                    .sources
                    .iter()
                    .any(|known| known.agent_id == source.agent_id && known.label == source.label)
                {
                    existing.sources.push(source);
                }
                existing.exists |= location.exists;
            } else {
                by_path.insert(key, locations.len());
                locations.push(DiscoveredMcpLocation {
                    path: location.path,
                    format: location.format,
                    exists: location.exists,
                    agent_id: location.agent_id,
                    label: location.label,
                    sources: vec![source],
                });
            }
        }
    }
    locations
}

/// Convenience wrapper reading only allow-listed path variables from the
/// current process. Still metadata-only; no config content is opened.
pub fn discover_known_mcp_locations_from_process() -> Vec<DiscoveredMcpLocation> {
    discover_known_mcp_locations(&EcosystemContext::from_process())
}
