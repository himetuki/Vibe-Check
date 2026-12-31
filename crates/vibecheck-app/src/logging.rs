//! Local shell logger backed by the Task-11 redacting file logger.
//!
//! Every shell/bootstrap event goes through [`SanitizedFileLogger`]: messages
//! are redacted before truncation, control characters cannot forge extra lines,
//! and the log file rotates by size. The app only writes fixed event codes and
//! readable storage errors — never environment values, snapshot payloads, raw
//! process output or credentials.

use std::io;
use std::path::Path;

use vibecheck_infrastructure::{AppDataPaths, LogError, SanitizedFileLogger};

/// Cloneable shell logger handle. Clones share the same rotating file sink.
#[derive(Clone, Default)]
pub struct AppLogger {
    sink: Option<SanitizedFileLogger>,
}

impl AppLogger {
    /// Opens `log_dir/vibecheck.log` through the sanitized rotating logger.
    ///
    /// `path` is the conventional log-file location; its parent directory is
    /// used as the log directory. Construction creates the directory if needed.
    pub fn open(path: &Path) -> io::Result<Self> {
        let directory = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        SanitizedFileLogger::from_log_dir(directory)
            .map(Self::from_sanitized)
            .map_err(|error| io::Error::other(error.to_string()))
    }

    /// Opens the sanitized logger for the supplied application data paths.
    pub fn open_paths(paths: &AppDataPaths) -> Result<Self, LogError> {
        SanitizedFileLogger::open(paths).map(Self::from_sanitized)
    }

    /// Wraps an already constructed sanitized logger.
    pub fn from_sanitized(sink: SanitizedFileLogger) -> Self {
        Self { sink: Some(sink) }
    }

    /// Borrows the underlying sanitized logger, when file logging is enabled.
    pub fn sanitized(&self) -> Option<&SanitizedFileLogger> {
        self.sink.as_ref()
    }

    /// A logger that intentionally keeps the application usable without disk.
    pub fn disabled() -> Self {
        Self::default()
    }

    /// Logs an informational event code or message.
    pub fn info(&self, event: &str) {
        if let Some(sink) = &self.sink {
            let _ = sink.info(event);
        }
    }

    /// Logs a warning event code or message.
    pub fn warn(&self, event: &str) {
        if let Some(sink) = &self.sink {
            let _ = sink.warn(event);
        }
    }

    /// Logs an error event code or readable storage error.
    pub fn error(&self, event: &str) {
        if let Some(sink) = &self.sink {
            let _ = sink.error(event);
        }
    }
}
