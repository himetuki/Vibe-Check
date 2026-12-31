//! GPU-independent diagnostic run state, event projection, grouping, and copy
//! formatting. The UI only renders this state and never runs a checker itself.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use chrono::{DateTime, FixedOffset};
use vibecheck_core::{
    DiagnosticCategory, DiagnosticGroup, DiagnosticProgress, DiagnosticResult, DiagnosticSnapshot,
    DiagnosticStatus, IssueSeverity,
};

/// Scope selected for one background run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiagnosticRunKind {
    Full,
    Single {
        id: String,
        name: String,
    },
    /// All built-in Coding tool checkers (`tool.*`), run as one transactional
    /// selection through the shared orchestrator.
    Tools,
}

impl DiagnosticRunKind {
    pub fn is_single(&self) -> bool {
        matches!(self, Self::Single { .. })
    }

    pub fn is_tools(&self) -> bool {
        matches!(self, Self::Tools)
    }
}

/// Display/controller phase of the latest run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiagnosticPhase {
    Idle,
    Running {
        run_id: u64,
        kind: DiagnosticRunKind,
        total: usize,
    },
    Cancelling {
        run_id: u64,
        kind: DiagnosticRunKind,
        total: usize,
    },
    Completed,
    Cancelled,
    Failed {
        message: String,
    },
}

impl Default for DiagnosticPhase {
    fn default() -> Self {
        Self::Idle
    }
}

impl DiagnosticPhase {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Idle => "等待检查",
            Self::Running { .. } => "检查中",
            Self::Cancelling { .. } => "正在取消",
            Self::Completed => "检查完成",
            Self::Cancelled => "已取消",
            Self::Failed { .. } => "检查失败",
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Running { .. } | Self::Cancelling { .. })
    }
}

/// Information returned synchronously when a controller accepts a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticRunStart {
    pub run_id: u64,
    pub kind: DiagnosticRunKind,
    pub total: usize,
}

/// Events sent from a background diagnostic worker to the UI thread.
#[derive(Clone, Debug, PartialEq)]
pub enum DiagnosticEvent {
    Progress {
        run_id: u64,
        progress: DiagnosticProgress,
    },
    Completed {
        run_id: u64,
        snapshot: DiagnosticSnapshot,
    },
    Cancelled {
        run_id: u64,
    },
    Failed {
        run_id: u64,
        message: String,
    },
}

/// Pure UI-facing state. Only the UI thread mutates this value.
#[derive(Clone, Debug, Default)]
pub struct DiagnosticsState {
    snapshot: Option<DiagnosticSnapshot>,
    phase: DiagnosticPhase,
    progress: Option<DiagnosticProgress>,
    copied_id: Option<String>,
    expanded_details: BTreeSet<String>,
    expanded_faq: BTreeSet<String>,
}

impl DiagnosticsState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> Option<&DiagnosticSnapshot> {
        self.snapshot.as_ref()
    }

    pub fn phase(&self) -> &DiagnosticPhase {
        &self.phase
    }

    pub fn status_label(&self) -> &'static str {
        self.phase.label()
    }

    pub fn progress(&self) -> Option<&DiagnosticProgress> {
        self.progress.as_ref()
    }

    pub fn copied_id(&self) -> Option<&str> {
        self.copied_id.as_deref()
    }

    pub fn is_busy(&self) -> bool {
        self.phase.is_busy()
    }

    pub fn is_running(&self) -> bool {
        matches!(self.phase, DiagnosticPhase::Running { .. })
    }

    pub fn active_run_id(&self) -> Option<u64> {
        match &self.phase {
            DiagnosticPhase::Running { run_id, .. }
            | DiagnosticPhase::Cancelling { run_id, .. } => Some(*run_id),
            _ => None,
        }
    }

    pub fn active_kind(&self) -> Option<&DiagnosticRunKind> {
        match &self.phase {
            DiagnosticPhase::Running { kind, .. } | DiagnosticPhase::Cancelling { kind, .. } => {
                Some(kind)
            }
            _ => None,
        }
    }

    pub fn active_total(&self) -> Option<usize> {
        match &self.phase {
            DiagnosticPhase::Running { total, .. } | DiagnosticPhase::Cancelling { total, .. } => {
                Some(*total)
            }
            _ => None,
        }
    }

    pub fn is_details_open(&self, id: &str) -> bool {
        self.expanded_details.contains(id)
    }

    pub fn is_faq_open(&self, id: &str) -> bool {
        self.expanded_faq.contains(id)
    }

    /// Accepts a new run only when no other run is active. Returns whether state
    /// changed. The controller performs the same guard independently.
    pub fn begin_run(&mut self, start: DiagnosticRunStart) -> bool {
        if self.is_busy() {
            return false;
        }
        self.phase = DiagnosticPhase::Running {
            run_id: start.run_id,
            kind: start.kind,
            total: start.total,
        };
        self.progress = None;
        self.copied_id = None;
        true
    }

    /// Moves the UI into cancelling while the cooperative worker winds down.
    pub fn mark_cancelling(&mut self) -> Option<u64> {
        let DiagnosticPhase::Running {
            run_id,
            kind,
            total,
        } = self.phase.clone()
        else {
            return None;
        };
        self.phase = DiagnosticPhase::Cancelling {
            run_id,
            kind,
            total,
        };
        Some(run_id)
    }

    /// Records a synchronous start failure while preserving the previous
    /// snapshot and never overriding an active run.
    pub fn fail_to_start(&mut self, message: impl Into<String>) -> bool {
        if self.is_busy() {
            return false;
        }
        self.phase = DiagnosticPhase::Failed {
            message: message.into(),
        };
        self.progress = None;
        self.copied_id = None;
        true
    }

    pub fn apply_progress(&mut self, run_id: u64, progress: DiagnosticProgress) -> bool {
        let DiagnosticPhase::Running { run_id: active, .. } = self.phase else {
            return false;
        };
        if active != run_id || self.progress.as_ref() == Some(&progress) {
            return false;
        }
        self.progress = Some(progress);
        true
    }

    /// Applies one worker event. Stale events for another run and events that
    /// are invalid for the current phase are ignored. Returns whether anything
    /// changed so the UI can avoid needless repaint notifications.
    pub fn apply_event(&mut self, event: &DiagnosticEvent) -> bool {
        match event {
            DiagnosticEvent::Progress { run_id, progress } => {
                self.apply_progress(*run_id, progress.clone())
            }
            DiagnosticEvent::Completed { run_id, snapshot } => {
                if self.active_run_id() != Some(*run_id) {
                    return false;
                }
                // A single-checker snapshot published by the MCP controller
                // may already be newer than this run's completion event (for
                // example when the run read the MCP state just before the
                // analysis finished). Never regress to an older snapshot;
                // the orchestrator's committed state is the newest one.
                if snapshot_is_at_least_as_new(snapshot, self.snapshot.as_ref()) {
                    self.snapshot = Some(snapshot.clone());
                }
                self.phase = DiagnosticPhase::Completed;
                self.progress = None;
                self.copied_id = None;
                true
            }
            DiagnosticEvent::Cancelled { run_id } => {
                if self.active_run_id() != Some(*run_id) {
                    return false;
                }
                self.phase = DiagnosticPhase::Cancelled;
                self.progress = None;
                true
            }
            DiagnosticEvent::Failed { run_id, message } => {
                if self.active_run_id() != Some(*run_id) {
                    return false;
                }
                self.phase = DiagnosticPhase::Failed {
                    message: message.clone(),
                };
                self.progress = None;
                true
            }
        }
    }

    /// Human progress line for the running phase, if any.
    pub fn progress_text(&self) -> Option<String> {
        match &self.phase {
            DiagnosticPhase::Running { kind, total, .. } => {
                let completed = self
                    .progress
                    .as_ref()
                    .map(|progress| progress.completed.min(progress.total))
                    .unwrap_or(0);
                let name = self
                    .progress
                    .as_ref()
                    .map(|progress| progress.name.as_str())
                    .unwrap_or(match kind {
                        DiagnosticRunKind::Full => "准备检查项",
                        DiagnosticRunKind::Single { name, .. } => name.as_str(),
                        DiagnosticRunKind::Tools => "准备检查内置工具",
                    });
                Some(format!("正在检查：{name} · 已完成 {completed} / {total}"))
            }
            DiagnosticPhase::Cancelling { .. } => {
                Some("正在安全停止当前检查，本次半成品不会保存…".to_owned())
            }
            _ => None,
        }
    }

    pub fn progress_fraction(&self) -> Option<f32> {
        match &self.phase {
            DiagnosticPhase::Running { total, .. } | DiagnosticPhase::Cancelling { total, .. } => {
                let completed = self
                    .progress
                    .as_ref()
                    .map(|progress| progress.completed)
                    .unwrap_or(0);
                let fraction = if *total == 0 {
                    0.0
                } else {
                    completed as f32 / *total as f32
                };
                Some(fraction.clamp(0.0, 1.0))
            }
            _ => None,
        }
    }

    pub fn toggle_details(&mut self, id: &str) -> bool {
        toggle_member(&mut self.expanded_details, id)
    }

    pub fn toggle_faq(&mut self, id: &str) -> bool {
        toggle_member(&mut self.expanded_faq, id)
    }

    pub fn mark_copied(&mut self, id: &str) -> bool {
        if self.copied_id.as_deref() == Some(id) {
            return false;
        }
        self.copied_id = Some(id.to_owned());
        true
    }

    /// Publishes a snapshot produced outside a `DiagnosticController` run
    /// (the MCP controller commits `single:mcp.config` snapshots through the
    /// shared orchestrator). The run phase is left untouched because no
    /// environment/tools run started; only the shared snapshot changes, so
    /// the Environment, Tools and MCP pages all read the same state.
    ///
    /// An older snapshot never replaces the currently displayed one.
    pub fn adopt_snapshot(&mut self, snapshot: DiagnosticSnapshot) -> bool {
        if !snapshot_is_at_least_as_new(&snapshot, self.snapshot.as_ref()) {
            return false;
        }
        if self.snapshot.as_ref() == Some(&snapshot) {
            return false;
        }
        self.snapshot = Some(snapshot);
        self.copied_id = None;
        true
    }
}

/// Returns whether `candidate` may replace `current`: equal-or-newer by its
/// RFC 3339 completion timestamp, or always when timestamps are unparsable.
fn snapshot_is_at_least_as_new(
    candidate: &DiagnosticSnapshot,
    current: Option<&DiagnosticSnapshot>,
) -> bool {
    let Some(current) = current else {
        return true;
    };
    let parsed = |snapshot: &DiagnosticSnapshot| -> Option<DateTime<FixedOffset>> {
        DateTime::parse_from_rfc3339(&snapshot.completed_at).ok()
    };
    match (parsed(candidate), parsed(current)) {
        (Some(candidate_at), Some(current_at)) => candidate_at >= current_at,
        _ => true,
    }
}

fn toggle_member(set: &mut BTreeSet<String>, id: &str) -> bool {
    if set.contains(id) {
        set.remove(id);
        false
    } else {
        set.insert(id.to_owned());
        true
    }
}

/// Counts by diagnostic status for summary text (not a score).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagnosticStatusCounts {
    pub passed: usize,
    pub warning: usize,
    pub failed: usize,
    pub not_found: usize,
    pub skipped: usize,
    pub unknown: usize,
}

impl DiagnosticStatusCounts {
    pub fn total(&self) -> usize {
        self.passed + self.warning + self.failed + self.not_found + self.skipped + self.unknown
    }
}

/// Counts every result in a snapshot without computing a score.
pub fn status_counts(snapshot: &DiagnosticSnapshot) -> DiagnosticStatusCounts {
    let mut counts = DiagnosticStatusCounts::default();
    for result in &snapshot.results {
        match result.status {
            DiagnosticStatus::Passed => counts.passed += 1,
            DiagnosticStatus::Warning => counts.warning += 1,
            DiagnosticStatus::Failed => counts.failed += 1,
            DiagnosticStatus::NotFound => counts.not_found += 1,
            DiagnosticStatus::Skipped => counts.skipped += 1,
            DiagnosticStatus::Unknown => counts.unknown += 1,
        }
    }
    counts
}

/// Results visible in the four Environment groups. Group C is derived from
/// `Category::CodingTools` in the current snapshot, so registering tool
/// checkers later automatically populates it without hardcoded tool rows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnvironmentGroups<'a> {
    pub system: Vec<&'a DiagnosticResult>,
    pub development: Vec<&'a DiagnosticResult>,
    pub coding_tools: Vec<&'a DiagnosticResult>,
    pub auxiliary: Vec<&'a DiagnosticResult>,
}

pub fn group_environment_results(snapshot: Option<&DiagnosticSnapshot>) -> EnvironmentGroups<'_> {
    snapshot
        .map(|snapshot| group_environment_results_from(&snapshot.results))
        .unwrap_or_default()
}

pub fn group_environment_results_from(results: &[DiagnosticResult]) -> EnvironmentGroups<'_> {
    let mut groups = EnvironmentGroups::default();
    for result in results {
        match result.category {
            DiagnosticCategory::System => groups.system.push(result),
            DiagnosticCategory::CodingTools => groups.coding_tools.push(result),
            DiagnosticCategory::Environment => match result.group {
                DiagnosticGroup::DevelopmentEnvironment => groups.development.push(result),
                DiagnosticGroup::DevelopmentAuxiliary => groups.auxiliary.push(result),
                _ => {}
            },
            DiagnosticCategory::Mcp => {}
        }
    }
    groups
}

/// Simplified Chinese label for each of the six diagnostic statuses.
pub fn diagnostic_status_label(status: DiagnosticStatus) -> &'static str {
    match status {
        DiagnosticStatus::Passed => "正常",
        DiagnosticStatus::Warning => "警告",
        DiagnosticStatus::Failed => "失败",
        DiagnosticStatus::NotFound => "未找到",
        DiagnosticStatus::Skipped => "已跳过",
        DiagnosticStatus::Unknown => "未知",
    }
}

pub fn issue_severity_label(severity: IssueSeverity) -> &'static str {
    match severity {
        IssueSeverity::Info => "提示",
        IssueSeverity::Low => "低",
        IssueSeverity::Medium => "中",
        IssueSeverity::High => "高",
        IssueSeverity::Critical => "严重",
    }
}

pub fn category_label(category: DiagnosticCategory) -> &'static str {
    match category {
        DiagnosticCategory::System => "系统",
        DiagnosticCategory::Environment => "开发环境",
        DiagnosticCategory::CodingTools => "Coding 工具",
        DiagnosticCategory::Mcp => "MCP",
    }
}

pub fn group_label(group: DiagnosticGroup) -> &'static str {
    match group {
        DiagnosticGroup::SystemBasics => "系统基础",
        DiagnosticGroup::DevelopmentEnvironment => "开发基础",
        DiagnosticGroup::AiCodingEnvironment => "AI Coding 环境",
        DiagnosticGroup::DevelopmentAuxiliary => "开发环境辅助",
        DiagnosticGroup::CodingTools => "Coding 工具",
        DiagnosticGroup::Mcp => "MCP 诊断",
    }
}

/// Safe, human-readable single-result summary for clipboard copy.
///
/// It includes the modeled result fields, issues, details, FAQ and official
/// URL, but never copies the internal `metadata` map (which can carry raw
/// environment-derived hints) and never emits stack traces.
pub fn format_result_for_clipboard(result: &DiagnosticResult) -> String {
    let mut output = String::new();
    let _ = writeln!(output, "VibeCheck 环境检测结果");
    let _ = writeln!(output, "名称：{}", result.name);
    let _ = writeln!(output, "标识：{}", result.id);
    let _ = writeln!(output, "状态：{}", diagnostic_status_label(result.status));
    let _ = writeln!(output, "分类：{}", category_label(result.category));
    let _ = writeln!(output, "分组：{}", group_label(result.group));
    let _ = writeln!(output, "摘要：{}", result.summary);
    if let Some(version) = &result.detected_version {
        let _ = writeln!(output, "版本：{version}");
    }
    if let Some(path) = &result.executable_path {
        let _ = writeln!(output, "路径：{path}");
    }
    let _ = writeln!(output, "检查方式：{}", result.check_method);
    let _ = writeln!(output, "通俗说明：{}", result.explanation);
    let _ = writeln!(
        output,
        "可选检查：{}",
        if result.is_optional { "是" } else { "否" }
    );
    if !result.issues.is_empty() {
        let _ = writeln!(output, "问题：");
        for issue in &result.issues {
            let _ = writeln!(
                output,
                "- [{}] {}：{}",
                issue_severity_label(issue.severity),
                issue.title,
                issue.message
            );
            if let Some(recommendation) = &issue.recommendation {
                let _ = writeln!(output, "  建议：{recommendation}");
            }
        }
    }
    if let Some(details) = &result.details {
        let _ = writeln!(output, "详情：\n{details}");
    }
    if !result.faq.is_empty() {
        let _ = writeln!(output, "常见问题：");
        for entry in &result.faq {
            let _ = writeln!(output, "问：{}", entry.question);
            let _ = writeln!(output, "答：{}", entry.answer);
        }
    }
    if let Some(url) = &result.official_url {
        let _ = writeln!(output, "官方说明：{url}");
    }
    let _ = writeln!(output, "检查时间：{}", result.checked_at);
    output
}
