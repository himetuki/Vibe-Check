//! Shared result construction and safe error metadata for system checkers.

use vibecheck_core::{
    DiagnosticCategory, DiagnosticGroup, DiagnosticIssue, DiagnosticResult, DiagnosticStatus,
    FaqEntry, IssueSeverity,
};

pub(crate) const WARNING_CREDIT: f64 = 0.5;
pub(crate) const CANCELLED: &str = "cancelled";

/// Fixed, privacy-safe failure categories returned by read-only probes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SystemProbeError {
    /// A Windows API or registry call failed with this numeric error code.
    Windows(u32),
    /// The read succeeded but did not produce usable, well-formed data.
    InvalidData(&'static str),
}

impl SystemProbeError {
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Windows(_) => "windows_api",
            Self::InvalidData(_) => "invalid_data",
        }
    }

    pub(crate) fn windows_code(&self) -> Option<u32> {
        match self {
            Self::Windows(code) => Some(*code),
            Self::InvalidData(_) => None,
        }
    }
}

pub(crate) fn new_result(id: &str, name: &str, weight: f64) -> DiagnosticResult {
    let mut result = DiagnosticResult::new(
        id,
        name,
        DiagnosticCategory::System,
        DiagnosticGroup::SystemBasics,
    );
    result.weight = weight;
    result.warning_credit = WARNING_CREDIT;
    result.is_optional = false;
    result
}

pub(crate) fn faq(question: &str, answer: &str) -> FaqEntry {
    FaqEntry {
        question: question.to_owned(),
        answer: answer.to_owned(),
    }
}

pub(crate) fn issue(
    code: &str,
    title: &str,
    message: impl Into<String>,
    severity: IssueSeverity,
    recommendation: Option<&str>,
) -> DiagnosticIssue {
    DiagnosticIssue {
        code: code.to_owned(),
        title: title.to_owned(),
        message: message.into(),
        severity,
        recommendation: recommendation.map(str::to_owned),
    }
}

pub(crate) fn insert_probe_error_metadata(result: &mut DiagnosticResult, error: &SystemProbeError) {
    result
        .metadata
        .insert("error_type".to_owned(), error.kind().to_owned());
    if let Some(code) = error.windows_code() {
        result
            .metadata
            .insert("windows_error_code".to_owned(), code.to_string());
    }
}

/// Marks a cancelled check explicitly instead of inventing a normal finding.
///
/// Core has no separate cancelled status. The orchestrator observes the
/// cancellation token itself; this result keeps the distinction visible for
/// direct callers as well.
pub(crate) fn cancelled_result(mut result: DiagnosticResult) -> DiagnosticResult {
    result.status = DiagnosticStatus::Skipped;
    result.summary = "检查已取消，未生成结论。".to_owned();
    result.details = Some("检查在完成前被取消，本次结果不包含可用结论。".to_owned());
    result.detected_version = None;
    result.issues = vec![issue(
        "cancelled",
        "检查已取消",
        "检查在完成前被取消，未得出完整结论。",
        IssueSeverity::Info,
        None,
    )];
    result.metadata.clear();
    result
        .metadata
        .insert(CANCELLED.to_owned(), "true".to_owned());
    result
}
