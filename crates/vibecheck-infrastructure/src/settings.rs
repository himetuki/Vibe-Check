//! Atomic, thread-safe local persistence for [`AppSettings`].
//!
//! Loading never rewrites a damaged file. It returns defaults together with a
//! structured warning so the caller can report the problem without losing the
//! original bytes. Saving validates first, writes and syncs a unique temporary
//! file in the destination directory, and atomically replaces the target. If
//! the existing target is corrupt or invalid, an explicit save first preserves
//! its exact bytes in a sibling `.corrupt-…` backup before replacing it.

use std::collections::HashMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use uuid::Uuid;
use vibecheck_core::{AppSettings, AppSettingsValidationError};

use crate::AppDataPaths;

static PATH_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();

/// Filesystem action associated with a settings storage failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsIoOperation {
    /// Reading the existing settings file.
    Read,
    /// Creating the settings parent directory.
    CreateDirectory,
    /// Writing a same-directory temporary settings file.
    Write,
    /// Flushing the temporary settings file to disk.
    Sync,
    /// Atomically replacing the target settings file.
    Replace,
    /// Preserving a corrupt existing settings file before replacement.
    BackupCorrupt,
}

impl fmt::Display for SettingsIoOperation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Read => "读取设置文件",
            Self::CreateDirectory => "创建设置目录",
            Self::Write => "写入设置临时文件",
            Self::Sync => "同步设置临时文件",
            Self::Replace => "原子替换设置文件",
            Self::BackupCorrupt => "备份损坏的设置文件",
        })
    }
}

fn io_kind_label(kind: io::ErrorKind) -> &'static str {
    match kind {
        io::ErrorKind::NotFound => "文件或目录不存在",
        io::ErrorKind::PermissionDenied => "权限不足",
        io::ErrorKind::AlreadyExists => "目标已存在",
        io::ErrorKind::InvalidInput => "输入无效",
        io::ErrorKind::InvalidData => "数据无效",
        io::ErrorKind::ReadOnlyFilesystem => "文件系统只读",
        io::ErrorKind::StorageFull => "磁盘空间不足",
        _ => "输入输出错误",
    }
}

/// Failure saving settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsStoreError {
    /// The in-memory settings failed validation.
    Validation(AppSettingsValidationError),
    /// The path cannot name a settings file.
    InvalidPath {
        /// Rejected path.
        path: PathBuf,
        /// Human-readable reason.
        reason: &'static str,
    },
    /// JSON encoding failed.
    Serialization {
        /// Serializer diagnostic.
        reason: String,
    },
    /// Filesystem operation failed; the previous target is left untouched.
    Io {
        /// Affected path.
        path: PathBuf,
        /// Operation that failed.
        operation: SettingsIoOperation,
        /// Underlying error kind.
        kind: io::ErrorKind,
        /// Underlying OS error code, when provided by the platform.
        raw_os_error: Option<i32>,
    },
}

impl SettingsStoreError {
    /// Returns the affected path for filesystem errors.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::InvalidPath { path, .. } | Self::Io { path, .. } => Some(path),
            Self::Validation(_) | Self::Serialization { .. } => None,
        }
    }
}

impl fmt::Display for SettingsStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(error) => write!(formatter, "设置无法保存：{error}"),
            Self::InvalidPath { path, reason } => write!(
                formatter,
                "设置文件路径无效（{}）：{reason}。",
                path.display()
            ),
            Self::Serialization { reason } => {
                write!(formatter, "无法序列化设置内容：{reason}")
            }
            Self::Io {
                path,
                operation,
                kind,
                raw_os_error,
            } => {
                write!(
                    formatter,
                    "{operation}失败（{}，{}",
                    path.display(),
                    io_kind_label(*kind)
                )?;
                if let Some(code) = raw_os_error {
                    write!(formatter, "，系统错误码 {code}")?;
                }
                formatter.write_str("）。")
            }
        }
    }
}

impl std::error::Error for SettingsStoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Validation(error) => Some(error),
            _ => None,
        }
    }
}

/// Structured diagnostic attached when loading falls back to defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsLoadWarning {
    /// The existing file is unreadable as valid VibeCheck settings. Its bytes
    /// remain untouched at the original path until an explicit save.
    InvalidFile {
        /// Settings path.
        path: PathBuf,
        /// Parse or validation diagnostic; never the file contents.
        reason: String,
    },
    /// Reading the existing path failed for a non-`NotFound` I/O reason.
    Io {
        /// Settings path.
        path: PathBuf,
        /// Operation that failed (currently `Read`).
        operation: SettingsIoOperation,
        /// Underlying error kind.
        kind: io::ErrorKind,
        /// Underlying OS error code, when available.
        raw_os_error: Option<i32>,
    },
}

impl SettingsLoadWarning {
    /// Returns the affected settings path.
    pub fn path(&self) -> &Path {
        match self {
            Self::InvalidFile { path, .. } | Self::Io { path, .. } => path,
        }
    }
}

impl fmt::Display for SettingsLoadWarning {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFile { path, reason } => write!(
                formatter,
                "设置文件无效（{}）：{reason}；已安全使用默认设置并保留原文件。",
                path.display()
            ),
            Self::Io {
                path,
                operation,
                kind,
                raw_os_error,
            } => {
                write!(
                    formatter,
                    "{}失败（{}，{}",
                    operation,
                    path.display(),
                    io_kind_label(*kind)
                )?;
                if let Some(code) = raw_os_error {
                    write!(formatter, "，系统错误码 {code}")?;
                }
                formatter.write_str("）；已安全使用默认设置并保留原文件。")
            }
        }
    }
}

impl std::error::Error for SettingsLoadWarning {}

/// Result of loading settings: either the persisted values or safe defaults,
/// plus an optional diagnostic for a corrupt/unreadable file.
///
/// A missing file is a clean first run: it yields defaults with `warning: None`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsLoadOutcome {
    /// Loaded settings, or defaults when `warning` is present.
    pub settings: AppSettings,
    /// Why loading fell back to defaults, if it did.
    pub warning: Option<SettingsLoadWarning>,
}

impl SettingsLoadOutcome {
    fn clean(settings: AppSettings) -> Self {
        Self {
            settings,
            warning: None,
        }
    }

    fn fallback(warning: SettingsLoadWarning) -> Self {
        Self {
            settings: AppSettings::default(),
            warning: Some(warning),
        }
    }

    /// Returns whether loading fell back to defaults because of a problem.
    pub fn has_warning(&self) -> bool {
        self.warning.is_some()
    }

    /// Returns whether loading had to use the default fallback.
    pub fn used_default_fallback(&self) -> bool {
        self.warning.is_some()
    }

    /// Consumes the outcome and returns the selected settings.
    pub fn into_settings(self) -> AppSettings {
        self.settings
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn normalized_lock_key(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    PathBuf::from(absolute.to_string_lossy().replace('/', "\\").to_lowercase())
}

fn lock_for_path(path: &Path) -> Arc<Mutex<()>> {
    let key = normalized_lock_key(path);
    let registry = PATH_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut locks = lock_unpoisoned(registry);
    Arc::clone(locks.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))))
}

fn io_error(path: &Path, operation: SettingsIoOperation, error: &io::Error) -> SettingsStoreError {
    SettingsStoreError::Io {
        path: path.to_path_buf(),
        operation,
        kind: error.kind(),
        raw_os_error: error.raw_os_error(),
    }
}

fn io_warning(
    path: &Path,
    operation: SettingsIoOperation,
    error: &io::Error,
) -> SettingsLoadWarning {
    SettingsLoadWarning::Io {
        path: path.to_path_buf(),
        operation,
        kind: error.kind(),
        raw_os_error: error.raw_os_error(),
    }
}

fn parse_settings(bytes: &[u8]) -> Result<AppSettings, String> {
    let settings = serde_json::from_slice::<AppSettings>(bytes)
        .map_err(|error| format!("设置 JSON 解析失败：{error}"))?;
    settings
        .validate()
        .map_err(|error| format!("设置值无效：{error}"))?;
    Ok(settings)
}

/// Thread-safe atomic JSON store for [`AppDataPaths::settings_path`].
///
/// Clones and independently constructed stores pointing at the same normalized
/// path share one process-local mutex. Cross-process writers are not
/// coordinated beyond atomic replacement.
#[derive(Clone, Debug)]
pub struct JsonSettingsStore {
    path: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl JsonSettingsStore {
    /// Creates a store for the settings path in application data paths.
    pub fn from_paths(paths: &AppDataPaths) -> Self {
        Self::new(paths.settings_path.clone())
    }

    /// Creates a store for an explicit path. Construction performs no I/O.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let lock = lock_for_path(&path);
        Self { path, lock }
    }

    /// Returns the exact JSON file path used by this store.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Loads settings without modifying the filesystem.
    ///
    /// * Missing file → defaults, no warning.
    /// * Valid JSON and valid values → loaded settings, no warning.
    /// * Corrupt/invalid JSON or invalid values → defaults plus
    ///   [`SettingsLoadWarning::InvalidFile`], original bytes left untouched.
    /// * Other read errors → defaults plus [`SettingsLoadWarning::Io`].
    ///
    /// Unknown JSON fields and attempted overrides of read-only safety fields
    /// are ignored by [`AppSettings`] deserialization and do not affect the
    /// read-only getters.
    pub fn load(&self) -> SettingsLoadOutcome {
        let _guard = lock_unpoisoned(&self.lock);
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return SettingsLoadOutcome::clean(AppSettings::default());
            }
            Err(error) => {
                return SettingsLoadOutcome::fallback(io_warning(
                    &self.path,
                    SettingsIoOperation::Read,
                    &error,
                ));
            }
        };
        match parse_settings(&bytes) {
            Ok(settings) => SettingsLoadOutcome::clean(settings),
            Err(reason) => SettingsLoadOutcome::fallback(SettingsLoadWarning::InvalidFile {
                path: self.path.clone(),
                reason,
            }),
        }
    }

    /// Validates and atomically persists the complete settings document.
    ///
    /// Validation requires `language == "zh-CN"` and `history_limit` in
    /// `1..=100`; invalid values return an error before touching the disk.
    /// Read-only policy values are always serialized as redaction on and
    /// network checks off.
    ///
    /// The JSON bytes are written and synced in a unique same-directory
    /// temporary file before atomic replacement. If an existing file is
    /// invalid, its exact bytes are first copied to a synced sibling backup
    /// named `<original>.corrupt-<uuid>.bak`. Any failure leaves the old target
    /// unchanged and removes the temporary file.
    pub fn save(&self, settings: &AppSettings) -> Result<(), SettingsStoreError> {
        settings
            .validate()
            .map_err(SettingsStoreError::Validation)?;
        let mut encoded = serde_json::to_vec_pretty(settings).map_err(|error| {
            SettingsStoreError::Serialization {
                reason: error.to_string(),
            }
        })?;
        encoded.push(b'\n');

        let _guard = lock_unpoisoned(&self.lock);
        if self.path.as_os_str().is_empty()
            || self.path.file_name().is_none_or(|name| name.is_empty())
        {
            return Err(SettingsStoreError::InvalidPath {
                path: self.path.clone(),
                reason: "设置路径必须包含文件名",
            });
        }

        // Never blindly replace a damaged/unreadable existing document. A
        // successful read of invalid settings is preserved in a sibling backup
        // just before replacement; an I/O read failure aborts the save.
        let corrupt_existing = match fs::read(&self.path) {
            Ok(bytes) => {
                if parse_settings(&bytes).is_ok() {
                    None
                } else {
                    Some(bytes)
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(io_error(&self.path, SettingsIoOperation::Read, &error));
            }
        };

        let parent = self
            .path
            .parent()
            .filter(|directory| !directory.as_os_str().is_empty())
            .map(Path::to_path_buf);
        if let Some(directory) = parent.as_deref() {
            fs::create_dir_all(directory).map_err(|error| {
                io_error(directory, SettingsIoOperation::CreateDirectory, &error)
            })?;
        }
        let directory = parent.unwrap_or_else(|| PathBuf::from("."));
        let file_name = self
            .path
            .file_name()
            .expect("validated file name above")
            .to_string_lossy();
        let temporary_path = directory.join(format!(
            ".vibecheck-settings-{}.tmp",
            Uuid::new_v4().simple()
        ));

        let write_result = (|| -> Result<(), SettingsStoreError> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary_path)
                .map_err(|error| io_error(&temporary_path, SettingsIoOperation::Write, &error))?;
            file.write_all(&encoded)
                .map_err(|error| io_error(&temporary_path, SettingsIoOperation::Write, &error))?;
            file.sync_all()
                .map_err(|error| io_error(&temporary_path, SettingsIoOperation::Sync, &error))?;
            Ok(())
        })();
        if let Err(error) = write_result {
            let _ = fs::remove_file(&temporary_path);
            return Err(error);
        }

        if let Some(original_bytes) = corrupt_existing {
            let backup_path = directory.join(format!(
                "{file_name}.corrupt-{}.bak",
                Uuid::new_v4().simple()
            ));
            let backup_result = (|| -> Result<(), SettingsStoreError> {
                let mut backup = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&backup_path)
                    .map_err(|error| {
                        io_error(&backup_path, SettingsIoOperation::BackupCorrupt, &error)
                    })?;
                backup.write_all(&original_bytes).map_err(|error| {
                    io_error(&backup_path, SettingsIoOperation::BackupCorrupt, &error)
                })?;
                backup.sync_all().map_err(|error| {
                    io_error(&backup_path, SettingsIoOperation::BackupCorrupt, &error)
                })?;
                Ok(())
            })();
            if let Err(error) = backup_result {
                let _ = fs::remove_file(&backup_path);
                let _ = fs::remove_file(&temporary_path);
                return Err(error);
            }
        }

        if let Err(error) = fs::rename(&temporary_path, &self.path) {
            let _ = fs::remove_file(&temporary_path);
            return Err(io_error(&self.path, SettingsIoOperation::Replace, &error));
        }
        Ok(())
    }
}
