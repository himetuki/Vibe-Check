//! Public summaries returned by the local diagnostic history store.

use serde::{Deserialize, Serialize};

/// Lightweight metadata for one persisted diagnostic snapshot.
///
/// The full snapshot is loaded separately by its `id`. `issue_count` is the
/// sum of `issues.len()` over all diagnostic results in that snapshot; it is
/// not the number of results and does not include MCP report checks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Auto-incrementing SQLite history row identifier.
    pub id: i64,
    /// UTC RFC 3339 timestamp assigned when the row was saved.
    pub saved_at: String,
    /// Diagnostic scope of the stored snapshot (`full` or `single:<id>`).
    pub scope: String,
    /// Total number of issues across all results in the stored snapshot.
    pub issue_count: usize,
}
