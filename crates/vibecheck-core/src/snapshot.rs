//! Transactional snapshot, progress, and orchestration error contracts.
//!
//! A snapshot is only meaningful once it contains the complete result set for
//! its scope. The orchestrator publishes one atomically; callers never observe
//! a partially filled snapshot.

use std::fmt;

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::mcp::McpDiagnosticReport;
use crate::model::DiagnosticResult;

/// Scope identifier for a full diagnostic run.
pub const SCOPE_FULL: &str = "full";

/// Returns the scope identifier used when one checker is rerun.
pub fn single_scope(checker_id: &str) -> String {
    format!("single:{checker_id}")
}

/// Complete, immutable-by-convention result set published by a diagnostic run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DiagnosticSnapshot {
    /// Fresh identifier assigned when this snapshot is committed.
    pub id: String,
    /// RFC 3339 UTC timestamp assigned when the run completed.
    pub completed_at: String,
    /// `full` or `single:<checker id>`.
    pub scope: String,
    /// Complete results in the order they were produced/preserved.
    pub results: Vec<DiagnosticResult>,
    /// Privacy-safe MCP detail report, omitted when no MCP checker contributed one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_report: Option<McpDiagnosticReport>,
}

impl DiagnosticSnapshot {
    /// Creates a snapshot with a fresh UUID and a UTC RFC 3339 completion time.
    pub fn new(scope: impl Into<String>, results: Vec<DiagnosticResult>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            completed_at: Utc::now().to_rfc3339_opts(SecondsFormat::AutoSi, true),
            scope: scope.into(),
            results,
            mcp_report: None,
        }
    }

    /// Attaches privacy-safe MCP details to this snapshot.
    pub fn with_mcp_report(mut self, mcp_report: Option<McpDiagnosticReport>) -> Self {
        self.mcp_report = mcp_report;
        self
    }

    /// Finds one result by its checker identifier.
    pub fn find(&self, checker_id: &str) -> Option<&DiagnosticResult> {
        self.results.iter().find(|result| result.id == checker_id)
    }
}

/// Lightweight progress notification emitted before a checker starts.
///
/// `completed` is the number of checkers that have already finished in this
/// run; `checker_id` and `name` identify the checker about to run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticProgress {
    pub completed: usize,
    pub total: usize,
    pub checker_id: String,
    pub name: String,
}

/// Recognizable failure modes of an orchestrated diagnostic run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrchestratorError {
    /// The caller or one of the checkers cancelled the run.
    Cancelled,
    /// No registered checker has the requested identifier.
    UnknownChecker(String),
    /// A non-cancellation backend failure that is safe to show to the user.
    Internal(String),
}

impl fmt::Display for OrchestratorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str("检查已取消"),
            Self::UnknownChecker(checker_id) => {
                write!(formatter, "未找到检查项：{checker_id}")
            }
            Self::Internal(message) => write!(formatter, "检查执行失败：{message}"),
        }
    }
}

impl std::error::Error for OrchestratorError {}
