//! Sanitized, bounded, append-only file logging.
//!
//! [`SanitizedFileLogger`] writes one timestamped entry per line to
//! `vibecheck.log` inside [`AppDataPaths::log_dir`]. Every message passes
//! through [`Redactor`] before it reaches disk, control characters and line
//! breaks are neutralized so one call always produces exactly one line, long
//! messages are truncated to a UTF-8-safe character cap, and the file rotates
//! by size so local logs stay bounded. The logger never reads environment
//! variables or credential files and never interprets its message as a format
//! string.
//!
//! All methods return a [`LogError`] instead of panicking on I/O failure. A
//! poisonable mutex is recovered so one failed writer cannot bring down later
//! logging. The file handle is held open and only the short append is
//! serialized under the lock; callers that need to keep the UI responsive
//! should still log from their worker or low-frequency paths.

use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{SecondsFormat, Utc};

use crate::paths::AppDataPaths;
use crate::security::Redactor;

/// Fixed log filename created under the configured log directory.
pub const LOG_FILE_NAME: &str = "vibecheck.log";
/// Default maximum size of one active log file before rotation (2 MiB).
pub const DEFAULT_MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Default number of rotated files kept beside the active log.
pub const DEFAULT_MAX_ROTATED_FILES: usize = 3;
/// Default maximum message length in Unicode scalar values.
pub const DEFAULT_MAX_MESSAGE_CHARS: usize = 4096;
/// Upper bound accepted for `max_rotated_files` so a misconfiguration cannot
/// create an unbounded number of files.
pub const MAX_ROTATED_FILES_CAP: usize = 32;

const TRUNCATION_SUFFIX: &str = " ...[truncated]";

/// Severity tag written before each message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    /// Uppercase tag written into the log line.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

impl fmt::Display for LogLevel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Bounds applied by [`SanitizedFileLogger`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoggerLimits {
    /// Rotate before a write would make the active file exceed this many bytes.
    /// A single line larger than this limit is still written once after rotation.
    pub max_file_bytes: u64,
    /// Number of rotated files (`vibecheck.log.1` … `.N`) kept; `0` deletes the
    /// old file when rotating. Capped at [`MAX_ROTATED_FILES_CAP`].
    pub max_rotated_files: usize,
    /// Maximum message length in Unicode scalar values after redaction;
    /// longer messages are cut and end with `...[truncated]`.
    pub max_message_chars: usize,
}

impl Default for LoggerLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_rotated_files: DEFAULT_MAX_ROTATED_FILES,
            max_message_chars: DEFAULT_MAX_MESSAGE_CHARS,
        }
    }
}

impl LoggerLimits {
    fn normalized(self) -> Self {
        Self {
            max_file_bytes: self.max_file_bytes.max(1),
            max_rotated_files: self.max_rotated_files.min(MAX_ROTATED_FILES_CAP),
            max_message_chars: self.max_message_chars.max(1),
        }
    }
}

/// File-system failure while opening, rotating, or writing the local log.
#[derive(Debug)]
pub struct LogError {
    context: &'static str,
    source: io::Error,
}

impl LogError {
    fn io(context: &'static str, source: io::Error) -> Self {
        Self { context, source }
    }
}

impl fmt::Display for LogError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}：{}", self.context, self.source)
    }
}

impl std::error::Error for LogError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

struct State {
    file: Option<File>,
    path: PathBuf,
    current_size: u64,
}

/// Thread-safe, redacting, size-rotated append-only file logger.
///
/// Clones share the same file handle and limits. Drop the last clone to close
/// the file; reopening a logger on the same path appends to the existing file.
#[derive(Clone)]
pub struct SanitizedFileLogger {
    inner: Arc<Mutex<State>>,
    path: PathBuf,
    redactor: Redactor,
    limits: LoggerLimits,
}

impl fmt::Debug for SanitizedFileLogger {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SanitizedFileLogger")
            .field("path", &self.path)
            .field("limits", &self.limits)
            .finish()
    }
}

impl SanitizedFileLogger {
    /// Returns `log_dir/vibecheck.log` for the supplied application paths.
    pub fn log_file_path(paths: &AppDataPaths) -> PathBuf {
        paths.log_dir.join(LOG_FILE_NAME)
    }

    /// Opens the logger under `paths.log_dir`, creating the directory and file
    /// when absent. Existing content is preserved (append mode).
    pub fn open(paths: &AppDataPaths) -> Result<Self, LogError> {
        Self::open_with_limits(paths, LoggerLimits::default())
    }

    /// Like [`Self::open`] with explicit size/message bounds.
    pub fn open_with_limits(paths: &AppDataPaths, limits: LoggerLimits) -> Result<Self, LogError> {
        Self::from_log_dir_with_limits(&paths.log_dir, limits)
    }

    /// Opens `log_dir/vibecheck.log` with default limits.
    pub fn from_log_dir(log_dir: impl AsRef<Path>) -> Result<Self, LogError> {
        Self::from_log_dir_with_limits(log_dir, LoggerLimits::default())
    }

    /// Opens `log_dir/vibecheck.log`, creating the directory if needed.
    pub fn from_log_dir_with_limits(
        log_dir: impl AsRef<Path>,
        limits: LoggerLimits,
    ) -> Result<Self, LogError> {
        let limits = limits.normalized();
        let directory = log_dir.as_ref();
        fs::create_dir_all(directory).map_err(|error| LogError::io("无法创建日志目录", error))?;
        let path = directory.join(LOG_FILE_NAME);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|error| LogError::io("无法打开日志文件", error))?;
        let current_size = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        Ok(Self {
            inner: Arc::new(Mutex::new(State {
                file: Some(file),
                path: path.clone(),
                current_size,
            })),
            path,
            redactor: Redactor::new(),
            limits,
        })
    }

    /// Full path of the active log file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Effective normalized limits.
    pub fn limits(&self) -> LoggerLimits {
        self.limits
    }

    /// Appends one sanitized entry with a UTC RFC 3339 millisecond timestamp.
    pub fn log(&self, level: LogLevel, message: &str) -> Result<(), LogError> {
        let safe_message = sanitize_message(&self.redactor, message, self.limits.max_message_chars);
        let timestamp = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let line = format!("{timestamp} [{}] {safe_message}\n", level.as_str());
        let line_length = line.len() as u64;

        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.file.is_none() {
            reopen(&mut state).map_err(|error| LogError::io("无法重新打开日志文件", error))?;
        }
        if state.current_size > 0
            && state.current_size.saturating_add(line_length) > self.limits.max_file_bytes
        {
            rotate(&mut state, self.limits.max_rotated_files)
                .map_err(|error| LogError::io("无法轮转日志文件", error))?;
        }
        let file = state
            .file
            .as_mut()
            .expect("log file is reopened before every write");
        file.write_all(line.as_bytes())
            .map_err(|error| LogError::io("无法写入日志文件", error))?;
        file.flush()
            .map_err(|error| LogError::io("无法刷新日志文件", error))?;
        state.current_size = state.current_size.saturating_add(line_length);
        Ok(())
    }

    /// Logs a `DEBUG` entry.
    pub fn debug(&self, message: &str) -> Result<(), LogError> {
        self.log(LogLevel::Debug, message)
    }

    /// Logs an `INFO` entry.
    pub fn info(&self, message: &str) -> Result<(), LogError> {
        self.log(LogLevel::Info, message)
    }

    /// Logs a `WARN` entry.
    pub fn warn(&self, message: &str) -> Result<(), LogError> {
        self.log(LogLevel::Warn, message)
    }

    /// Logs an `ERROR` entry.
    pub fn error(&self, message: &str) -> Result<(), LogError> {
        self.log(LogLevel::Error, message)
    }
}

fn rotated_path(path: &Path, index: usize) -> PathBuf {
    let mut name: OsString = path.file_name().map(OsString::from).unwrap_or_default();
    name.push(format!(".{index}"));
    path.with_file_name(name)
}

fn reopen(state: &mut State) -> io::Result<()> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&state.path)?;
    state.current_size = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    state.file = Some(file);
    Ok(())
}

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn rotate(state: &mut State, max_rotated_files: usize) -> io::Result<()> {
    let path = state.path.clone();
    // Close the current handle before renaming on Windows.
    state.file = None;
    let max_rotated = max_rotated_files.min(MAX_ROTATED_FILES_CAP);
    if max_rotated == 0 {
        remove_if_exists(&path)?;
    } else {
        for index in (1..=max_rotated).rev() {
            let target = rotated_path(&path, index);
            let source = if index == 1 {
                path.clone()
            } else {
                rotated_path(&path, index - 1)
            };
            if source.exists() {
                if target.exists() {
                    fs::remove_file(&target)?;
                }
                fs::rename(&source, &target)?;
            }
        }
    }
    reopen(state)
}

fn sanitize_message(redactor: &Redactor, message: &str, max_chars: usize) -> String {
    // Redact the complete message first so a secret never survives merely
    // because it sits beyond the truncation point.
    let redacted = redactor.redact(message);
    let mut normalized = String::with_capacity(redacted.len());
    for character in redacted.chars() {
        if character.is_control() {
            normalized.push(' ');
        } else {
            normalized.push(character);
        }
    }
    if normalized.chars().count() <= max_chars {
        return normalized;
    }
    let suffix_chars = TRUNCATION_SUFFIX.chars().count();
    if max_chars > suffix_chars {
        let keep = max_chars - suffix_chars;
        let mut truncated: String = normalized.chars().take(keep).collect();
        truncated.push_str(TRUNCATION_SUFFIX);
        truncated
    } else {
        normalized.chars().take(max_chars).collect()
    }
}
