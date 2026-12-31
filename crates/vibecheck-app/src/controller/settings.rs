//! GPU-independent settings state, persisted-preference controller and
//! startup auto-run policy.
//!
//! [`SettingsController`] validates input before touching the store, serializes
//! every save under one mutex and only commits the in-memory/UI value after the
//! store confirms an atomic write. A failed save therefore leaves both the
//! previous valid settings and the previously persisted file intact.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard};

use vibecheck_core::{
    AppSettings, AppSettingsValidationError, MAX_HISTORY_LIMIT, MIN_HISTORY_LIMIT, ThemePreference,
};
use vibecheck_infrastructure::{JsonSettingsStore, SettingsStoreError};

use super::history_recorder::{HistoryController, HistorySettings};

/// Readable, deliberately path-free notice for a settings load fallback.
pub const SETTINGS_LOAD_WARNING_TEXT: &str =
    "未能读取已保存的设置，已恢复为默认设置并保留原文件。之后成功保存时会先备份原文件。";

/// Synchronous persistence seam used by the settings controller.
///
/// Production uses the shared [`JsonSettingsStore`] path lock; tests substitute
/// an in-memory fake to observe saves and inject failures without touching user
/// data.
pub trait SettingsPersistence: Send + Sync + 'static {
    /// Validates and atomically saves the complete settings document.
    fn save_settings(&self, settings: &AppSettings) -> Result<(), SettingsStoreError>;
}

impl SettingsPersistence for JsonSettingsStore {
    fn save_settings(&self, settings: &AppSettings) -> Result<(), SettingsStoreError> {
        self.save(settings)
    }
}

/// Editable setting associated with a save attempt or its feedback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsField {
    /// Dark or light appearance.
    Theme,
    /// Automatic full diagnostic at the next application launch.
    AutoRunAtStartup,
    /// Automatic history persistence after a completed check.
    AutoSaveHistory,
    /// Retention count in `1..=100`.
    HistoryLimit,
}

impl SettingsField {
    /// Plain-Chinese field label used in feedback.
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Theme => "颜色主题",
            Self::AutoRunAtStartup => "启动时自动检测",
            Self::AutoSaveHistory => "自动保存检测历史",
            Self::HistoryLimit => "保存历史数量",
        }
    }

    /// Confirmation shown only after the store accepted the change.
    pub const fn success_message(self) -> &'static str {
        match self {
            Self::Theme => "外观已即时应用到整个应用并保存，重启后保持。",
            Self::AutoRunAtStartup => {
                "设置已保存，将在下次启动并完成窗口就绪后运行一次全面检查；本次不会立即启动。"
            }
            Self::AutoSaveHistory => "设置已保存并立即生效，后续完成的检查会遵守此开关。",
            Self::HistoryLimit => {
                "保存历史数量已更新并立即生效；后续自动保存历史时会按新数量修剪。"
            }
        }
    }
}

/// Result of the most recent settings edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsFeedback {
    /// No edit has been attempted since the last input change.
    Idle,
    /// The complete settings document was persisted.
    Saved {
        /// Setting that changed.
        field: SettingsField,
        /// Monotonic successful-save number in this controller.
        revision: u64,
    },
    /// The history-limit text was rejected before any store call.
    InvalidHistoryLimit {
        /// Specific, readable validation message.
        message: String,
    },
    /// The store rejected or failed to persist a valid candidate.
    SaveFailed {
        /// Setting whose candidate was not committed.
        field: SettingsField,
        /// Readable message without raw paths, parser details or OS errors.
        message: String,
    },
}

impl SettingsFeedback {
    /// Field this feedback belongs to, when applicable.
    pub const fn field(&self) -> Option<SettingsField> {
        match self {
            Self::Saved { field, .. } | Self::SaveFailed { field, .. } => Some(*field),
            Self::InvalidHistoryLimit { .. } => Some(SettingsField::HistoryLimit),
            Self::Idle => None,
        }
    }
}

/// Result of asking the controller to change one preference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsChangeOutcome {
    /// The requested value already equals the applied value; no write occurred.
    Unchanged {
        /// Current valid settings.
        settings: AppSettings,
    },
    /// Validation and the atomic store save succeeded; the value is live.
    Persisted {
        /// New complete valid settings.
        settings: AppSettings,
        /// Setting that changed.
        field: SettingsField,
    },
    /// The draft was invalid; no store call occurred and nothing changed.
    ValidationRejected {
        /// Setting that was being edited.
        field: SettingsField,
        /// Specific readable validation message.
        message: String,
    },
    /// The store failed; the previous valid settings remain active.
    SaveFailed {
        /// Setting whose candidate was not committed.
        field: SettingsField,
        /// Readable message without raw paths or OS errors.
        message: String,
        /// Last valid settings that remain active.
        settings: AppSettings,
    },
}

impl SettingsChangeOutcome {
    /// Returns the new settings only when the store accepted them.
    pub const fn persisted(&self) -> Option<&AppSettings> {
        match self {
            Self::Persisted { settings, .. } => Some(settings),
            _ => None,
        }
    }

    /// Returns the currently valid settings for either non-error outcome.
    pub const fn active_settings(&self) -> Option<&AppSettings> {
        match self {
            Self::Unchanged { settings } | Self::Persisted { settings, .. } => Some(settings),
            Self::SaveFailed { settings, .. } => Some(settings),
            Self::ValidationRejected { .. } => None,
        }
    }
}

#[derive(Clone, Debug)]
struct SettingsControllerState {
    applied: AppSettings,
    limit_draft: String,
    feedback: SettingsFeedback,
    revision: u64,
    load_warning: Option<String>,
}

struct SettingsControllerShared {
    persistence: Arc<dyn SettingsPersistence>,
    state: Mutex<SettingsControllerState>,
}

/// Cloneable controller whose clones share the store, applied state and save
/// mutex. Each edit is a read-modify-write transaction: concurrent fast edits
/// are serialized and the final in-memory value always matches the last
/// persisted document.
#[derive(Clone)]
pub struct SettingsController {
    shared: Arc<SettingsControllerShared>,
}

impl SettingsController {
    /// Builds a controller over an injected persistence seam.
    pub fn new(
        persistence: Arc<dyn SettingsPersistence>,
        initial: AppSettings,
        load_warning: Option<String>,
    ) -> Self {
        Self {
            shared: Arc::new(SettingsControllerShared {
                persistence,
                state: Mutex::new(SettingsControllerState {
                    limit_draft: initial.history_limit.to_string(),
                    applied: initial,
                    feedback: SettingsFeedback::Idle,
                    revision: 0,
                    load_warning,
                }),
            }),
        }
    }

    /// Builds a controller using a clone of the real JSON store.
    pub fn from_store(
        store: &JsonSettingsStore,
        initial: AppSettings,
        load_warning: Option<String>,
    ) -> Self {
        Self::new(Arc::new(store.clone()), initial, load_warning)
    }

    /// Last settings confirmed by the store (or the loaded startup settings).
    pub fn applied(&self) -> AppSettings {
        lock_unpoisoned(&self.shared.state).applied.clone()
    }

    /// Feedback for the most recent edit.
    pub fn feedback(&self) -> SettingsFeedback {
        lock_unpoisoned(&self.shared.state).feedback.clone()
    }

    /// Current editable history-limit text, which may be invalid while typing.
    pub fn history_limit_draft(&self) -> String {
        lock_unpoisoned(&self.shared.state).limit_draft.clone()
    }

    /// Friendly load fallback notice, until dismissed.
    pub fn load_warning(&self) -> Option<String> {
        lock_unpoisoned(&self.shared.state).load_warning.clone()
    }

    /// Number of successful saves performed by this controller.
    pub fn revision(&self) -> u64 {
        lock_unpoisoned(&self.shared.state).revision
    }

    /// Dismisses the load fallback notice. Returns whether one was present.
    pub fn dismiss_load_warning(&self) -> bool {
        let mut state = lock_unpoisoned(&self.shared.state);
        state.load_warning.take().is_some()
    }

    /// Updates only the editable history-limit draft; never calls the store.
    ///
    /// Returns whether the draft changed. Editing clears stale feedback so a
    /// previous error or success is not mistaken for the current text.
    pub fn set_history_limit_draft(&self, text: impl Into<String>) -> bool {
        let text = text.into();
        let mut state = lock_unpoisoned(&self.shared.state);
        if state.limit_draft == text {
            return false;
        }
        state.limit_draft = text;
        state.feedback = SettingsFeedback::Idle;
        true
    }

    /// Changes the appearance preference and commits it only after saving.
    pub fn change_theme(&self, theme: ThemePreference) -> SettingsChangeOutcome {
        self.update(SettingsField::Theme, |candidate| candidate.theme = theme)
    }

    /// Changes whether the next launch runs one full diagnostic.
    pub fn set_auto_run_at_startup(&self, enabled: bool) -> SettingsChangeOutcome {
        self.update(SettingsField::AutoRunAtStartup, |candidate| {
            candidate.auto_run_at_startup = enabled
        })
    }

    /// Changes whether completed snapshots are automatically persisted.
    pub fn set_auto_save_history(&self, enabled: bool) -> SettingsChangeOutcome {
        self.update(SettingsField::AutoSaveHistory, |candidate| {
            candidate.auto_save_history = enabled
        })
    }

    /// Parses and validates the current history-limit draft, then saves it.
    ///
    /// Invalid text never reaches the store and stays in the input so the user
    /// can correct it. A store failure restores the draft to the last valid
    /// applied count alongside the readable failure message.
    pub fn commit_history_limit(&self) -> SettingsChangeOutcome {
        let mut state = lock_unpoisoned(&self.shared.state);
        let parsed = match parse_history_limit(&state.limit_draft) {
            Ok(value) => value,
            Err(message) => {
                state.feedback = SettingsFeedback::InvalidHistoryLimit {
                    message: message.to_owned(),
                };
                return SettingsChangeOutcome::ValidationRejected {
                    field: SettingsField::HistoryLimit,
                    message: message.to_owned(),
                };
            }
        };
        let mut candidate = state.applied.clone();
        candidate.history_limit = parsed;
        if candidate == state.applied {
            if state.limit_draft != parsed.to_string() {
                state.limit_draft = parsed.to_string();
                state.feedback = SettingsFeedback::Idle;
            }
            return SettingsChangeOutcome::Unchanged {
                settings: candidate,
            };
        }
        self.persist_candidate(&mut state, SettingsField::HistoryLimit, candidate)
    }

    fn update<F>(&self, field: SettingsField, mutate: F) -> SettingsChangeOutcome
    where
        F: FnOnce(&mut AppSettings),
    {
        let mut state = lock_unpoisoned(&self.shared.state);
        let mut candidate = state.applied.clone();
        mutate(&mut candidate);
        if candidate == state.applied {
            return SettingsChangeOutcome::Unchanged {
                settings: candidate,
            };
        }
        self.persist_candidate(&mut state, field, candidate)
    }

    fn persist_candidate(
        &self,
        state: &mut SettingsControllerState,
        field: SettingsField,
        candidate: AppSettings,
    ) -> SettingsChangeOutcome {
        if let Err(error) = candidate.validate() {
            let message = friendly_save_error(field, &SettingsStoreError::Validation(error), false);
            state.feedback = SettingsFeedback::SaveFailed {
                field,
                message: message.clone(),
            };
            if field == SettingsField::HistoryLimit {
                state.limit_draft = state.applied.history_limit.to_string();
            }
            return SettingsChangeOutcome::SaveFailed {
                field,
                message,
                settings: state.applied.clone(),
            };
        }
        match self.shared.persistence.save_settings(&candidate) {
            Ok(()) => {
                state.applied = candidate.clone();
                state.revision = state.revision.saturating_add(1);
                state.feedback = SettingsFeedback::Saved {
                    field,
                    revision: state.revision,
                };
                if field == SettingsField::HistoryLimit {
                    state.limit_draft = candidate.history_limit.to_string();
                }
                SettingsChangeOutcome::Persisted {
                    settings: candidate,
                    field,
                }
            }
            Err(error) => {
                let message = friendly_save_error(field, &error, true);
                state.feedback = SettingsFeedback::SaveFailed {
                    field,
                    message: message.clone(),
                };
                if field == SettingsField::HistoryLimit {
                    state.limit_draft = state.applied.history_limit.to_string();
                }
                SettingsChangeOutcome::SaveFailed {
                    field,
                    message,
                    settings: state.applied.clone(),
                }
            }
        }
    }
}

fn parse_history_limit(input: &str) -> Result<usize, &'static str> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("请输入保存历史数量（1–100 的整数）。");
    }
    if !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("保存历史数量必须是 1–100 的整数，不能包含字母、符号或小数。");
    }
    match trimmed.parse::<usize>() {
        Ok(value) if (MIN_HISTORY_LIMIT..=MAX_HISTORY_LIMIT).contains(&value) => Ok(value),
        Ok(_) => Err("保存历史数量需在 1–100 之间。"),
        Err(_) => Err("保存历史数量过大，请输入 1–100 的整数。"),
    }
}

fn friendly_save_error(
    field: SettingsField,
    error: &SettingsStoreError,
    retain_suffix: bool,
) -> String {
    let reason = match error {
        SettingsStoreError::Validation(AppSettingsValidationError::UnsupportedLanguage {
            ..
        }) => "当前语言不受 VibeCheck 支持",
        SettingsStoreError::Validation(AppSettingsValidationError::HistoryLimitOutOfRange {
            ..
        }) => "历史记录数量超出 1–100 的范围",
        SettingsStoreError::InvalidPath { .. } => "本地设置文件路径无效",
        SettingsStoreError::Serialization { .. } => "设置内容无法编码",
        SettingsStoreError::Io {
            kind, operation, ..
        } => {
            use std::io::ErrorKind;
            use vibecheck_infrastructure::SettingsIoOperation;

            match (operation, kind) {
                (SettingsIoOperation::CreateDirectory, _)
                | (SettingsIoOperation::Write, _)
                | (SettingsIoOperation::Sync, _)
                | (SettingsIoOperation::Replace, _) => match kind {
                    ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
                        "无法写入本地设置文件（权限不足或文件只读）"
                    }
                    ErrorKind::StorageFull => "无法写入本地设置文件（磁盘空间不足）",
                    _ => "无法写入本地设置文件",
                },
                (SettingsIoOperation::Read, _) => match kind {
                    ErrorKind::PermissionDenied => "无法读取本地设置文件（权限不足或文件被占用）",
                    _ => "无法读取本地设置文件",
                },
                (SettingsIoOperation::BackupCorrupt, _) => "无法备份原设置文件",
            }
        }
    };
    if retain_suffix {
        format!(
            "未能保存{}：{}。已保留上次有效设置，请稍后重试。",
            field.label_zh(),
            reason
        )
    } else {
        format!(
            "未能保存{}：{}。已保留上次有效设置。",
            field.label_zh(),
            reason
        )
    }
}

/// Mirrors the live history controller after an accepted settings edit.
pub fn apply_settings_to_history(controller: Option<&HistoryController>, settings: &AppSettings) {
    if let Some(controller) = controller {
        controller.update_settings(HistorySettings::from_app_settings(settings));
    }
}

/// Decision made from the startup snapshot when the main window is (or is not
/// yet) ready.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupDecision {
    /// The window has not reached its first rendered frame yet.
    NotReady,
    /// The preference was off at launch.
    Disabled,
    /// The one permitted automatic run has already been dispatched.
    AlreadyTriggered,
    /// Start exactly one full diagnostic now.
    StartFull,
}

/// Per-launch gate for automatic diagnostics.
///
/// It is initialized from the settings loaded at startup and is deliberately
/// not rebuilt when the Settings page changes: an edit applies to the next
/// launch, never to the current session. Only the first ready notification
/// with the preference enabled can yield [`StartupDecision::StartFull`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartupPolicy {
    enabled: bool,
    triggered: bool,
}

impl StartupPolicy {
    /// Captures the startup value of `auto_run_at_startup`.
    pub fn from_settings(settings: &AppSettings) -> Self {
        Self {
            enabled: settings.auto_run_at_startup,
            triggered: false,
        }
    }

    /// Whether this launch was configured to auto-run.
    pub const fn enabled(self) -> bool {
        self.enabled
    }

    /// Whether the automatic run has already been dispatched this launch.
    pub const fn has_triggered(self) -> bool {
        self.triggered
    }

    /// Advances the gate. Calling with `window_ready = false` never consumes
    /// the run, and repeated ready notifications never produce a second run.
    pub fn decide(&mut self, window_ready: bool) -> StartupDecision {
        if !window_ready {
            return StartupDecision::NotReady;
        }
        if !self.enabled {
            return StartupDecision::Disabled;
        }
        if self.triggered {
            return StartupDecision::AlreadyTriggered;
        }
        self.triggered = true;
        StartupDecision::StartFull
    }
}

/// Result of invoking the startup hook.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartupOutcome {
    /// Window is not ready yet; nothing was invoked.
    WaitingForWindow,
    /// The launch preference was disabled; nothing was invoked.
    SkippedDisabled,
    /// The one permitted dispatch already happened; nothing was invoked.
    AlreadyHandled,
    /// The full-diagnostic start closure returned success.
    Started,
    /// Start failed or panicked; the main window remains usable.
    Failed(String),
}

impl StartupOutcome {
    /// Whether the full-diagnostic start closure was actually invoked.
    pub const fn ran(&self) -> bool {
        matches!(self, Self::Started | Self::Failed(_))
    }
}

/// Runs the pure startup policy and isolates any start failure or panic.
///
/// The GPUI shell calls this only after `open_window` completed its first draw,
/// then posts state notifications on the normal UI event loop. A start error
/// or panic is returned as a readable [`StartupOutcome::Failed`] and never
/// unwinds through the window/render setup.
pub fn run_startup_policy<F>(
    policy: &mut StartupPolicy,
    window_ready: bool,
    start: F,
) -> StartupOutcome
where
    F: FnOnce() -> Result<(), String>,
{
    match policy.decide(window_ready) {
        StartupDecision::NotReady => StartupOutcome::WaitingForWindow,
        StartupDecision::Disabled => StartupOutcome::SkippedDisabled,
        StartupDecision::AlreadyTriggered => StartupOutcome::AlreadyHandled,
        StartupDecision::StartFull => match catch_unwind(AssertUnwindSafe(start)) {
            Ok(Ok(())) => StartupOutcome::Started,
            Ok(Err(message)) => StartupOutcome::Failed(message),
            Err(_) => StartupOutcome::Failed(
                "启动时自动检测未能启动，主窗口仍可继续使用；可在总览页手动重试。".to_owned(),
            ),
        },
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Settings-page search state. Search only filters the current page and never
/// changes a preference.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SettingsPageState {
    query: String,
}

impl SettingsPageState {
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
    }

    pub fn is_filtering(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// Every whitespace-separated term must occur in at least one candidate.
    pub fn matches(&self, candidates: &[&str]) -> bool {
        let query = self.query.trim();
        if query.is_empty() {
            return true;
        }
        let haystack = candidates
            .iter()
            .map(|candidate| candidate.to_lowercase())
            .collect::<Vec<_>>()
            .join("\n");
        query
            .split_whitespace()
            .all(|term| haystack.contains(&term.to_lowercase()))
    }
}
