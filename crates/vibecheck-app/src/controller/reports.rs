//! Reports page state, report-document transitions and background export.
//!
//! The state machine stores the last [`ReportDocument`] produced by Task-11's
//! [`ReportGenerator`]. The preview, clipboard copy and every export use that
//! exact document; nothing here concatenates report text by hand or bypasses
//! redaction. Preview regeneration is a short in-memory operation triggered by
//! explicit selection changes, while file dialogs and disk writes run on a
//! named worker thread behind [`ReportExportBackend`].

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use async_channel::{Receiver, Sender};
use vibecheck_core::{
    CATEGORY_ORDER, DiagnosticCategory, DiagnosticSnapshot, ReportFormat, ReportRequest,
    ReportScope,
};
use vibecheck_infrastructure::{ReportDocument, ReportError, ReportGenerator};

use super::navigation::Route;

/// Data source currently selected on the Reports page.
#[derive(Clone, Debug, PartialEq)]
pub enum ReportSourceState {
    /// The newest in-memory diagnostic snapshot.
    Current,
    /// A history row was selected and its snapshot is being read.
    HistoryLoading {
        /// History row id.
        id: i64,
    },
    /// A history snapshot is loaded and is the preview source.
    HistoryLoaded {
        /// History row id.
        id: i64,
        /// Complete stored snapshot.
        snapshot: DiagnosticSnapshot,
    },
    /// The selected history row no longer exists (for example pruned).
    HistoryMissing {
        /// History row id.
        id: i64,
    },
    /// Reading the selected history row failed.
    HistoryFailed {
        /// History row id.
        id: i64,
        /// Readable failure message.
        message: String,
    },
}

impl Default for ReportSourceState {
    fn default() -> Self {
        Self::Current
    }
}

impl ReportSourceState {
    /// History row id when the source is a history record.
    pub fn history_id(&self) -> Option<i64> {
        match self {
            Self::Current => None,
            Self::HistoryLoading { id }
            | Self::HistoryLoaded { id, .. }
            | Self::HistoryMissing { id }
            | Self::HistoryFailed { id, .. } => Some(*id),
        }
    }
}

/// Why the preview area has no document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewStatus {
    /// No completed snapshot exists yet.
    NoSnapshot,
    /// The selected history snapshot is loading in the background.
    LoadingHistory {
        /// History row id.
        id: i64,
    },
    /// The selected history row was pruned or never existed.
    HistoryMissing {
        /// History row id.
        id: i64,
    },
    /// Reading the selected history row failed.
    HistoryFailed {
        /// History row id.
        id: i64,
        /// Readable failure message.
        message: String,
    },
    /// A custom report was requested with no category selected.
    InvalidSelection(String),
    /// Task-11's generator rejected the request or serialization failed.
    Error(String),
    /// A redacted document is available for preview/copy/export.
    Ready,
}

impl Default for PreviewStatus {
    fn default() -> Self {
        Self::NoSnapshot
    }
}

/// Result area state for the last export attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportUiState {
    /// No export has been attempted in this state.
    Idle,
    /// An export worker is choosing a destination or writing.
    Working {
        /// Format being exported.
        format: ReportFormat,
    },
    /// The document was written to this final path.
    Succeeded {
        /// Format that was written.
        format: ReportFormat,
        /// Final path including any appended extension.
        path: PathBuf,
    },
    /// The user dismissed the save dialog; nothing was written.
    Cancelled {
        /// Format the user had requested.
        format: ReportFormat,
    },
    /// The dialog or write failed.
    Failed {
        /// Format the user had requested.
        format: ReportFormat,
        /// Readable failure message.
        message: String,
    },
}

impl Default for ExportUiState {
    fn default() -> Self {
        Self::Idle
    }
}

impl ExportUiState {
    /// Whether an export worker is currently active.
    pub fn is_working(&self) -> bool {
        matches!(self, Self::Working { .. })
    }
}

/// Pure Reports state: selections, active snapshot source, the single
/// [`ReportDocument`] used for preview/copy/export, and export feedback.
#[derive(Clone, Debug, PartialEq)]
pub struct ReportsState {
    scope: ReportScope,
    format: ReportFormat,
    custom: [bool; 4],
    source: ReportSourceState,
    document: Option<ReportDocument>,
    status: PreviewStatus,
    copy_feedback: Option<ReportFormat>,
    export: ExportUiState,
}

impl Default for ReportsState {
    fn default() -> Self {
        Self {
            scope: ReportScope::Full,
            format: ReportFormat::Markdown,
            custom: [false; 4],
            source: ReportSourceState::Current,
            document: None,
            status: PreviewStatus::NoSnapshot,
            copy_feedback: None,
            export: ExportUiState::Idle,
        }
    }
}

impl ReportsState {
    /// Fresh state: full Markdown report, current snapshot source, no custom
    /// categories, no document until a snapshot is available.
    pub fn new() -> Self {
        Self::default()
    }

    /// Selected report scope.
    pub fn scope(&self) -> ReportScope {
        self.scope
    }

    /// Selected preview/output format.
    pub fn format(&self) -> ReportFormat {
        self.format
    }

    /// Whether a custom category checkbox is selected.
    pub fn custom_selected(&self, category: DiagnosticCategory) -> bool {
        CATEGORY_ORDER
            .iter()
            .position(|candidate| *candidate == category)
            .is_some_and(|index| self.custom[index])
    }

    /// Selected custom categories in canonical order.
    pub fn custom_categories(&self) -> Vec<DiagnosticCategory> {
        CATEGORY_ORDER
            .iter()
            .enumerate()
            .filter(|(index, _)| self.custom[*index])
            .map(|(_, category)| *category)
            .collect()
    }

    /// Current data source state.
    pub fn source(&self) -> &ReportSourceState {
        &self.source
    }

    /// Whether the preview reads the newest in-memory snapshot.
    pub fn is_current_source(&self) -> bool {
        matches!(self.source, ReportSourceState::Current)
    }

    /// History row id of the selected source, if any.
    pub fn source_history_id(&self) -> Option<i64> {
        self.source.history_id()
    }

    /// The single generated document shared by preview, copy and export.
    pub fn document(&self) -> Option<&ReportDocument> {
        self.document.as_ref()
    }

    /// Why the preview has (or has not) a document.
    pub fn status(&self) -> &PreviewStatus {
        &self.status
    }

    /// Whether a redacted document is ready for preview/copy/export.
    pub fn is_ready(&self) -> bool {
        matches!(self.status, PreviewStatus::Ready) && self.document.is_some()
    }

    /// Format of the last successful clipboard copy in this state, if the
    /// feedback has not been invalidated by a document change.
    pub fn copy_feedback(&self) -> Option<ReportFormat> {
        self.copy_feedback
    }

    /// State of the most recent export attempt.
    pub fn export_state(&self) -> &ExportUiState {
        &self.export
    }

    /// Whether an export worker is active.
    pub fn export_busy(&self) -> bool {
        self.export.is_working()
    }

    /// Builds the Task-11 request from the current selections.
    pub fn request(&self) -> ReportRequest {
        let mut request = ReportRequest::new(self.scope, self.format);
        if self.scope == ReportScope::Custom {
            request = request.with_custom_categories(self.custom_categories());
        }
        request
    }

    fn regenerate(&mut self, current: Option<&DiagnosticSnapshot>, generator: &ReportGenerator) {
        self.copy_feedback = None;
        // A terminal export notice refers to a document that is being replaced.
        // An in-flight export keeps its working state; its terminal event will
        // still arrive and describe exactly what was written.
        if !self.export.is_working() {
            self.export = ExportUiState::Idle;
        }
        self.document = None;
        match &self.source {
            ReportSourceState::Current => {
                if current.is_none() {
                    self.status = PreviewStatus::NoSnapshot;
                    return;
                }
            }
            ReportSourceState::HistoryLoading { id } => {
                self.status = PreviewStatus::LoadingHistory { id: *id };
                return;
            }
            ReportSourceState::HistoryMissing { id } => {
                self.status = PreviewStatus::HistoryMissing { id: *id };
                return;
            }
            ReportSourceState::HistoryFailed { id, message } => {
                self.status = PreviewStatus::HistoryFailed {
                    id: *id,
                    message: message.clone(),
                };
                return;
            }
            ReportSourceState::HistoryLoaded { .. } => {}
        }
        let snapshot = match &self.source {
            ReportSourceState::Current => current,
            ReportSourceState::HistoryLoaded { snapshot, .. } => Some(snapshot),
            _ => None,
        };
        let Some(snapshot) = snapshot else {
            self.status = PreviewStatus::NoSnapshot;
            return;
        };
        match generator.generate(snapshot, &self.request()) {
            Ok(document) => {
                self.document = Some(document);
                self.status = PreviewStatus::Ready;
            }
            Err(error) => {
                let message = error.to_string();
                self.status = if matches!(error, ReportError::EmptyCustomSelection) {
                    PreviewStatus::InvalidSelection(message)
                } else {
                    PreviewStatus::Error(message)
                };
            }
        }
    }

    /// Changes the scope and regenerates the preview.
    pub fn set_scope(
        &mut self,
        scope: ReportScope,
        current: Option<&DiagnosticSnapshot>,
        generator: &ReportGenerator,
    ) -> bool {
        if self.scope == scope {
            return false;
        }
        self.scope = scope;
        self.regenerate(current, generator);
        true
    }

    /// Changes the output format and regenerates the preview.
    pub fn set_format(
        &mut self,
        format: ReportFormat,
        current: Option<&DiagnosticSnapshot>,
        generator: &ReportGenerator,
    ) -> bool {
        if self.format == format {
            return false;
        }
        self.format = format;
        self.regenerate(current, generator);
        true
    }

    /// Selects or deselects one custom category. While a fixed scope is
    /// selected only the stored selection changes; the preview is untouched.
    pub fn set_custom_category(
        &mut self,
        category: DiagnosticCategory,
        selected: bool,
        current: Option<&DiagnosticSnapshot>,
        generator: &ReportGenerator,
    ) -> bool {
        let Some(index) = CATEGORY_ORDER
            .iter()
            .position(|candidate| *candidate == category)
        else {
            return false;
        };
        if self.custom[index] == selected {
            return false;
        }
        self.custom[index] = selected;
        if self.scope == ReportScope::Custom {
            self.regenerate(current, generator);
        }
        true
    }

    /// Switches the source back to the newest in-memory snapshot.
    pub fn select_current(
        &mut self,
        current: Option<&DiagnosticSnapshot>,
        generator: &ReportGenerator,
    ) -> bool {
        self.source = ReportSourceState::Current;
        self.regenerate(current, generator);
        true
    }

    /// Selects a history row. Returns `true` when the caller should start a
    /// background load; re-selecting the loading/loaded row is a no-op.
    pub fn select_history(&mut self, id: i64, generator: &ReportGenerator) -> bool {
        match &self.source {
            ReportSourceState::HistoryLoaded { id: loaded, .. } if *loaded == id => return false,
            ReportSourceState::HistoryLoading { id: loading } if *loading == id => return false,
            _ => {}
        }
        self.source = ReportSourceState::HistoryLoading { id };
        self.regenerate(None, generator);
        true
    }

    /// Retries a failed (or missing) history selection by moving it back to
    /// loading. Returns `true` when the caller should request a reload.
    pub fn retry_history(&mut self, id: i64, generator: &ReportGenerator) -> bool {
        if self.source_history_id() != Some(id) {
            return false;
        }
        if matches!(
            self.source,
            ReportSourceState::HistoryLoaded { .. } | ReportSourceState::HistoryLoading { .. }
        ) {
            return false;
        }
        self.source = ReportSourceState::HistoryLoading { id };
        self.regenerate(None, generator);
        true
    }

    /// Applies a background snapshot read for the currently loading history
    /// row. `snapshot == None` means the row no longer exists (pruned).
    pub fn apply_history_snapshot(
        &mut self,
        id: i64,
        snapshot: Option<DiagnosticSnapshot>,
        generator: &ReportGenerator,
    ) -> bool {
        if !matches!(&self.source, ReportSourceState::HistoryLoading { id: current } if *current == id)
        {
            return false;
        }
        match snapshot {
            Some(snapshot) => {
                self.source = ReportSourceState::HistoryLoaded { id, snapshot };
                self.regenerate(None, generator);
            }
            None => {
                self.source = ReportSourceState::HistoryMissing { id };
                self.regenerate(None, generator);
            }
        }
        true
    }

    /// Applies a background history read failure for the loading row.
    pub fn apply_history_error(
        &mut self,
        id: i64,
        message: String,
        generator: &ReportGenerator,
    ) -> bool {
        if !matches!(&self.source, ReportSourceState::HistoryLoading { id: current } if *current == id)
        {
            return false;
        }
        self.source = ReportSourceState::HistoryFailed { id, message };
        self.regenerate(None, generator);
        true
    }

    /// Regenerates the preview when the newest snapshot changed while the
    /// preview shows the current source. History previews are never replaced.
    /// Returns whether the status or document changed.
    pub fn refresh_current(
        &mut self,
        current: Option<&DiagnosticSnapshot>,
        generator: &ReportGenerator,
    ) -> bool {
        if !matches!(self.source, ReportSourceState::Current) {
            return false;
        }
        let previous_document = self.document.clone();
        let previous_status = self.status.clone();
        self.regenerate(current, generator);
        self.document != previous_document || self.status != previous_status
    }

    /// Marks the current document's content as copied to the clipboard. Only
    /// call after `write_to_clipboard` succeeded with that exact content.
    pub fn mark_copied(&mut self) -> bool {
        let Some(document) = &self.document else {
            return false;
        };
        self.copy_feedback = Some(document.format);
        true
    }

    /// Marks the start of an export attempt.
    pub fn begin_export(&mut self, format: ReportFormat) -> bool {
        if self.export.is_working() {
            return false;
        }
        self.export = ExportUiState::Working { format };
        true
    }

    /// Records that an export could not even start (for example spawn failure).
    pub fn fail_export_start(&mut self, format: ReportFormat, message: impl Into<String>) {
        self.export = ExportUiState::Failed {
            format,
            message: message.into(),
        };
    }

    /// Applies one worker export event. Events are only accepted while an
    /// export is marked as working.
    pub fn apply_export_event(&mut self, event: &ExportEvent) -> bool {
        if !self.export.is_working() {
            return false;
        }
        self.export = match event {
            ExportEvent::Completed { format, path, .. } => ExportUiState::Succeeded {
                format: *format,
                path: path.clone(),
            },
            ExportEvent::Cancelled { format, .. } => ExportUiState::Cancelled { format: *format },
            ExportEvent::Failed {
                format, message, ..
            } => ExportUiState::Failed {
                format: *format,
                message: message.clone(),
            },
        };
        true
    }
}

/// Navigation decision produced when a Dashboard/history row opens a report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryReportNavigation {
    /// Route to switch to.
    pub route: Route,
    /// History row id to keep selected.
    pub history_id: i64,
    /// Whether a background snapshot load must be started.
    pub needs_load: bool,
}

/// Plans opening one history report from the Dashboard: selects the history id
/// in Reports state and tells the caller whether to load it asynchronously.
pub fn plan_history_report_navigation(
    reports: &mut ReportsState,
    history_id: i64,
    generator: &ReportGenerator,
) -> HistoryReportNavigation {
    let needs_load = reports.select_history(history_id, generator);
    HistoryReportNavigation {
        route: Route::Reports,
        history_id,
        needs_load,
    }
}

/// Synchronous outcome of starting an export worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportRunStart {
    /// Worker generation.
    pub run_id: u64,
    /// Format being exported.
    pub format: ReportFormat,
}

/// Synchronous reasons an export was rejected before opening a dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportStartError {
    /// Another export worker is active.
    AlreadyRunning,
    /// A document that does not declare `redacted == true` was supplied.
    NotRedacted,
    /// The background worker thread could not be created.
    SpawnFailed(String),
}

impl fmt::Display for ExportStartError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning => {
                formatter.write_str("已有报告正在导出，请等待当前导出完成后再试。")
            }
            Self::NotRedacted => formatter.write_str("只能导出已脱敏的报告，本次未打开保存窗口。"),
            Self::SpawnFailed(error) => {
                write!(formatter, "无法启动报告导出任务：{error}。请稍后重试。")
            }
        }
    }
}

impl std::error::Error for ExportStartError {}

/// Events sent from the export worker to the UI event loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportEvent {
    /// The report was written to the final path.
    Completed {
        /// Worker generation.
        run_id: u64,
        /// Format that was written.
        format: ReportFormat,
        /// Final path after extension handling.
        path: PathBuf,
    },
    /// The save dialog was dismissed; nothing was written.
    Cancelled {
        /// Worker generation.
        run_id: u64,
        /// Format the user had requested.
        format: ReportFormat,
    },
    /// The dialog or file write failed.
    Failed {
        /// Worker generation.
        run_id: u64,
        /// Format the user had requested.
        format: ReportFormat,
        /// Readable failure message.
        message: String,
    },
}

/// Injectable seam over the native save dialog and file writer. Both methods
/// block and are only ever called on an export worker thread.
pub trait ReportExportBackend: Send + Sync + 'static {
    /// Opens the native save dialog with the generator's safe suggested file
    /// name. `Ok(None)` means the user cancelled.
    fn choose_destination(
        &self,
        format: ReportFormat,
        suggested_filename: &str,
    ) -> Result<Option<PathBuf>, String>;

    /// Writes the exact UTF-8 content (no BOM, no transformation) to `path`.
    fn write_content(&self, path: &Path, content: &str) -> Result<(), String>;
}

/// Writes report content as exact UTF-8 bytes without a BOM.
pub fn write_report_file(path: &Path, content: &str) -> Result<(), String> {
    std::fs::write(path, content.as_bytes())
        .map_err(|error| format!("无法写入所选文件（{}）：{error}", path.display()))
}

/// Production backend: native `rfd` save dialog plus exact UTF-8 file write.
pub struct RfdReportExporter;

impl ReportExportBackend for RfdReportExporter {
    fn choose_destination(
        &self,
        format: ReportFormat,
        suggested_filename: &str,
    ) -> Result<Option<PathBuf>, String> {
        let (title, filter_name) = match format {
            ReportFormat::Markdown => ("导出 Markdown 报告", "Markdown"),
            ReportFormat::Json => ("导出 JSON 报告", "JSON"),
        };
        Ok(rfd::FileDialog::new()
            .set_title(title)
            .set_file_name(suggested_filename)
            .add_filter(filter_name, &[format.extension()])
            .save_file())
    }

    fn write_content(&self, path: &Path, content: &str) -> Result<(), String> {
        write_report_file(path, content)
    }
}

/// Ensures the chosen destination ends with the report's extension. A matching
/// extension (case-insensitive) is kept; otherwise the extension is appended to
/// the whole filename (`report.txt` becomes `report.txt.json`) so the declared
/// format and the file suffix can never disagree silently.
pub fn with_report_extension(path: PathBuf, extension: &str) -> PathBuf {
    let extension = extension.trim().trim_start_matches('.');
    if extension.is_empty() {
        return path;
    }
    let already_matches = path
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case(extension));
    if already_matches {
        return path;
    }
    let mut name = path
        .file_name()
        .map(|value| value.to_os_string())
        .unwrap_or_default();
    if name.is_empty() {
        return path.with_extension(extension);
    }
    name.push(".");
    name.push(extension);
    path.with_file_name(name)
}

struct ActiveExport {
    run_id: u64,
}

struct ExportLifecycle {
    next_run_id: u64,
    active: Option<ActiveExport>,
}

struct ExportShared {
    backend: Arc<dyn ReportExportBackend>,
    sender: Sender<ExportEvent>,
    lifecycle: Mutex<ExportLifecycle>,
}

/// Cloneable export worker controller. At most one export (dialog + write) is
/// active at a time; all terminal outcomes are delivered through the channel.
#[derive(Clone)]
pub struct ReportExportController {
    shared: Arc<ExportShared>,
}

impl ReportExportController {
    /// Creates a controller over an injected backend and the receiver the UI
    /// event loop must consume.
    pub fn new(backend: Arc<dyn ReportExportBackend>) -> (Self, Receiver<ExportEvent>) {
        let (sender, receiver) = async_channel::unbounded();
        (
            Self {
                shared: Arc::new(ExportShared {
                    backend,
                    sender,
                    lifecycle: Mutex::new(ExportLifecycle {
                        next_run_id: 1,
                        active: None,
                    }),
                }),
            },
            receiver,
        )
    }

    /// Production wiring over the native `rfd` dialog and disk writer.
    pub fn production() -> (Self, Receiver<ExportEvent>) {
        Self::new(Arc::new(RfdReportExporter))
    }

    /// Whether an export worker is active.
    pub fn is_busy(&self) -> bool {
        lock_unpoisoned(&self.shared.lifecycle).active.is_some()
    }

    /// Starts exporting this exact redacted document on a worker thread.
    pub fn start_export(
        &self,
        document: ReportDocument,
    ) -> Result<ExportRunStart, ExportStartError> {
        if !document.redacted {
            return Err(ExportStartError::NotRedacted);
        }
        let format = document.format;
        let run_id = {
            let mut lifecycle = lock_unpoisoned(&self.shared.lifecycle);
            if lifecycle.active.is_some() {
                return Err(ExportStartError::AlreadyRunning);
            }
            let run_id = lifecycle.next_run_id;
            lifecycle.next_run_id = lifecycle.next_run_id.wrapping_add(1).max(1);
            lifecycle.active = Some(ActiveExport { run_id });
            run_id
        };
        let shared = Arc::clone(&self.shared);
        let spawn_result = thread::Builder::new()
            .name(format!("vibecheck-report-export-{run_id}"))
            .spawn(move || run_export_worker(shared, run_id, document));
        match spawn_result {
            Ok(_handle) => Ok(ExportRunStart { run_id, format }),
            Err(error) => {
                finish_export(&self.shared, run_id);
                Err(ExportStartError::SpawnFailed(error.to_string()))
            }
        }
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn finish_export(shared: &ExportShared, run_id: u64) {
    let mut lifecycle = lock_unpoisoned(&shared.lifecycle);
    if lifecycle
        .active
        .as_ref()
        .is_some_and(|active| active.run_id == run_id)
    {
        lifecycle.active = None;
    }
}

fn run_export_worker(shared: Arc<ExportShared>, run_id: u64, document: ReportDocument) {
    let format = document.format;
    let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<Option<PathBuf>, String> {
        let extension = if document.extension.trim().is_empty() {
            format.extension().to_owned()
        } else {
            document.extension.trim().trim_start_matches('.').to_owned()
        };
        let suggested = if document.suggested_filename.trim().is_empty() {
            format!("vibecheck-report.{}", format.extension())
        } else {
            document.suggested_filename.clone()
        };
        match shared.backend.choose_destination(format, &suggested)? {
            Some(path) => {
                let path = with_report_extension(path, &extension);
                shared.backend.write_content(&path, &document.content)?;
                Ok(Some(path))
            }
            None => Ok(None),
        }
    }));
    // Release the active slot before delivering the terminal event so the UI
    // can start its next export immediately.
    finish_export(&shared, run_id);
    let event = match outcome {
        Ok(Ok(Some(path))) => ExportEvent::Completed {
            run_id,
            format,
            path,
        },
        Ok(Ok(None)) => ExportEvent::Cancelled { run_id, format },
        Ok(Err(message)) => {
            let message = if message.trim().is_empty() {
                "无法导出报告：未提供具体原因，请重试。".to_owned()
            } else {
                message
            };
            ExportEvent::Failed {
                run_id,
                format,
                message,
            }
        }
        Err(_) => ExportEvent::Failed {
            run_id,
            format,
            message: "导出过程发生内部异常，报告未写入；请重试。".to_owned(),
        },
    };
    let _ = shared.sender.try_send(event);
}
