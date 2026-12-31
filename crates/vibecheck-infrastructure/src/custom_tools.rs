//! Atomic local JSON persistence for user-defined coding tools.
//!
//! The store is intentionally independent of the diagnostics layer: adding,
//! loading, or saving a definition never resolves or executes a command. All
//! operations on one normalized path are serialized by a process-wide lock,
//! including across store instances. Saves write a same-directory temporary
//! file, flush it, and atomically replace the target, so readers see either the
//! old complete document or the new complete document.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use uuid::Uuid;
use vibecheck_core::{CustomToolDefinition, CustomToolValidationError};

use crate::AppDataPaths;

static PATH_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();

/// Filesystem action that failed while loading or saving custom tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomToolIoOperation {
    Read,
    CreateDirectory,
    Write,
    Sync,
    Replace,
}

impl fmt::Display for CustomToolIoOperation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Read => "读取",
            Self::CreateDirectory => "创建数据目录",
            Self::Write => "写入临时文件",
            Self::Sync => "同步临时文件",
            Self::Replace => "原子替换目标文件",
        })
    }
}

/// Diagnosable failure from the custom tool store.
///
/// File contents and user-supplied text are not copied into error messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CustomToolStoreError {
    InvalidDefinition {
        /// Zero-based position in the loaded/saved list; absent for `add`.
        index: Option<usize>,
        error: CustomToolValidationError,
    },
    DuplicateId {
        index: Option<usize>,
        id: String,
    },
    /// The existing file is unreadable as a custom-tool JSON array.
    ///
    /// The store never truncates, rewrites, or deletes this file.
    CorruptFile {
        path: PathBuf,
        reason: String,
    },
    Serialization {
        reason: String,
    },
    Io {
        path: PathBuf,
        operation: CustomToolIoOperation,
        kind: io::ErrorKind,
        raw_os_error: Option<i32>,
    },
}

impl CustomToolStoreError {
    /// Returns whether this error describes a corrupt or schema-invalid file.
    pub fn is_corrupt_file(&self) -> bool {
        matches!(self, Self::CorruptFile { .. })
    }

    /// Returns the affected storage path for file-level errors.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::CorruptFile { path, .. } | Self::Io { path, .. } => Some(path),
            Self::InvalidDefinition { .. }
            | Self::DuplicateId { .. }
            | Self::Serialization { .. } => None,
        }
    }
}

impl fmt::Display for CustomToolStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDefinition {
                index: Some(index),
                error,
            } => write!(
                formatter,
                "自定义工具存储文件第 {} 项无效：{error}",
                index + 1
            ),
            Self::InvalidDefinition { index: None, error } => {
                write!(formatter, "自定义工具定义无效：{error}")
            }
            Self::DuplicateId {
                index: Some(index),
                id,
            } => write!(
                formatter,
                "自定义工具存储文件第 {} 项使用了重复标识 {id}。",
                index + 1
            ),
            Self::DuplicateId { index: None, id } => {
                write!(formatter, "自定义工具定义中存在重复标识 {id}。")
            }
            Self::CorruptFile { path, reason } => write!(
                formatter,
                "自定义工具存储文件已损坏或格式无效（{}）：{reason}；已保留原文件，未静默清空。",
                path.display()
            ),
            Self::Serialization { reason } => {
                write!(formatter, "无法序列化自定义工具存储内容：{reason}")
            }
            Self::Io {
                path,
                operation,
                kind,
                raw_os_error,
            } => {
                write!(
                    formatter,
                    "自定义工具存储文件{}失败（{}，{}",
                    operation,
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

impl std::error::Error for CustomToolStoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidDefinition { error, .. } => Some(error),
            _ => None,
        }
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

fn io_error(
    path: &Path,
    operation: CustomToolIoOperation,
    error: &io::Error,
) -> CustomToolStoreError {
    CustomToolStoreError::Io {
        path: path.to_path_buf(),
        operation,
        kind: error.kind(),
        raw_os_error: error.raw_os_error(),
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

/// Thread-safe atomic JSON store for [`AppDataPaths::custom_tools_path`].
///
/// Clones and independent instances pointing at the same normalized path share
/// one lock inside this process. Cross-process writers are not coordinated;
/// each write is still atomic replacement rather than an in-place update.
#[derive(Clone, Debug)]
pub struct JsonCustomToolStore {
    path: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl JsonCustomToolStore {
    /// Creates a store for the exact custom-tools path in application data paths.
    pub fn from_paths(paths: &AppDataPaths) -> Self {
        Self::new(paths.custom_tools_path.clone())
    }

    /// Creates a store for an explicit path. The parent directory is created
    /// lazily on save, never by construction or by a missing-file load.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let lock = lock_for_path(&path);
        Self { path, lock }
    }

    /// Returns the exact JSON file path used by this store.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Loads all definitions in persisted order.
    ///
    /// A missing file is a true first run and returns an empty vector. Invalid
    /// UTF-8, invalid JSON, invalid definitions, or duplicate identifiers return
    /// an error and leave the file completely untouched for diagnosis/recovery.
    pub fn load(&self) -> Result<Vec<CustomToolDefinition>, CustomToolStoreError> {
        let _guard = lock_unpoisoned(&self.lock);
        self.load_unlocked()
    }

    /// Validates and atomically writes the complete definition list.
    ///
    /// The JSON document is a UTF-8 pretty-printed array with a trailing
    /// newline. Data is first written and synced in a unique same-directory
    /// temporary file and then replaces the target via `rename` (which uses
    /// atomic replacement on Windows). On any failure the original target is
    /// left unchanged and the temporary file is removed.
    pub fn save(&self, definitions: &[CustomToolDefinition]) -> Result<(), CustomToolStoreError> {
        let _guard = lock_unpoisoned(&self.lock);
        // A full save is an explicit replacement, but it still must not
        // silently overwrite a damaged document. `load_unlocked` treats a
        // missing file as empty and validates any existing document first.
        self.load_unlocked()?;
        self.save_unlocked(definitions)
    }

    /// Validates a new definition, appends it to the persisted list, and saves.
    ///
    /// Read-modify-write happens under one lock, so concurrent `add` calls do
    /// not lose one another's definitions. This method has no runner/resolver
    /// dependency and never starts a process.
    pub fn add(
        &self,
        name: impl Into<String>,
        command: impl Into<String>,
        version_arguments: impl Into<String>,
    ) -> Result<CustomToolDefinition, CustomToolStoreError> {
        let definition = CustomToolDefinition::new(name, command, version_arguments)
            .map_err(|error| CustomToolStoreError::InvalidDefinition { index: None, error })?;
        let _guard = lock_unpoisoned(&self.lock);
        let mut definitions = self.load_unlocked()?;
        if definitions
            .iter()
            .any(|existing| existing.id == definition.id)
        {
            return Err(CustomToolStoreError::DuplicateId {
                index: Some(definitions.len()),
                id: definition.id,
            });
        }
        definitions.push(definition.clone());
        self.save_unlocked(&definitions)?;
        Ok(definition)
    }

    fn load_unlocked(&self) -> Result<Vec<CustomToolDefinition>, CustomToolStoreError> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(io_error(&self.path, CustomToolIoOperation::Read, &error));
            }
        };

        let definitions =
            serde_json::from_slice::<Vec<CustomToolDefinition>>(&bytes).map_err(|error| {
                CustomToolStoreError::CorruptFile {
                    path: self.path.clone(),
                    reason: format!("JSON 数组解析失败：{error}"),
                }
            })?;
        validate_definitions(&definitions)?;
        Ok(definitions)
    }

    fn save_unlocked(
        &self,
        definitions: &[CustomToolDefinition],
    ) -> Result<(), CustomToolStoreError> {
        validate_definitions(definitions)?;

        let mut encoded = serde_json::to_vec_pretty(definitions).map_err(|error| {
            CustomToolStoreError::Serialization {
                reason: error.to_string(),
            }
        })?;
        encoded.push(b'\n');

        let parent = self
            .path
            .parent()
            .filter(|directory| !directory.as_os_str().is_empty())
            .map(Path::to_path_buf);
        if let Some(directory) = parent.as_deref() {
            fs::create_dir_all(directory).map_err(|error| {
                io_error(directory, CustomToolIoOperation::CreateDirectory, &error)
            })?;
        }
        if self.path.file_name().is_none_or(|name| name.is_empty()) {
            return Err(CustomToolStoreError::Io {
                path: self.path.clone(),
                operation: CustomToolIoOperation::Write,
                kind: io::ErrorKind::InvalidInput,
                raw_os_error: None,
            });
        }

        let directory = parent.unwrap_or_else(|| PathBuf::from("."));
        let temporary_path = directory.join(format!(
            ".vibecheck-custom-tools-{}.tmp",
            Uuid::new_v4().simple()
        ));

        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)
            .map_err(|error| io_error(&temporary_path, CustomToolIoOperation::Write, &error))?;

        let write_result = file
            .write_all(&encoded)
            .map_err(|error| io_error(&temporary_path, CustomToolIoOperation::Write, &error))
            .and_then(|()| {
                file.sync_all()
                    .map_err(|error| io_error(&temporary_path, CustomToolIoOperation::Sync, &error))
            });
        drop(file);
        if let Err(error) = write_result {
            let _ = fs::remove_file(&temporary_path);
            return Err(error);
        }

        if let Err(error) = fs::rename(&temporary_path, &self.path) {
            let _ = fs::remove_file(&temporary_path);
            return Err(io_error(&self.path, CustomToolIoOperation::Replace, &error));
        }
        Ok(())
    }
}

fn validate_definitions(definitions: &[CustomToolDefinition]) -> Result<(), CustomToolStoreError> {
    let mut identifiers = HashSet::new();
    for (index, definition) in definitions.iter().enumerate() {
        definition
            .validate()
            .map_err(|error| CustomToolStoreError::InvalidDefinition {
                index: Some(index),
                error,
            })?;
        if !identifiers.insert(definition.id.as_str()) {
            return Err(CustomToolStoreError::DuplicateId {
                index: Some(index),
                id: definition.id.clone(),
            });
        }
    }
    Ok(())
}
