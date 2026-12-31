//! GPU-independent state for the application shell.

pub mod dashboard;
pub mod diagnostic_controller;
pub mod diagnostics;
pub mod history_recorder;
pub mod mcp;
pub mod navigation;
pub mod reports;
pub mod settings;
pub mod skills;
pub mod theme;
pub mod tools;

pub use dashboard::{
    BasicEnvironmentSummary, CodingToolsSummary, DashboardProjection, DashboardState, McpOverview,
    RECENT_HISTORY_LIMIT, RecentHistoryStatus, format_local_datetime, scope_display_label,
    summarize_basic_environment, summarize_coding_tools, summarize_mcp, windows_version,
};
pub use diagnostic_controller::{
    DiagnosticBackend, DiagnosticCheckerInfo, DiagnosticController, StartRunError,
};
pub use diagnostics::{
    DiagnosticEvent, DiagnosticPhase, DiagnosticRunKind, DiagnosticRunStart,
    DiagnosticStatusCounts, DiagnosticsState, EnvironmentGroups, category_label,
    diagnostic_status_label, format_result_for_clipboard, group_environment_results, group_label,
    issue_severity_label, status_counts,
};
pub use history_recorder::{
    HistoryController, HistoryEvent, HistoryRecorder, HistorySettings, HistorySink,
    HistoryStartError, RecordOutcome, RecordStart,
};
pub use mcp::{
    McpActivity, McpBackend, McpController, McpEvent, McpFilePicker, McpInitialState, McpOperation,
    McpRunStart, McpStartError, McpState, OrchestratorMcpBackend, RfdFilePicker,
    friendly_analysis_error, static_outcome_label,
};
pub use navigation::{NavigationState, Route};
pub use reports::{
    ExportEvent, ExportRunStart, ExportStartError, ExportUiState, HistoryReportNavigation,
    PreviewStatus, ReportExportBackend, ReportExportController, ReportSourceState, ReportsState,
    RfdReportExporter, plan_history_report_navigation, with_report_extension, write_report_file,
};
pub use settings::{
    SETTINGS_LOAD_WARNING_TEXT, SettingsChangeOutcome, SettingsController, SettingsFeedback,
    SettingsField, SettingsPageState, SettingsPersistence, StartupDecision, StartupOutcome,
    StartupPolicy, apply_settings_to_history, run_startup_policy,
};
pub use skills::{
    ProcessSkillsBackend, SkillsBackend, SkillsController, SkillsEvent, SkillsPhase,
    SkillsRunStart, SkillsStartError, SkillsState, agent_label, redact_description,
    skill_source_label, skill_status_label,
};
pub use theme::ThemeMode;
pub use tools::{
    AddToolField, AddToolFormState, AddToolOutcome, BuiltinToolSpec, BuiltinToolView,
    CustomProbeBackend, CustomProbeController, CustomProbeEvent, CustomProbeStart,
    CustomProbeStartError, CustomToolConfirmation, CustomToolEntry, CustomToolRunState, StatusTone,
    ToolKind, ToolStatus, ToolsState, breakable_display, build_confirmation, builtin_tool_specs,
    builtin_tool_views, display_checked_at, safe_truncate,
};
