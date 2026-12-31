//! Finite, user-level MCP configuration discovery.
//!
//! Discovery checks only the three documented relative locations below. It
//! never walks project directories or drives and never opens a candidate
//! file; content is read only after the user explicitly selects or imports it.

use std::fs;
use std::path::PathBuf;

/// Environment roots used for fixed candidate discovery.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct McpDiscoveryRoots {
    pub app_data: Option<PathBuf>,
    pub user_profile: Option<PathBuf>,
}

impl McpDiscoveryRoots {
    /// Reads only `%APPDATA%` and `%USERPROFILE%` as directory roots. No
    /// candidate file is read and no environment value is returned or logged.
    pub fn system() -> Self {
        Self {
            app_data: std::env::var_os("APPDATA").map(PathBuf::from),
            user_profile: std::env::var_os("USERPROFILE").map(PathBuf::from),
        }
    }

    /// Builds injectable roots for deterministic tests or host adapters.
    pub fn from_roots(app_data: impl Into<PathBuf>, user_profile: impl Into<PathBuf>) -> Self {
        Self {
            app_data: Some(app_data.into()),
            user_profile: Some(user_profile.into()),
        }
    }
}

#[derive(Clone, Copy)]
enum RootKind {
    AppData,
    UserProfile,
}

struct CandidateSpec {
    root: RootKind,
    parts: &'static [&'static str],
}

const CANDIDATES: &[CandidateSpec] = &[
    CandidateSpec {
        root: RootKind::AppData,
        parts: &["Claude", "claude_desktop_config.json"],
    },
    CandidateSpec {
        root: RootKind::UserProfile,
        parts: &[".cursor", "mcp.json"],
    },
    CandidateSpec {
        root: RootKind::AppData,
        parts: &["Code", "User", "mcp.json"],
    },
];

/// Returns existing regular files among the fixed user-level candidates.
///
/// The only checked paths are:
/// - `%APPDATA%\\Claude\\claude_desktop_config.json`
/// - `%USERPROFILE%\\.cursor\\mcp.json`
/// - `%APPDATA%\\Code\\User\\mcp.json`
///
/// Results follow that deterministic order. Missing roots or files are normal.
pub fn discover_candidates() -> Vec<PathBuf> {
    discover_candidates_with_roots(&McpDiscoveryRoots::system())
}

/// Same finite discovery against injected roots; never touches real user
/// directories when injected roots are supplied.
pub fn discover_candidates_with_roots(roots: &McpDiscoveryRoots) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for candidate in CANDIDATES {
        let root = match candidate.root {
            RootKind::AppData => roots.app_data.as_deref(),
            RootKind::UserProfile => roots.user_profile.as_deref(),
        };
        let Some(root) = root else {
            continue;
        };
        let mut path = root.to_path_buf();
        for part in candidate.parts {
            path.push(part);
        }
        if fs::metadata(&path)
            .map(|metadata| metadata.is_file())
            .unwrap_or(false)
        {
            found.push(path);
        }
    }
    found
}
