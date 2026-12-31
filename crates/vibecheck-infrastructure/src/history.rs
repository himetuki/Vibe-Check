//! SQLite-backed local diagnostic history.
//!
//! One store owns one SQLite connection protected by a mutex. Clones share
//! that connection; independently opened stores use their own connections and
//! coordinate through SQLite's WAL log, `BEGIN IMMEDIATE` transactions, and a
//! busy timeout. Every save inserts the complete serialized snapshot and
//! prunes older rows in the same transaction.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use vibecheck_core::{DiagnosticSnapshot, HistoryEntry, MAX_HISTORY_LIMIT, MIN_HISTORY_LIMIT};

use crate::AppDataPaths;
use crate::reports::redact_snapshot;

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

const CREATE_TABLE_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS diagnostic_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    saved_at TEXT NOT NULL,
    scope TEXT NOT NULL,
    issue_count INTEGER NOT NULL,
    snapshot_json TEXT NOT NULL
);
"#;

const CREATE_INDEX_SQL: &str = r#"
CREATE INDEX IF NOT EXISTS idx_diagnostic_history_saved_at_id
    ON diagnostic_history(saved_at DESC, id DESC);
"#;

/// Diagnosable failure from the SQLite diagnostic history store.
#[derive(Debug)]
pub enum HistoryStoreError {
    /// A query, retention, or prune limit is outside `1..=100`.
    InvalidLimit {
        /// The operation whose limit was rejected.
        operation: &'static str,
        /// Rejected value.
        value: usize,
        /// Inclusive minimum.
        min: usize,
        /// Inclusive maximum.
        max: usize,
    },
    /// The supplied database path cannot name a database file.
    InvalidPath {
        /// Rejected path.
        path: PathBuf,
        /// Human-readable reason.
        reason: &'static str,
    },
    /// Filesystem setup for the database failed.
    Io {
        /// Affected path.
        path: PathBuf,
        /// The operation that failed.
        operation: &'static str,
        /// Underlying OS error.
        source: io::Error,
    },
    /// SQLite rejected an operation, including corrupt database files.
    Sqlite {
        /// Database path.
        path: PathBuf,
        /// The operation that failed.
        operation: &'static str,
        /// Underlying SQLite error.
        source: rusqlite::Error,
    },
    /// An existing `diagnostic_history` table is missing required columns or
    /// constraints, or was not created with the required auto-increment key.
    IncompatibleSchema {
        /// Database path.
        path: PathBuf,
        /// Concrete schema mismatch.
        detail: String,
    },
    /// A snapshot could not be represented as JSON.
    Serialization {
        /// Serializer diagnostic.
        reason: String,
    },
    /// A snapshot cannot be stored with the required integer summary fields.
    InvalidSnapshot {
        /// Why the snapshot was rejected.
        reason: String,
    },
    /// Stored snapshot JSON is no longer decodable as `DiagnosticSnapshot`.
    CorruptSnapshot {
        /// History row identifier.
        id: i64,
        /// Decoder diagnostic (does not contain the stored payload).
        reason: String,
    },
    /// A summary row contains a value that cannot be represented publicly.
    CorruptRow {
        /// History row identifier, when it could be read.
        id: Option<i64>,
        /// Why the row was rejected.
        reason: String,
    },
}

impl HistoryStoreError {
    /// Returns the affected database path for storage-level errors.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::InvalidPath { path, .. }
            | Self::Io { path, .. }
            | Self::Sqlite { path, .. }
            | Self::IncompatibleSchema { path, .. } => Some(path),
            Self::InvalidLimit { .. }
            | Self::Serialization { .. }
            | Self::InvalidSnapshot { .. }
            | Self::CorruptSnapshot { .. }
            | Self::CorruptRow { .. } => None,
        }
    }
}

impl fmt::Display for HistoryStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimit {
                operation,
                value,
                min,
                max,
            } => write!(
                formatter,
                "{operation}数量 {value} 超出允许范围 {min}–{max}。"
            ),
            Self::InvalidPath { path, reason } => {
                write!(
                    formatter,
                    "历史数据库路径无效（{}）：{reason}。",
                    path.display()
                )
            }
            Self::Io {
                path,
                operation,
                source,
            } => write!(
                formatter,
                "历史数据库{operation}失败（{}）：{source}",
                path.display()
            ),
            Self::Sqlite {
                path,
                operation,
                source,
            } => write!(
                formatter,
                "历史数据库{operation}失败（{}）：{source}",
                path.display()
            ),
            Self::IncompatibleSchema { path, detail } => write!(
                formatter,
                "历史数据库结构不兼容（{}）：{detail}",
                path.display()
            ),
            Self::Serialization { reason } => {
                write!(formatter, "无法序列化检测历史快照：{reason}")
            }
            Self::InvalidSnapshot { reason } => {
                write!(formatter, "检测快照无法保存：{reason}")
            }
            Self::CorruptSnapshot { id, reason } => {
                write!(formatter, "历史记录 {id} 的快照 JSON 已损坏：{reason}")
            }
            Self::CorruptRow { id, reason } => {
                if let Some(id) = id {
                    write!(formatter, "历史记录 {id} 的摘要数据无效：{reason}")
                } else {
                    write!(formatter, "历史记录摘要数据无效：{reason}")
                }
            }
        }
    }
}

impl std::error::Error for HistoryStoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Sqlite { source, .. } => Some(source),
            _ => None,
        }
    }
}

fn validate_limit(limit: usize, operation: &'static str) -> Result<(), HistoryStoreError> {
    if (MIN_HISTORY_LIMIT..=MAX_HISTORY_LIMIT).contains(&limit) {
        Ok(())
    } else {
        Err(HistoryStoreError::InvalidLimit {
            operation,
            value: limit,
            min: MIN_HISTORY_LIMIT,
            max: MAX_HISTORY_LIMIT,
        })
    }
}

fn sqlite_error(
    path: &Path,
    operation: &'static str,
    source: rusqlite::Error,
) -> HistoryStoreError {
    HistoryStoreError::Sqlite {
        path: path.to_path_buf(),
        operation,
        source,
    }
}

fn io_error(path: &Path, operation: &'static str, source: io::Error) -> HistoryStoreError {
    HistoryStoreError::Io {
        path: path.to_path_buf(),
        operation,
        source,
    }
}

fn lock_connection(connection: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    connection
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug)]
struct ColumnInfo {
    declared_type: String,
    not_null: bool,
    primary_key_order: i64,
}

fn validate_schema(transaction: &Transaction<'_>, path: &Path) -> Result<(), HistoryStoreError> {
    let columns = {
        let mut statement = transaction
            .prepare("PRAGMA table_info(diagnostic_history)")
            .map_err(|error| sqlite_error(path, "读取表结构", error))?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(5)?,
                ))
            })
            .map_err(|error| sqlite_error(path, "读取表结构", error))?;
        let mut columns = BTreeMap::new();
        for row in rows {
            let (name, declared_type, not_null, primary_key_order) =
                row.map_err(|error| sqlite_error(path, "读取表结构", error))?;
            columns.insert(
                name,
                ColumnInfo {
                    declared_type,
                    not_null: not_null != 0,
                    primary_key_order,
                },
            );
        }
        columns
    };

    let expected = [
        ("id", "INTEGER", false, true),
        ("saved_at", "TEXT", true, false),
        ("scope", "TEXT", true, false),
        ("issue_count", "INTEGER", true, false),
        ("snapshot_json", "TEXT", true, false),
    ];
    for (name, expected_type, requires_not_null, requires_primary_key) in expected {
        let Some(column) = columns.get(name) else {
            return Err(HistoryStoreError::IncompatibleSchema {
                path: path.to_path_buf(),
                detail: format!("diagnostic_history 缺少必需列 `{name}`。"),
            });
        };
        let actual_type = column.declared_type.trim().to_ascii_uppercase();
        if actual_type != expected_type {
            return Err(HistoryStoreError::IncompatibleSchema {
                path: path.to_path_buf(),
                detail: format!(
                    "diagnostic_history 列 `{name}` 的类型为 `{}`，期望 `{expected_type}`。",
                    column.declared_type
                ),
            });
        }
        if requires_not_null && !column.not_null {
            return Err(HistoryStoreError::IncompatibleSchema {
                path: path.to_path_buf(),
                detail: format!("diagnostic_history 列 `{name}` 必须为 NOT NULL。"),
            });
        }
        if requires_primary_key && column.primary_key_order != 1 {
            return Err(HistoryStoreError::IncompatibleSchema {
                path: path.to_path_buf(),
                detail: "diagnostic_history 的 `id` 列必须是 INTEGER PRIMARY KEY。".to_owned(),
            });
        }
        if !requires_primary_key && column.primary_key_order != 0 {
            return Err(HistoryStoreError::IncompatibleSchema {
                path: path.to_path_buf(),
                detail: format!("diagnostic_history 列 `{name}` 不能是主键。"),
            });
        }
    }

    let table_sql: String = transaction
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'diagnostic_history'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| sqlite_error(path, "读取表定义", error))?;
    if !table_sql.to_ascii_uppercase().contains("AUTOINCREMENT") {
        return Err(HistoryStoreError::IncompatibleSchema {
            path: path.to_path_buf(),
            detail: "diagnostic_history 的 `id` 列必须使用 INTEGER PRIMARY KEY AUTOINCREMENT。"
                .to_owned(),
        });
    }
    Ok(())
}

/// Thread-safe, SQLite-backed diagnostic history store.
#[derive(Clone)]
pub struct SqliteHistoryStore {
    path: PathBuf,
    connection: Arc<Mutex<Connection>>,
}

impl fmt::Debug for SqliteHistoryStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SqliteHistoryStore")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl SqliteHistoryStore {
    /// Opens an explicit database file, creating its parent directories,
    /// database, table, and index as needed.
    ///
    /// The connection uses a five-second busy timeout, WAL journaling, normal
    /// synchronous durability, and foreign-key enforcement. Initialization is
    /// idempotent and refuses to operate on an incompatible existing table.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, HistoryStoreError> {
        let path = path.into();
        if path.as_os_str().is_empty() || path.file_name().is_none_or(|name| name.is_empty()) {
            return Err(HistoryStoreError::InvalidPath {
                path,
                reason: "数据库路径必须包含文件名",
            });
        }

        let parent = path
            .parent()
            .filter(|directory| !directory.as_os_str().is_empty());
        if let Some(directory) = parent {
            fs::create_dir_all(directory)
                .map_err(|error| io_error(directory, "创建数据目录", error))?;
        }

        let mut connection =
            Connection::open(&path).map_err(|error| sqlite_error(&path, "打开", error))?;
        Self::initialize_connection(&mut connection, &path)?;
        Ok(Self {
            path,
            connection: Arc::new(Mutex::new(connection)),
        })
    }

    /// Alias for [`Self::open`].
    pub fn new(path: impl Into<PathBuf>) -> Result<Self, HistoryStoreError> {
        Self::open(path)
    }

    /// Opens the database file named by application data paths.
    pub fn from_paths(paths: &AppDataPaths) -> Result<Self, HistoryStoreError> {
        Self::open(paths.database_path.clone())
    }

    /// Returns the exact database path used by this store.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Re-runs connection setup and idempotent schema initialization.
    pub fn initialize(&self) -> Result<(), HistoryStoreError> {
        let mut connection = lock_connection(&self.connection);
        Self::initialize_connection(&mut connection, &self.path)
    }

    fn initialize_connection(
        connection: &mut Connection,
        path: &Path,
    ) -> Result<(), HistoryStoreError> {
        connection
            .busy_timeout(BUSY_TIMEOUT)
            .map_err(|error| sqlite_error(path, "配置忙等待超时", error))?;
        let _journal_mode: String = connection
            .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
            .map_err(|error| sqlite_error(path, "启用 WAL 日志", error))?;
        connection
            .execute_batch("PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;")
            .map_err(|error| sqlite_error(path, "配置连接参数", error))?;

        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| sqlite_error(path, "开始初始化事务", error))?;
        transaction
            .execute_batch(CREATE_TABLE_SQL)
            .map_err(|error| sqlite_error(path, "初始化历史表", error))?;
        validate_schema(&transaction, path)?;
        transaction
            .execute_batch(CREATE_INDEX_SQL)
            .map_err(|error| sqlite_error(path, "初始化历史索引", error))?;
        transaction
            .commit()
            .map_err(|error| sqlite_error(path, "提交初始化事务", error))
    }

    /// Persists one complete snapshot and retains only the newest
    /// `retention_limit` rows, in the same transaction.
    ///
    /// `retention_limit` must be in `1..=100`. The returned value is the new
    /// auto-increment history row id. `issue_count` is the sum of
    /// `issues.len()` over all results in the snapshot. Every modeled string
    /// field is passed through the same [`redact_snapshot`] pipeline used for
    /// reports before the snapshot and scope are written, so credential-shaped
    /// values are stored only as the fixed redaction placeholder. The stored
    /// snapshot is the redacted representation returned by `get_snapshot`.
    pub fn save(
        &self,
        snapshot: &DiagnosticSnapshot,
        retention_limit: usize,
    ) -> Result<i64, HistoryStoreError> {
        validate_limit(retention_limit, "保留")?;
        let redacted = redact_snapshot(snapshot);

        let issue_count = redacted
            .results
            .iter()
            .try_fold(0usize, |total, result| {
                total.checked_add(result.issues.len())
            })
            .ok_or_else(|| HistoryStoreError::InvalidSnapshot {
                reason: "问题总数超出可表示范围。".to_owned(),
            })?;
        let issue_count =
            i64::try_from(issue_count).map_err(|_| HistoryStoreError::InvalidSnapshot {
                reason: "问题总数超出 SQLite INTEGER 范围。".to_owned(),
            })?;
        if redacted
            .results
            .iter()
            .any(|result| !result.weight.is_finite() || !result.warning_credit.is_finite())
        {
            return Err(HistoryStoreError::InvalidSnapshot {
                reason: "结果权重或警告得分不是有限数值，无法保真地存为 JSON。".to_owned(),
            });
        }
        let snapshot_json =
            serde_json::to_string(&redacted).map_err(|error| HistoryStoreError::Serialization {
                reason: error.to_string(),
            })?;

        let mut connection = lock_connection(&self.connection);
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| sqlite_error(&self.path, "开始保存事务", error))?;
        // Sample time only after acquiring the SQLite write lock, so
        // independent connections order by actual serialized writes.
        let saved_at = Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true);
        transaction
            .execute(
                "INSERT INTO diagnostic_history (saved_at, scope, issue_count, snapshot_json)
                 VALUES (?1, ?2, ?3, ?4)",
                params![saved_at, &redacted.scope, issue_count, snapshot_json],
            )
            .map_err(|error| sqlite_error(&self.path, "写入历史记录", error))?;
        let id = transaction.last_insert_rowid();
        Self::prune_transaction(&transaction, retention_limit)
            .map_err(|error| sqlite_error(&self.path, "修剪历史记录", error))?;
        transaction
            .commit()
            .map_err(|error| sqlite_error(&self.path, "提交保存事务", error))?;
        Ok(id)
    }

    /// Lists the newest summaries first, ordered by `saved_at DESC, id DESC`.
    ///
    /// `limit` must be in `1..=100`. A missing/empty table returns an empty
    /// vector. `issue_count` counts issues rather than results.
    pub fn recent(&self, limit: usize) -> Result<Vec<HistoryEntry>, HistoryStoreError> {
        validate_limit(limit, "查询")?;
        let connection = lock_connection(&self.connection);
        let mut statement = connection
            .prepare(
                "SELECT id, saved_at, scope, issue_count
                 FROM diagnostic_history
                 ORDER BY saved_at DESC, id DESC
                 LIMIT ?1",
            )
            .map_err(|error| sqlite_error(&self.path, "准备最近历史查询", error))?;
        let rows = statement
            .query_map(params![limit as i64], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })
            .map_err(|error| sqlite_error(&self.path, "查询最近历史", error))?;

        let mut entries = Vec::new();
        for row in rows {
            let (id, saved_at, scope, issue_count) =
                row.map_err(|error| sqlite_error(&self.path, "读取最近历史", error))?;
            let issue_count =
                usize::try_from(issue_count).map_err(|_| HistoryStoreError::CorruptRow {
                    id: Some(id),
                    reason: "issue_count 为负数或超出范围。".to_owned(),
                })?;
            entries.push(HistoryEntry {
                id,
                saved_at,
                scope,
                issue_count,
            });
        }
        Ok(entries)
    }

    /// Loads one complete snapshot by history row id.
    ///
    /// A missing id returns `Ok(None)`. Undecodable stored JSON returns
    /// [`HistoryStoreError::CorruptSnapshot`] without panicking or discarding
    /// the row.
    pub fn get_snapshot(&self, id: i64) -> Result<Option<DiagnosticSnapshot>, HistoryStoreError> {
        let connection = lock_connection(&self.connection);
        let snapshot_json: Option<String> = connection
            .query_row(
                "SELECT snapshot_json FROM diagnostic_history WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| sqlite_error(&self.path, "读取历史快照", error))?;
        let Some(snapshot_json) = snapshot_json else {
            return Ok(None);
        };
        let snapshot = serde_json::from_str(&snapshot_json).map_err(|error| {
            HistoryStoreError::CorruptSnapshot {
                id,
                reason: error.to_string(),
            }
        })?;
        Ok(Some(snapshot))
    }

    /// Retains only the newest `retention_limit` rows and returns how many
    /// older rows were removed.
    ///
    /// `retention_limit` must be in `1..=100`. Deletion is transactional.
    pub fn prune(&self, retention_limit: usize) -> Result<usize, HistoryStoreError> {
        validate_limit(retention_limit, "清理保留")?;
        let mut connection = lock_connection(&self.connection);
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| sqlite_error(&self.path, "开始清理事务", error))?;
        let deleted = Self::prune_transaction(&transaction, retention_limit)
            .map_err(|error| sqlite_error(&self.path, "修剪历史记录", error))?;
        transaction
            .commit()
            .map_err(|error| sqlite_error(&self.path, "提交清理事务", error))?;
        Ok(deleted)
    }

    fn prune_transaction(
        transaction: &Transaction<'_>,
        retention_limit: usize,
    ) -> rusqlite::Result<usize> {
        transaction.execute(
            "DELETE FROM diagnostic_history
             WHERE id NOT IN (
                 SELECT id
                 FROM diagnostic_history
                 ORDER BY saved_at DESC, id DESC
                 LIMIT ?1
             )",
            params![retention_limit as i64],
        )
    }
}
