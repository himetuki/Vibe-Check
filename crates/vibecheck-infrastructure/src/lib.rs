//! Local application infrastructure: runtime data paths, atomic persistence,
//! SQLite history, settings, redaction, sanitized file logging, and report
//! generation. This layer never executes external commands or depends on GPUI.

pub mod custom_tools;
pub mod history;
pub mod logging;
pub mod paths;
pub mod reports;
pub mod security;
pub mod settings;

pub use custom_tools::{CustomToolIoOperation, CustomToolStoreError, JsonCustomToolStore};
pub use history::{HistoryStoreError, SqliteHistoryStore};
pub use logging::{
    DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_MESSAGE_CHARS, DEFAULT_MAX_ROTATED_FILES, LOG_FILE_NAME,
    LogError, LogLevel, LoggerLimits, MAX_ROTATED_FILES_CAP, SanitizedFileLogger,
};
pub use paths::{AppDataPaths, AppDataPathsError};
pub use reports::{
    REPORT_PRODUCT, REPORT_PRODUCT_VERSION, REPORT_SCHEMA_VERSION, ReportDocument, ReportError,
    ReportFormat, ReportGenerator, ReportIssue, ReportRequest, ReportScope, generate_report,
    redact_snapshot, resolve_categories,
};
pub use security::{REDACTED, Redactor, redact};
pub use settings::{
    JsonSettingsStore, SettingsIoOperation, SettingsLoadOutcome, SettingsLoadWarning,
    SettingsStoreError,
};
pub use vibecheck_core::{
    ALLOW_NETWORK_CHECKS_LOCKED_OFF, AppSettings, AppSettingsValidationError,
    DEFAULT_HISTORY_LIMIT, HistoryEntry, MAX_HISTORY_LIMIT, MIN_HISTORY_LIMIT,
    REPORT_AUTO_REDACTION_ALWAYS_ON, SETTINGS_LANGUAGE_ZH_CN, ThemePreference,
};
