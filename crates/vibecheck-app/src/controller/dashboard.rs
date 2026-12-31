//! GPU-independent Dashboard projections and recent-history state.
//!
//! Every number shown on the Dashboard is derived here (or by Task-11's
//! [`HealthScoreCalculator`]) from a real [`DiagnosticSnapshot`] or a persisted
//! [`HistoryEntry`]. The view never computes a score, invents a value, or reads
//! storage itself.

use chrono::Local;
use vibecheck_core::{
    DiagnosticCategory, DiagnosticResult, DiagnosticSnapshot, DiagnosticStatus, HealthScore,
    HealthScoreCalculator, HistoryEntry, IssueSeverityCounts, MCP_CONFIG_CHECKER_ID,
    McpCheckOutcome, StatusCounts,
};

use super::diagnostic_controller::DiagnosticCheckerInfo;

/// Dashboard shows the five newest persisted diagnostics.
pub const RECENT_HISTORY_LIMIT: usize = 5;

/// Formats an RFC 3339 timestamp in the machine's local timezone.
///
/// Unparsable legacy values are returned unchanged so the UI never hides a
/// value it cannot format and never panics on old database rows.
pub fn format_local_datetime(value: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(value) {
        Ok(parsed) => parsed
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        Err(_) => value.to_owned(),
    }
}

/// Real Windows version from the `system.windows` result of a snapshot.
///
/// The value is the checker's `detected_version` (product name, display version
/// and build derived from read-only registry probes). A missing, unrelated or
/// blank result yields `None`; the UI renders an honest placeholder then.
pub fn windows_version(snapshot: Option<&DiagnosticSnapshot>) -> Option<String> {
    let result = snapshot?.find("system.windows")?;
    let version = result.detected_version.as_deref()?.trim();
    if version.is_empty() {
        None
    } else {
        Some(version.to_owned())
    }
}

/// Human-readable scope name for a snapshot or history row.
///
/// `single:<checker-id>` scopes are resolved against the live checker catalog
/// so Chinese check names stay in one place; an unknown checker falls back to
/// its identifier without inventing a label.
pub fn scope_display_label(scope: &str, catalog: &[DiagnosticCheckerInfo]) -> String {
    match scope {
        "full" => "全面检查".to_owned(),
        "tools" => "Coding 工具检查".to_owned(),
        value if value.starts_with("single:") => {
            let id = &value["single:".len()..];
            match catalog
                .iter()
                .find(|entry| entry.id == id)
                .map(|entry| entry.name.trim())
            {
                Some(name) if !name.is_empty() => format!("单项检查 · {name}"),
                _ => format!("单项检查 · {id}"),
            }
        }
        other if other.trim().is_empty() => "未知范围".to_owned(),
        other => format!("检测 · {other}"),
    }
}

/// Overview of the required, weighted Environment items.
///
/// Rule (fixed and documented in the UI footnote):
/// * denominator = results in `DiagnosticCategory::Environment` that are not
///   optional and have a finite positive weight (the registered required set);
/// * numerator = those required items whose status is `Passed` (a warning is
///   not a pass; skipped/unknown items stay in the denominator and do not
///   count as passed).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BasicEnvironmentSummary {
    /// Required weighted Environment items whose status is `Passed`.
    pub passed_required: usize,
    /// All required weighted Environment items present in the snapshot.
    pub total_required: usize,
}

impl BasicEnvironmentSummary {
    /// Whether the snapshot contains at least one required Environment item.
    pub fn has_data(&self) -> bool {
        self.total_required > 0
    }
}

fn is_required_weighted(result: &DiagnosticResult) -> bool {
    !result.is_optional && result.weight.is_finite() && result.weight > 0.0
}

/// Counts the required Environment items that passed.
pub fn summarize_basic_environment(results: &[DiagnosticResult]) -> BasicEnvironmentSummary {
    let mut summary = BasicEnvironmentSummary::default();
    for result in results {
        if result.category != DiagnosticCategory::Environment || !is_required_weighted(result) {
            continue;
        }
        summary.total_required += 1;
        if result.status == DiagnosticStatus::Passed {
            summary.passed_required += 1;
        }
    }
    summary
}

/// Discovery overview for Coding tools.
///
/// A tool is "discovered" when its result is `Passed` or `Warning`; CLI and GUI
/// results are separated through the checker's modeled `kind` metadata.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodingToolsSummary {
    /// Passed or Warning results across CLI and GUI tools.
    pub discovered: usize,
    /// Discovered results whose metadata `kind` is `cli`.
    pub cli_discovered: usize,
    /// Discovered results whose metadata `kind` is `gui`.
    pub gui_discovered: usize,
    /// Discovered results without a recognized `kind` (defensive fallback).
    pub other_discovered: usize,
    /// Every core CodingTools result present in the snapshot, discovered or
    /// not. Optional extended Agent results (weight 0) are excluded from this
    /// legacy card summary.
    pub total_results: usize,
}

impl CodingToolsSummary {
    /// Whether the snapshot contains any CodingTools result at all.
    pub fn has_data(&self) -> bool {
        self.total_results > 0
    }
}

/// Counts discovered 1.0 core Coding tools from real results. Optional 1.1
/// extended Agent results (`metadata.tier == "extended"`, weight 0) are shown
/// on the Coding Tools / Environment pages but never inflate the core card.
pub fn summarize_coding_tools(results: &[DiagnosticResult]) -> CodingToolsSummary {
    let mut summary = CodingToolsSummary::default();
    for result in results
        .iter()
        .filter(|result| result.category == DiagnosticCategory::CodingTools)
        .filter(|result| result.metadata.get("tier").map(String::as_str) != Some("extended"))
    {
        summary.total_results += 1;
        if matches!(
            result.status,
            DiagnosticStatus::Passed | DiagnosticStatus::Warning
        ) {
            summary.discovered += 1;
            match result.metadata.get("kind").map(String::as_str) {
                Some("cli") => summary.cli_discovered += 1,
                Some("gui") => summary.gui_discovered += 1,
                _ => summary.other_discovered += 1,
            }
        }
    }
    summary
}

/// Static MCP overview by server outcome.
///
/// Counts come from the privacy-safe `mcp_report.servers` snapshot detail. A
/// snapshot without a selected/analysed configuration is `checked == false` and
/// must never be presented as "all normal". For legacy snapshots without the
/// detail report, the aggregate `mcp.config` result is classified instead. A
/// checked report with no server rows (for example a file-level parse failure)
/// is counted from the aggregate/file status so the failure is not hidden.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct McpOverview {
    /// Whether a configuration was actually checked.
    pub checked: bool,
    /// Servers with `Passed` outcome.
    pub normal: usize,
    /// Servers with `Warning` outcome.
    pub warning: usize,
    /// Servers with `Failed` outcome.
    pub abnormal: usize,
    /// Servers with `Unknown` outcome (found but not verified).
    pub unknown: usize,
}

impl McpOverview {
    /// Total checked server units (or one file-level unit).
    pub fn total(&self) -> usize {
        self.normal + self.warning + self.abnormal + self.unknown
    }
}

/// Projects the MCP overview from a snapshot's aggregate result and detail report.
pub fn summarize_mcp(snapshot: &DiagnosticSnapshot) -> McpOverview {
    let aggregate = snapshot.find(MCP_CONFIG_CHECKER_ID);
    if aggregate.is_some_and(|result| result.status == DiagnosticStatus::Skipped) {
        return McpOverview::default();
    }
    if let Some(report) = &snapshot.mcp_report {
        let mut overview = McpOverview {
            checked: true,
            ..McpOverview::default()
        };
        for server in &report.servers {
            match server.status {
                McpCheckOutcome::Passed => overview.normal += 1,
                McpCheckOutcome::Warning => overview.warning += 1,
                McpCheckOutcome::Failed => overview.abnormal += 1,
                McpCheckOutcome::Unknown => overview.unknown += 1,
            }
        }
        if report.servers.is_empty() {
            let fallback = aggregate
                .map(|result| result.status)
                .unwrap_or(match report.status {
                    McpCheckOutcome::Passed => DiagnosticStatus::Passed,
                    McpCheckOutcome::Warning => DiagnosticStatus::Warning,
                    McpCheckOutcome::Failed => DiagnosticStatus::Failed,
                    McpCheckOutcome::Unknown => DiagnosticStatus::Unknown,
                });
            classify_single_mcp_outcome(&mut overview, fallback);
        }
        return overview;
    }
    let Some(result) = aggregate else {
        return McpOverview::default();
    };
    if result.status == DiagnosticStatus::Skipped {
        return McpOverview::default();
    }
    let mut overview = McpOverview {
        checked: true,
        ..McpOverview::default()
    };
    classify_single_mcp_outcome(&mut overview, result.status);
    overview
}

fn classify_single_mcp_outcome(overview: &mut McpOverview, status: DiagnosticStatus) {
    match status {
        DiagnosticStatus::Passed => overview.normal += 1,
        DiagnosticStatus::Warning => overview.warning += 1,
        DiagnosticStatus::Failed | DiagnosticStatus::NotFound => overview.abnormal += 1,
        DiagnosticStatus::Unknown => overview.unknown += 1,
        DiagnosticStatus::Skipped => {}
    }
}

/// Everything the Dashboard needs for one render, derived from the current
/// snapshot (which may be a snapshot restored from history after restart).
#[derive(Clone, Debug, PartialEq)]
pub struct DashboardProjection {
    /// Whether any completed snapshot exists.
    pub has_snapshot: bool,
    /// Real Windows version from `system.windows`, when present.
    pub windows_version: Option<String>,
    /// Snapshot completion time (RFC 3339), when a snapshot exists.
    pub last_checked_at: Option<String>,
    /// Task-11 health score and coverage; `None` without a snapshot. The score
    /// field inside may still be `None` when nothing was evaluable.
    pub health: Option<HealthScore>,
    /// Required Environment pass/total counts.
    pub basic_environment: BasicEnvironmentSummary,
    /// Coding tool discovery counts.
    pub coding_tools: CodingToolsSummary,
    /// MCP static overview.
    pub mcp: McpOverview,
    /// Issue counts by severity (from the Task-11 projection).
    pub issues: IssueSeverityCounts,
}

impl DashboardProjection {
    /// Empty projection used before any diagnostic snapshot exists.
    pub fn empty() -> Self {
        Self {
            has_snapshot: false,
            windows_version: None,
            last_checked_at: None,
            health: None,
            basic_environment: BasicEnvironmentSummary::default(),
            coding_tools: CodingToolsSummary::default(),
            mcp: McpOverview::default(),
            issues: IssueSeverityCounts::default(),
        }
    }

    /// Projects the dashboard from the current completed snapshot.
    pub fn from_snapshot(snapshot: Option<&DiagnosticSnapshot>) -> Self {
        let Some(snapshot) = snapshot else {
            return Self::empty();
        };
        let health = HealthScoreCalculator::new().calculate_snapshot(snapshot);
        Self {
            has_snapshot: true,
            windows_version: windows_version(Some(snapshot)),
            last_checked_at: Some(snapshot.completed_at.clone()),
            issues: health.issues_by_severity,
            basic_environment: summarize_basic_environment(&snapshot.results),
            coding_tools: summarize_coding_tools(&snapshot.results),
            mcp: summarize_mcp(snapshot),
            health: Some(health),
        }
    }

    /// The optional rounded health score (`None` when not evaluable).
    pub fn score(&self) -> Option<u8> {
        self.health.as_ref().and_then(|health| health.score)
    }

    /// Coverage percentage, when a snapshot exists.
    pub fn coverage_percent(&self) -> Option<f64> {
        self.health.as_ref().map(|health| health.coverage_percent)
    }

    /// Status counts for passed / warning / failed, when a snapshot exists.
    pub fn counts(&self) -> Option<StatusCounts> {
        self.health.as_ref().map(|health| health.counts)
    }
}

/// Load state of the recent-history list. Entries already shown are preserved
/// while a refresh is running or after a refresh failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecentHistoryStatus {
    /// A background read is in flight.
    Loading,
    /// The last read completed (possibly with zero rows).
    Ready,
    /// The last read failed with a human-readable message.
    Failed(String),
}

impl Default for RecentHistoryStatus {
    fn default() -> Self {
        Self::Loading
    }
}

/// UI state owned by the Dashboard: recent history rows, warnings and notices.
#[derive(Clone, Debug, PartialEq)]
pub struct DashboardState {
    recent: Vec<HistoryEntry>,
    recent_status: RecentHistoryStatus,
    recent_seq_seen: u64,
    save_warning: Option<String>,
    saved_notice: Option<i64>,
    settings_warning: Option<String>,
}

impl Default for DashboardState {
    fn default() -> Self {
        Self {
            recent: Vec::new(),
            recent_status: RecentHistoryStatus::Loading,
            recent_seq_seen: 0,
            save_warning: None,
            saved_notice: None,
            settings_warning: None,
        }
    }
}

impl DashboardState {
    /// Creates state carrying the startup settings warning, if any.
    pub fn with_settings_warning(settings_warning: Option<String>) -> Self {
        Self {
            settings_warning,
            ..Self::default()
        }
    }

    /// Newest-first history summaries currently displayed (never more than 5).
    pub fn recent(&self) -> &[HistoryEntry] {
        &self.recent
    }

    /// Current load status of the recent-history feed.
    pub fn recent_status(&self) -> &RecentHistoryStatus {
        &self.recent_status
    }

    /// Readable error of the last failed recent-history load, if any.
    pub fn recent_error(&self) -> Option<&str> {
        match &self.recent_status {
            RecentHistoryStatus::Failed(message) => Some(message.as_str()),
            _ => None,
        }
    }

    /// Last auto-save failure shown next to the recent history list.
    pub fn save_warning(&self) -> Option<&str> {
        self.save_warning.as_deref()
    }

    /// Row id of the most recent successful auto-save in this session.
    pub fn saved_notice(&self) -> Option<i64> {
        self.saved_notice
    }

    /// Startup warning produced while loading `settings.json`.
    pub fn settings_warning(&self) -> Option<&str> {
        self.settings_warning.as_deref()
    }

    /// Marks a new recent-history read as in flight without hiding known rows.
    pub fn begin_recent_load(&mut self) {
        self.recent_status = RecentHistoryStatus::Loading;
    }

    /// Applies a loaded recent-history page. Older responses are ignored.
    pub fn apply_recent(&mut self, seq: u64, entries: Vec<HistoryEntry>) -> bool {
        if seq <= self.recent_seq_seen {
            return false;
        }
        self.recent_seq_seen = seq;
        self.recent = entries.into_iter().take(RECENT_HISTORY_LIMIT).collect();
        self.recent_status = RecentHistoryStatus::Ready;
        true
    }

    /// Applies a failed recent-history read, preserving previously loaded rows.
    pub fn apply_recent_error(&mut self, seq: u64, message: String) -> bool {
        if seq <= self.recent_seq_seen {
            return false;
        }
        self.recent_seq_seen = seq;
        self.recent_status = RecentHistoryStatus::Failed(message);
        true
    }

    /// Records a failure that never produced a sequenced worker response (for
    /// example an unavailable database or a rejected worker start).
    pub fn force_recent_error(&mut self, message: String) {
        self.recent_status = RecentHistoryStatus::Failed(message);
    }

    /// Records one successful auto-save.
    pub fn apply_saved(&mut self, history_id: i64) {
        self.save_warning = None;
        self.saved_notice = Some(history_id);
    }

    /// Records one failed auto-save without discarding the in-memory snapshot.
    pub fn apply_save_error(&mut self, message: String) {
        self.save_warning = Some(message);
        self.saved_notice = None;
    }

    /// Replaces the settings-load warning (used by tests and future settings UI).
    pub fn set_settings_warning(&mut self, warning: Option<String>) {
        self.settings_warning = warning;
    }
}
