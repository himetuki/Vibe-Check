//! Pure domain contracts shared by VibeCheck's application layers.
//!
//! This crate deliberately contains no Win32, filesystem, process, or UI code.

pub mod cancel;
pub mod checker;
pub mod custom_tools;
pub mod history;
pub mod mcp;
pub mod model;
pub mod reports;
pub mod scoring;
pub mod settings;
pub mod snapshot;

pub use cancel::CancellationToken;
pub use checker::{DiagnosticCheckOutput, DiagnosticChecker};
pub use custom_tools::{
    ConfirmedCustomToolProbe, CustomToolDefinition, CustomToolField, CustomToolPlanStatus,
    CustomToolProbePlan, CustomToolValidationError, MAX_CUSTOM_TOOL_COMMAND_CHARS,
    MAX_CUSTOM_TOOL_NAME_CHARS, MAX_CUSTOM_TOOL_VERSION_ARGUMENTS_CHARS,
};
pub use history::HistoryEntry;
pub use mcp::{
    MCP_CONFIG_CHECKER_ID, MCP_CONFIG_CHECKER_NAME, MCP_CONFIG_WEIGHT, MCP_OFFICIAL_URL,
    MCP_STATIC_BOUNDARY_ZH, MCP_STATIC_CHECK_METHOD_ZH, McpCheck, McpCheckKind, McpCheckOutcome,
    McpDiagnosticReport, McpEnvReference, McpServerReport, mcp_static_faq,
};
pub use model::{
    DiagnosticCategory, DiagnosticGroup, DiagnosticIssue, DiagnosticResult, DiagnosticStatus,
    FaqEntry, IssueSeverity,
};
pub use reports::{
    REPORT_PRODUCT, REPORT_PRODUCT_VERSION, REPORT_SCHEMA_VERSION, ReportDocument, ReportFormat,
    ReportRequest, ReportScope,
};
pub use scoring::{
    CATEGORY_ORDER, CategoryScore, DEFAULT_WARNING_CREDIT, HealthScore, HealthScoreCalculator,
    IssueSeverityCounts, StatusCounts, calculate_health_score, calculate_snapshot_health,
    category_weight, status_credit,
};
pub use settings::{
    ALLOW_NETWORK_CHECKS_LOCKED_OFF, AppSettings, AppSettingsValidationError,
    DEFAULT_HISTORY_LIMIT, MAX_HISTORY_LIMIT, MIN_HISTORY_LIMIT, REPORT_AUTO_REDACTION_ALWAYS_ON,
    SETTINGS_LANGUAGE_ZH_CN, ThemePreference,
};
pub use snapshot::{
    DiagnosticProgress, DiagnosticSnapshot, OrchestratorError, SCOPE_FULL, single_scope,
};
