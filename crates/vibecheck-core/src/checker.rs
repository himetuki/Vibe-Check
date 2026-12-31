//! Synchronous diagnostic checker contract.

use crate::cancel::CancellationToken;
use crate::mcp::McpDiagnosticReport;
use crate::model::{DiagnosticCategory, DiagnosticResult};

/// Result of one checker invocation, including an optional privacy-safe MCP
/// report captured from the same service state as the aggregate result.
#[derive(Clone, Debug, PartialEq)]
pub struct DiagnosticCheckOutput {
    pub result: DiagnosticResult,
    pub mcp_report: Option<McpDiagnosticReport>,
}

impl DiagnosticCheckOutput {
    /// Wraps a result from a checker that does not contribute an MCP report.
    pub fn result_only(result: DiagnosticResult) -> Self {
        Self {
            result,
            mcp_report: None,
        }
    }
}

/// A diagnostic unit executed on a background worker.
///
/// Implementations must be safe to share across threads. They receive a
/// cooperative cancellation token and must propagate cancellation through
/// process-backed checks rather than reporting an uncancelled normal result.
pub trait DiagnosticChecker: Send + Sync {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    fn category(&self) -> DiagnosticCategory;
    fn check(&self, cancel: &CancellationToken) -> DiagnosticResult;

    /// Returns the result together with any snapshot-contributing report.
    ///
    /// Existing checkers only implement [`Self::check`] and automatically use
    /// this default (no report). A stateful checker can override this method
    /// once so the result and the attached report come from the same snapshot.
    fn check_with_report(&self, cancel: &CancellationToken) -> DiagnosticCheckOutput {
        DiagnosticCheckOutput::result_only(self.check(cancel))
    }

    /// Whether this checker owns the snapshot's `mcp_report` slot.
    fn provides_mcp_report(&self) -> bool {
        false
    }
}
