//! Auto-save history recorder and background history worker controller.
//!
//! [`HistoryRecorder`] is the pure decision layer: it enforces the
//! `auto_save_history` switch, records each snapshot id at most once and passes
//! the clamped retention limit to the sink. [`HistoryController`] runs SQLite
//! reads/writes on named worker threads and reports results through an
//! `async_channel` consumed by the GPUI event loop. The UI thread never opens a
//! database connection.

use std::collections::BTreeSet;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use async_channel::{Receiver, Sender};
use vibecheck_core::{
    AppSettings, DiagnosticSnapshot, HistoryEntry, MAX_HISTORY_LIMIT, MIN_HISTORY_LIMIT,
};
use vibecheck_infrastructure::{HistoryStoreError, SqliteHistoryStore};

use super::dashboard::RECENT_HISTORY_LIMIT;

/// The two settings that govern automatic history persistence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistorySettings {
    /// Whether completed snapshots are persisted automatically.
    pub auto_save: bool,
    /// Number of snapshots to retain, always clamped to `1..=100`.
    pub limit: usize,
}

impl HistorySettings {
    /// Creates settings with a defensive clamp into the documented range.
    pub fn new(auto_save: bool, limit: usize) -> Self {
        Self {
            auto_save,
            limit: limit.clamp(MIN_HISTORY_LIMIT, MAX_HISTORY_LIMIT),
        }
    }

    /// Reads the auto-save switch and retention limit from persisted settings.
    pub fn from_app_settings(settings: &AppSettings) -> Self {
        Self::new(settings.auto_save_history, settings.history_limit)
    }
}

/// Synchronous persistence seam used by the recorder and its workers.
///
/// The production implementation delegates to [`SqliteHistoryStore`]; tests
/// substitute deterministic fakes to observe calls, limits and failures.
pub trait HistorySink: Send + Sync + 'static {
    /// Saves one snapshot with the supplied retention limit.
    fn save_snapshot(
        &self,
        snapshot: &DiagnosticSnapshot,
        retention_limit: usize,
    ) -> Result<i64, HistoryStoreError>;

    /// Returns the newest summaries first.
    fn recent_entries(&self, limit: usize) -> Result<Vec<HistoryEntry>, HistoryStoreError>;

    /// Loads one complete snapshot by history row id.
    fn load_snapshot(&self, id: i64) -> Result<Option<DiagnosticSnapshot>, HistoryStoreError>;
}

impl HistorySink for SqliteHistoryStore {
    fn save_snapshot(
        &self,
        snapshot: &DiagnosticSnapshot,
        retention_limit: usize,
    ) -> Result<i64, HistoryStoreError> {
        self.save(snapshot, retention_limit)
    }

    fn recent_entries(&self, limit: usize) -> Result<Vec<HistoryEntry>, HistoryStoreError> {
        self.recent(limit)
    }

    fn load_snapshot(&self, id: i64) -> Result<Option<DiagnosticSnapshot>, HistoryStoreError> {
        self.get_snapshot(id)
    }
}

/// Result of a synchronous recorder attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordOutcome {
    /// The snapshot was written and received this history row id.
    Saved {
        /// New history row id.
        history_id: i64,
    },
    /// The same snapshot id was already accepted; no write was attempted.
    Duplicate,
    /// `auto_save_history` is off; no write was attempted.
    Disabled,
    /// The sink rejected the save with a readable message.
    Failed {
        /// Human-readable failure description.
        message: String,
    },
}

/// Synchronous auto-save decision state.
///
/// Snapshot ids are remembered when a save is *accepted*, so repeated
/// notifications (even while the first worker is still writing) never create a
/// second row. A failed attempt keeps the id reserved to guarantee at-most-once
/// attempts; callers that want a retry can release it explicitly with
/// [`Self::forget_reservation`].
#[derive(Clone, Debug)]
pub struct HistoryRecorder {
    settings: HistorySettings,
    seen_snapshot_ids: BTreeSet<String>,
}

impl HistoryRecorder {
    /// Creates a recorder with the supplied settings.
    pub fn new(settings: HistorySettings) -> Self {
        Self {
            settings,
            seen_snapshot_ids: BTreeSet::new(),
        }
    }

    /// Current settings.
    pub fn settings(&self) -> HistorySettings {
        self.settings
    }

    /// Replaces the settings; already recorded ids remain deduplicated.
    pub fn update_settings(&mut self, settings: HistorySettings) {
        self.settings = settings;
    }

    /// Reserves a snapshot id for saving when auto-save is on and the id is new.
    pub fn prepare(
        &mut self,
        snapshot: &DiagnosticSnapshot,
    ) -> Option<(DiagnosticSnapshot, HistorySettings)> {
        if !self.settings.auto_save {
            return None;
        }
        if !self.seen_snapshot_ids.insert(snapshot.id.clone()) {
            return None;
        }
        Some((snapshot.clone(), self.settings))
    }

    /// Releases a reservation when the background worker could not be started.
    pub fn forget_reservation(&mut self, snapshot_id: &str) -> bool {
        self.seen_snapshot_ids.remove(snapshot_id)
    }

    /// Number of snapshot ids accepted so far (for diagnostics and tests).
    pub fn accepted_count(&self) -> usize {
        self.seen_snapshot_ids.len()
    }

    /// Runs the complete synchronous record decision against a sink.
    pub fn record_now(
        &mut self,
        snapshot: &DiagnosticSnapshot,
        sink: &dyn HistorySink,
    ) -> RecordOutcome {
        if !self.settings.auto_save {
            return RecordOutcome::Disabled;
        }
        let Some((prepared, settings)) = self.prepare(snapshot) else {
            return RecordOutcome::Duplicate;
        };
        match sink.save_snapshot(&prepared, settings.limit) {
            Ok(history_id) => RecordOutcome::Saved { history_id },
            Err(error) => RecordOutcome::Failed {
                message: error.to_string(),
            },
        }
    }
}

/// Synchronous result of asking the controller to record a snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordStart {
    /// A save worker was started; terminal status arrives as events.
    Started,
    /// Auto-save is switched off.
    Disabled,
    /// This snapshot id was already accepted.
    Duplicate,
    /// The background thread could not be created.
    SpawnFailed(String),
}

impl RecordStart {
    /// Whether a worker was actually spawned.
    pub fn started(&self) -> bool {
        matches!(self, Self::Started)
    }
}

/// Synchronous failure to start a read/write worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryStartError {
    /// The operating system refused to spawn the worker thread.
    SpawnFailed(String),
}

impl fmt::Display for HistoryStartError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SpawnFailed(error) => write!(
                formatter,
                "无法启动历史记录后台任务：{error}。当前显示的内容保持不变，请稍后重试。"
            ),
        }
    }
}

impl std::error::Error for HistoryStartError {}

/// Events sent from history workers to the UI event loop.
#[derive(Clone, Debug, PartialEq)]
pub enum HistoryEvent {
    /// Newest-first recent summaries loaded; includes the newest snapshot for
    /// the optional session restore on startup.
    RecentLoaded {
        /// Monotonic sequence assigned when the response was produced.
        seq: u64,
        /// Newest-first summaries (at most [`RECENT_HISTORY_LIMIT`]).
        entries: Vec<HistoryEntry>,
        /// Complete newest snapshot when it could be decoded.
        latest_snapshot: Option<DiagnosticSnapshot>,
    },
    /// Reading recent summaries failed.
    RecentFailed {
        /// Monotonic sequence assigned when the response was produced.
        seq: u64,
        /// Readable failure description.
        message: String,
    },
    /// One snapshot was persisted.
    Saved {
        /// Diagnostic snapshot id that was saved.
        snapshot_id: String,
        /// New history row id.
        history_id: i64,
    },
    /// Persisting one snapshot failed; the in-memory snapshot is untouched.
    SaveFailed {
        /// Diagnostic snapshot id that could not be saved.
        snapshot_id: String,
        /// Readable failure description.
        message: String,
    },
    /// A complete history snapshot was read; `None` means the row was pruned
    /// or never existed.
    SnapshotLoaded {
        /// Requested history row id.
        id: i64,
        /// Decoded snapshot, if the row still exists.
        snapshot: Option<DiagnosticSnapshot>,
    },
    /// Reading a complete history snapshot failed (corrupt row or I/O error).
    SnapshotFailed {
        /// Requested history row id.
        id: i64,
        /// Readable failure description.
        message: String,
    },
}

struct HistoryShared {
    sink: Arc<dyn HistorySink>,
    recorder: Mutex<HistoryRecorder>,
    sender: Sender<HistoryEvent>,
    next_seq: AtomicU64,
}

/// Cloneable background history controller. Clones share the recorder state
/// (so idempotency survives clones) and the event channel.
#[derive(Clone)]
pub struct HistoryController {
    shared: Arc<HistoryShared>,
}

impl HistoryController {
    /// Creates a controller over an injected sink and the receiver the UI event
    /// loop must consume.
    pub fn new(
        sink: Arc<dyn HistorySink>,
        settings: HistorySettings,
    ) -> (Self, Receiver<HistoryEvent>) {
        let (sender, receiver) = async_channel::unbounded();
        let shared = Arc::new(HistoryShared {
            sink,
            recorder: Mutex::new(HistoryRecorder::new(settings)),
            sender,
            next_seq: AtomicU64::new(1),
        });
        (Self { shared }, receiver)
    }

    /// Creates a controller backed by the SQLite history store.
    pub fn from_store(
        store: &SqliteHistoryStore,
        settings: HistorySettings,
    ) -> (Self, Receiver<HistoryEvent>) {
        let sink: Arc<dyn HistorySink> = Arc::new(store.clone());
        Self::new(sink, settings)
    }

    /// Applies updated settings; takes effect for the next completed snapshot.
    pub fn update_settings(&self, settings: HistorySettings) {
        lock_unpoisoned(&self.shared.recorder).update_settings(settings);
    }

    /// Current recorder settings.
    pub fn settings(&self) -> HistorySettings {
        lock_unpoisoned(&self.shared.recorder).settings()
    }

    /// Accepts a completed snapshot for automatic saving.
    ///
    /// Returns immediately; the SQLite write and the follow-up recent-list
    /// refresh happen on a named worker thread. Disabled, duplicate and
    /// rejected starts are reported synchronously.
    pub fn record_completed(&self, snapshot: DiagnosticSnapshot) -> RecordStart {
        let prepared = {
            let mut recorder = lock_unpoisoned(&self.shared.recorder);
            let prepared = recorder.prepare(&snapshot);
            prepared
        };
        let Some((prepared, settings)) = prepared else {
            let auto_save = lock_unpoisoned(&self.shared.recorder).settings().auto_save;
            return if auto_save {
                RecordStart::Duplicate
            } else {
                RecordStart::Disabled
            };
        };
        let snapshot_id = prepared.id.clone();
        let shared = Arc::clone(&self.shared);
        let spawn_result = thread::Builder::new()
            .name("vibecheck-history-save".to_owned())
            .spawn(move || run_save_worker(shared, prepared, settings));
        match spawn_result {
            Ok(_handle) => RecordStart::Started,
            Err(error) => {
                lock_unpoisoned(&self.shared.recorder).forget_reservation(&snapshot_id);
                RecordStart::SpawnFailed(error.to_string())
            }
        }
    }

    /// Starts a background read of the newest summaries and newest snapshot.
    pub fn refresh_recent(&self) -> Result<(), HistoryStartError> {
        let shared = Arc::clone(&self.shared);
        thread::Builder::new()
            .name("vibecheck-history-recent".to_owned())
            .spawn(move || run_recent_worker(shared))
            .map(|_handle| ())
            .map_err(|error| HistoryStartError::SpawnFailed(error.to_string()))
    }

    /// Starts a background read of one complete history snapshot.
    pub fn load_snapshot(&self, id: i64) -> Result<(), HistoryStartError> {
        let shared = Arc::clone(&self.shared);
        thread::Builder::new()
            .name(format!("vibecheck-history-snapshot-{id}"))
            .spawn(move || run_snapshot_worker(shared, id))
            .map(|_handle| ())
            .map_err(|error| HistoryStartError::SpawnFailed(error.to_string()))
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn run_save_worker(
    shared: Arc<HistoryShared>,
    snapshot: DiagnosticSnapshot,
    settings: HistorySettings,
) {
    let snapshot_id = snapshot.id.clone();
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        shared.sink.save_snapshot(&snapshot, settings.limit)
    }));
    match outcome {
        Ok(Ok(history_id)) => {
            let _ = shared.sender.try_send(HistoryEvent::Saved {
                snapshot_id,
                history_id,
            });
            run_recent_worker(shared);
        }
        Ok(Err(error)) => {
            let _ = shared.sender.try_send(HistoryEvent::SaveFailed {
                snapshot_id,
                message: error.to_string(),
            });
        }
        Err(_) => {
            let _ = shared.sender.try_send(HistoryEvent::SaveFailed {
                snapshot_id,
                message: "保存历史记录时发生内部异常，当前检查结果仍保留在本次会话中。".to_owned(),
            });
        }
    }
}

fn load_recent_payload(
    shared: &HistoryShared,
) -> Result<(Vec<HistoryEntry>, Option<DiagnosticSnapshot>), HistoryStoreError> {
    let entries = shared.sink.recent_entries(RECENT_HISTORY_LIMIT)?;
    // The newest snapshot is loaded for the optional session restore and the
    // Windows version display. A corrupt row must not hide the summary list, so
    // a decode failure simply omits the restore payload; selecting that row in
    // Reports still surfaces the dedicated readable error.
    let latest_snapshot = entries
        .first()
        .and_then(|entry| shared.sink.load_snapshot(entry.id).ok().flatten());
    Ok((entries, latest_snapshot))
}

fn run_recent_worker(shared: Arc<HistoryShared>) {
    let outcome = catch_unwind(AssertUnwindSafe(|| load_recent_payload(shared.as_ref())));
    let seq = shared.next_seq.fetch_add(1, Ordering::SeqCst);
    let event = match outcome {
        Ok(Ok((entries, latest_snapshot))) => HistoryEvent::RecentLoaded {
            seq,
            entries,
            latest_snapshot,
        },
        Ok(Err(error)) => HistoryEvent::RecentFailed {
            seq,
            message: error.to_string(),
        },
        Err(_) => HistoryEvent::RecentFailed {
            seq,
            message: "读取最近历史记录时发生内部异常，最近记录暂不可用。".to_owned(),
        },
    };
    let _ = shared.sender.try_send(event);
}

fn run_snapshot_worker(shared: Arc<HistoryShared>, id: i64) {
    let outcome = catch_unwind(AssertUnwindSafe(|| shared.sink.load_snapshot(id)));
    let event = match outcome {
        Ok(Ok(snapshot)) => HistoryEvent::SnapshotLoaded { id, snapshot },
        Ok(Err(error)) => HistoryEvent::SnapshotFailed {
            id,
            message: error.to_string(),
        },
        Err(_) => HistoryEvent::SnapshotFailed {
            id,
            message: "读取历史快照时发生内部异常，请重试；当前预览保持不变。".to_owned(),
        },
    };
    let _ = shared.sender.try_send(event);
}
