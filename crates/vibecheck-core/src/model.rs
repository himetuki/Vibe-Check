//! Serializable diagnostic result contracts.

use std::collections::BTreeMap;

use chrono::Utc;
use serde::{Deserialize, Serialize};

/// Overall outcome of one diagnostic check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticStatus {
    Passed,
    Warning,
    Failed,
    NotFound,
    Skipped,
    Unknown,
}

/// Severity of an actionable issue attached to a diagnostic result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueSeverity {
    Info,
    Low,
    Medium,
    High,
    Critical,
}

/// Top-level scoring category.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticCategory {
    System,
    Environment,
    CodingTools,
    Mcp,
}

/// User-facing grouping of diagnostic checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticGroup {
    SystemBasics,
    DevelopmentEnvironment,
    AiCodingEnvironment,
    DevelopmentAuxiliary,
    CodingTools,
    Mcp,
}

/// One concrete recommendation produced by a check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct DiagnosticIssue {
    pub code: String,
    pub title: String,
    pub message: String,
    pub severity: IssueSeverity,
    #[serde(default)]
    pub recommendation: Option<String>,
}

/// A question and answer shown with a diagnostic result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct FaqEntry {
    pub question: String,
    pub answer: String,
}

/// Complete, report-ready result of a single diagnostic checker.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct DiagnosticResult {
    pub id: String,
    pub name: String,
    pub category: DiagnosticCategory,
    pub group: DiagnosticGroup,
    pub status: DiagnosticStatus,
    pub summary: String,
    #[serde(default)]
    pub details: Option<String>,
    #[serde(default)]
    pub detected_version: Option<String>,
    #[serde(default)]
    pub executable_path: Option<String>,
    #[serde(default)]
    pub issues: Vec<DiagnosticIssue>,
    pub weight: f64,
    pub warning_credit: f64,
    pub is_optional: bool,
    pub check_method: String,
    pub explanation: String,
    #[serde(default)]
    pub official_url: Option<String>,
    #[serde(default)]
    pub faq: Vec<FaqEntry>,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
    /// RFC 3339 timestamp in UTC, assigned when the result is created.
    pub checked_at: String,
}

impl DiagnosticResult {
    /// Creates an unassessed result with the contractual default credit.
    ///
    /// The status starts as [`DiagnosticStatus::Unknown`], weight as `0.0`,
    /// and `warning_credit` as `0.5`. Checkers populate the actual findings.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        category: DiagnosticCategory,
        group: DiagnosticGroup,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            category,
            group,
            status: DiagnosticStatus::Unknown,
            summary: String::new(),
            details: None,
            detected_version: None,
            executable_path: None,
            issues: Vec::new(),
            weight: 0.0,
            warning_credit: 0.5,
            is_optional: false,
            check_method: String::new(),
            explanation: String::new(),
            official_url: None,
            faq: Vec::new(),
            metadata: BTreeMap::new(),
            checked_at: Utc::now().to_rfc3339(),
        }
    }
}
