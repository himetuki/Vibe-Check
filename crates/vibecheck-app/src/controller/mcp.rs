//! GPU-independent state and background worker controller for the MCP static
//! diagnostics page.
//!
//! The controller performs three kinds of blocking work on named worker
//! threads only: the native JSON file picker (`rfd`), finite candidate
//! discovery, and read-only analysis through [`McpDiagnosticsService`]. After
//! a successful analysis the same worker publishes the aggregate `mcp.config`
//! result by calling `run_checker` on the shared [`DiagnosticOrchestrator`].
//!
//! Nothing in this module starts an MCP server, spawns a configured command,
//! opens a network connection, or sends a protocol handshake. The report model
//! has no field for argument text or environment-variable values; this module
//! never adds one.
//!
//! Late worker events are rejected twice: the controller accepts at most one
//! active run, and [`McpState::apply_event`] ignores any event whose run id is
//! not the currently active generation. Cancelling clears the active slot only
//! after the worker reports back, and a cancelled analysis never publishes a
//! snapshot.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use async_channel::{Receiver, Sender};
use vibecheck_core::{
    CancellationToken, DiagnosticSnapshot, MCP_CONFIG_CHECKER_ID, McpCheckOutcome,
    McpDiagnosticReport, McpServerReport, OrchestratorError,
};
use vibecheck_diagnostics::{
    DiagnosticOrchestrator, DiscoveredMcpLocation, EcosystemContext, McpAnalysisError,
    McpConfigFormat, McpDiagnosticsService, McpLocationSource, discover_known_mcp_locations,
};

/// Consistent initial selection and report read from the shared MCP service.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct McpInitialState {
    pub selected_path: Option<PathBuf>,
    pub latest_report: Option<McpDiagnosticReport>,
}

/// Blocking MCP operations used by the controller. Every method runs on a
/// controller worker thread, never on the UI thread.
pub trait McpBackend: Send + Sync + 'static {
    /// Reads the current selected path and latest report from the shared state.
    fn initial_state(&self) -> McpInitialState;

    /// Finite user-level candidate discovery; reads metadata only.
    fn discover_candidates(&self) -> Vec<PathBuf>;

    /// Known-location discovery with Agent/format/existence metadata. The
    /// default adapts the legacy path-only seam so existing injected backends
    /// keep working; production overrides it with Task-18's registry.
    fn discover_locations(&self) -> Vec<DiscoveredMcpLocation> {
        self.discover_candidates()
            .into_iter()
            .map(legacy_location)
            .collect()
    }

    /// Read-only static analysis of one explicitly selected file.
    fn analyze_file(
        &self,
        path: &Path,
        cancel: &CancellationToken,
    ) -> Result<McpDiagnosticReport, McpAnalysisError>;

    /// Read-only static analysis with the known candidate's format family as
    /// a hint. The default ignores the hint for legacy injected backends.
    fn analyze_located_file(
        &self,
        path: &Path,
        _format_hint: Option<McpConfigFormat>,
        cancel: &CancellationToken,
    ) -> Result<McpDiagnosticReport, McpAnalysisError> {
        self.analyze_file(path, cancel)
    }

    /// Re-runs the registered `mcp.config` checker on the shared orchestrator
    /// so the committed snapshot and `mcp_report` reflect the latest report.
    fn publish_snapshot(
        &self,
        cancel: &CancellationToken,
    ) -> Result<DiagnosticSnapshot, OrchestratorError>;
}

/// Production backend: Task-09 service plus the shared orchestrator that has
/// the `mcp.config` checker registered with the same service handle.
pub struct OrchestratorMcpBackend {
    service: McpDiagnosticsService,
    orchestrator: DiagnosticOrchestrator,
}

impl OrchestratorMcpBackend {
    pub fn new(service: McpDiagnosticsService, orchestrator: DiagnosticOrchestrator) -> Self {
        Self {
            service,
            orchestrator,
        }
    }
}

impl McpBackend for OrchestratorMcpBackend {
    fn initial_state(&self) -> McpInitialState {
        let state = self.service.state();
        McpInitialState {
            selected_path: state.selected_path,
            latest_report: state.latest_report,
        }
    }

    fn discover_candidates(&self) -> Vec<PathBuf> {
        self.service.discover_candidates()
    }

    fn discover_locations(&self) -> Vec<DiscoveredMcpLocation> {
        discover_known_mcp_locations(&EcosystemContext::from_process())
    }

    fn analyze_file(
        &self,
        path: &Path,
        cancel: &CancellationToken,
    ) -> Result<McpDiagnosticReport, McpAnalysisError> {
        self.service.analyze_file(path, Some(cancel))
    }

    fn analyze_located_file(
        &self,
        path: &Path,
        format_hint: Option<McpConfigFormat>,
        cancel: &CancellationToken,
    ) -> Result<McpDiagnosticReport, McpAnalysisError> {
        self.service
            .analyze_known_file(path, format_hint, Some(cancel))
    }

    fn publish_snapshot(
        &self,
        cancel: &CancellationToken,
    ) -> Result<DiagnosticSnapshot, OrchestratorError> {
        self.orchestrator.run_checker(MCP_CONFIG_CHECKER_ID, cancel)
    }
}

/// Injectable seam over the native file dialog. Production uses
/// [`RfdFilePicker`]; tests substitute a deterministic fake so no real system
/// dialog is opened. The method blocks and is only called on a worker thread.
pub trait McpFilePicker: Send + Sync + 'static {
    fn pick_json_file(&self) -> Option<PathBuf>;
}

/// Native "open file" dialog restricted to JSON files.
pub struct RfdFilePicker;

impl McpFilePicker for RfdFilePicker {
    fn pick_json_file(&self) -> Option<PathBuf> {
        rfd::FileDialog::new()
            .set_title("导入 MCP JSON 配置文件")
            .add_filter("JSON", &["json"])
            .pick_file()
    }
}

/// Operation that owns the single active worker slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpOperation {
    RefreshCandidates,
    Import,
    Select,
}

/// Synchronous acknowledgement returned when a worker run is accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpRunStart {
    pub run_id: u64,
    pub operation: McpOperation,
    pub target: Option<PathBuf>,
}

/// Terminal reason a new MCP worker operation was rejected synchronously.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpStartError {
    AlreadyRunning,
    SpawnFailed(String),
}

impl std::fmt::Display for McpStartError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyRunning => {
                formatter.write_str("已有 MCP 配置正在选择或分析，请等待完成后再试。")
            }
            Self::SpawnFailed(error) => write!(
                formatter,
                "无法启动 MCP 后台任务：{error}。当前显示的状态保持不变，请稍后重试。"
            ),
        }
    }
}

impl std::error::Error for McpStartError {}

/// Events sent from an MCP worker to the UI thread.
#[derive(Clone, Debug, PartialEq)]
pub enum McpEvent {
    /// Candidate metadata refresh finished.
    CandidatesRefreshed {
        run_id: u64,
        candidates: Vec<DiscoveredMcpLocation>,
    },
    /// The native picker returned a file; read-only analysis is next.
    FileChosen { run_id: u64, path: PathBuf },
    /// The user dismissed the native picker. Nothing else changes.
    PickCancelled { run_id: u64 },
    /// The operation was cancelled cooperatively.
    Cancelled { run_id: u64 },
    /// Analysis succeeded and the shared snapshot was published.
    Analyzed {
        run_id: u64,
        path: PathBuf,
        report: McpDiagnosticReport,
        snapshot: DiagnosticSnapshot,
    },
    /// A read, publish, or internal failure. Previous valid state is retained.
    Failed { run_id: u64, message: String },
}

impl McpEvent {
    pub fn run_id(&self) -> u64 {
        match self {
            Self::CandidatesRefreshed { run_id, .. }
            | Self::FileChosen { run_id, .. }
            | Self::PickCancelled { run_id }
            | Self::Cancelled { run_id }
            | Self::Analyzed { run_id, .. }
            | Self::Failed { run_id, .. } => *run_id,
        }
    }
}

struct ActiveMcpRun {
    run_id: u64,
    cancel: CancellationToken,
}

struct McpLifecycle {
    next_run_id: u64,
    active: Option<ActiveMcpRun>,
}

struct McpShared {
    backend: Arc<dyn McpBackend>,
    picker: Arc<dyn McpFilePicker>,
    sender: Sender<McpEvent>,
    lifecycle: Mutex<McpLifecycle>,
}

/// Cloneable worker controller for MCP file selection, discovery, analysis and
/// snapshot publication. Clones share the single active-run slot and channel.
#[derive(Clone)]
pub struct McpController {
    shared: Arc<McpShared>,
}

impl McpController {
    /// Creates a controller over an injected backend and file picker, and the
    /// receiver the UI event task must consume.
    pub fn new(
        backend: Arc<dyn McpBackend>,
        picker: Arc<dyn McpFilePicker>,
    ) -> (Self, Receiver<McpEvent>) {
        let (sender, receiver) = async_channel::unbounded();
        let controller = Self {
            shared: Arc::new(McpShared {
                backend,
                picker,
                sender,
                lifecycle: Mutex::new(McpLifecycle {
                    next_run_id: 1,
                    active: None,
                }),
            }),
        };
        (controller, receiver)
    }

    /// Production wiring over the shared Task-09 service and orchestrator.
    pub fn production(
        service: McpDiagnosticsService,
        orchestrator: DiagnosticOrchestrator,
    ) -> (Self, Receiver<McpEvent>) {
        let backend: Arc<dyn McpBackend> =
            Arc::new(OrchestratorMcpBackend::new(service, orchestrator));
        Self::new(backend, Arc::new(RfdFilePicker))
    }

    /// Reads the initial selection/report from the backend without analyzing.
    pub fn initial_state(&self) -> McpInitialState {
        self.shared.backend.initial_state()
    }

    pub fn is_busy(&self) -> bool {
        lock_unpoisoned(&self.shared.lifecycle).active.is_some()
    }

    pub fn active_run_id(&self) -> Option<u64> {
        lock_unpoisoned(&self.shared.lifecycle)
            .active
            .as_ref()
            .map(|active| active.run_id)
    }

    /// Refreshes the finite candidate list on a worker thread.
    pub fn start_refresh_candidates(&self) -> Result<McpRunStart, McpStartError> {
        self.start(McpOperation::RefreshCandidates, None, None)
    }

    /// Opens the native JSON picker on a worker thread, then analyzes the
    /// chosen file. Dismissing the picker sends `PickCancelled` and changes
    /// nothing else.
    pub fn start_import(&self) -> Result<McpRunStart, McpStartError> {
        self.start(McpOperation::Import, None, None)
    }

    /// Analyzes one explicitly chosen candidate path on a worker thread.
    pub fn start_select<P: Into<PathBuf>>(&self, path: P) -> Result<McpRunStart, McpStartError> {
        self.start(McpOperation::Select, Some(path.into()), None)
    }

    /// Analyzes a known-location candidate with its registry format as a
    /// hint. Auto-detection remains in the engine for explicit imports.
    pub fn start_select_with_format<P: Into<PathBuf>>(
        &self,
        path: P,
        format_hint: Option<McpConfigFormat>,
    ) -> Result<McpRunStart, McpStartError> {
        self.start(McpOperation::Select, Some(path.into()), format_hint)
    }

    /// Requests cooperative cancellation of the active operation. Returns
    /// false when nothing is active (the worker may already be finishing).
    pub fn cancel_active(&self) -> bool {
        let lifecycle = lock_unpoisoned(&self.shared.lifecycle);
        if let Some(active) = &lifecycle.active {
            active.cancel.cancel();
            true
        } else {
            false
        }
    }

    fn start(
        &self,
        operation: McpOperation,
        target: Option<PathBuf>,
        format_hint: Option<McpConfigFormat>,
    ) -> Result<McpRunStart, McpStartError> {
        let (run_id, cancel) = {
            let mut lifecycle = lock_unpoisoned(&self.shared.lifecycle);
            if lifecycle.active.is_some() {
                return Err(McpStartError::AlreadyRunning);
            }
            let run_id = lifecycle.next_run_id;
            lifecycle.next_run_id = lifecycle.next_run_id.wrapping_add(1).max(1);
            let cancel = CancellationToken::new();
            lifecycle.active = Some(ActiveMcpRun {
                run_id,
                cancel: cancel.clone(),
            });
            (run_id, cancel)
        };
        let start = McpRunStart {
            run_id,
            operation,
            target: target.clone(),
        };
        let shared = Arc::clone(&self.shared);
        let worker_target = target;
        let spawn_result = thread::Builder::new()
            .name(format!("vibecheck-mcp-{run_id}"))
            .spawn(move || match operation {
                McpOperation::RefreshCandidates => {
                    run_discover_worker(shared, run_id, cancel);
                }
                McpOperation::Import => run_import_worker(shared, run_id, cancel),
                McpOperation::Select => {
                    let path = worker_target.unwrap_or_default();
                    run_analyze_worker(shared, run_id, path, cancel, format_hint);
                }
            });
        match spawn_result {
            Ok(_handle) => Ok(start),
            Err(error) => {
                finish_active(&self.shared, run_id);
                Err(McpStartError::SpawnFailed(error.to_string()))
            }
        }
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn legacy_location(path: PathBuf) -> DiscoveredMcpLocation {
    let exists = path.is_file();
    DiscoveredMcpLocation {
        path: path.to_string_lossy().into_owned(),
        format: McpConfigFormat::JsonStandard,
        exists,
        agent_id: "custom".to_owned(),
        label: "本地候选".to_owned(),
        sources: vec![McpLocationSource {
            agent_id: "custom".to_owned(),
            label: "本地候选".to_owned(),
        }],
    }
}

fn finish_active(shared: &McpShared, run_id: u64) {
    let mut lifecycle = lock_unpoisoned(&shared.lifecycle);
    if lifecycle
        .active
        .as_ref()
        .is_some_and(|active| active.run_id == run_id)
    {
        lifecycle.active = None;
    }
}

fn run_discover_worker(shared: Arc<McpShared>, run_id: u64, cancel: CancellationToken) {
    if cancel.is_cancelled() {
        finish_active(&shared, run_id);
        let _ = shared.sender.try_send(McpEvent::Cancelled { run_id });
        return;
    }
    let outcome = catch_unwind(AssertUnwindSafe(|| shared.backend.discover_locations()));
    let event = match outcome {
        Ok(_) if cancel.is_cancelled() => McpEvent::Cancelled { run_id },
        Ok(candidates) => McpEvent::CandidatesRefreshed { run_id, candidates },
        Err(_) => McpEvent::Failed {
            run_id,
            message: "刷新候选配置列表时发生内部异常，请稍后重试；当前已显示的配置与报告保持不变。"
                .to_owned(),
        },
    };
    finish_active(&shared, run_id);
    let _ = shared.sender.try_send(event);
}

fn run_import_worker(shared: Arc<McpShared>, run_id: u64, cancel: CancellationToken) {
    if cancel.is_cancelled() {
        finish_active(&shared, run_id);
        let _ = shared.sender.try_send(McpEvent::Cancelled { run_id });
        return;
    }
    let picked = catch_unwind(AssertUnwindSafe(|| shared.picker.pick_json_file()));
    let path = match picked {
        Ok(Some(path)) => path,
        Ok(None) => {
            finish_active(&shared, run_id);
            let _ = shared.sender.try_send(McpEvent::PickCancelled { run_id });
            return;
        }
        Err(_) => {
            finish_active(&shared, run_id);
            let _ = shared.sender.try_send(McpEvent::Failed {
                run_id,
                message: "打开文件选择窗口时发生内部异常，未分析任何文件；当前已显示的配置与报告保持不变。"
                    .to_owned(),
            });
            return;
        }
    };
    if cancel.is_cancelled() {
        finish_active(&shared, run_id);
        let _ = shared.sender.try_send(McpEvent::Cancelled { run_id });
        return;
    }
    let _ = shared.sender.try_send(McpEvent::FileChosen {
        run_id,
        path: path.clone(),
    });
    run_analyze_worker(shared, run_id, path, cancel, None);
}

fn run_analyze_worker(
    shared: Arc<McpShared>,
    run_id: u64,
    path: PathBuf,
    cancel: CancellationToken,
    format_hint: Option<McpConfigFormat>,
) {
    if cancel.is_cancelled() {
        finish_active(&shared, run_id);
        let _ = shared.sender.try_send(McpEvent::Cancelled { run_id });
        return;
    }
    let analysis = catch_unwind(AssertUnwindSafe(|| {
        shared
            .backend
            .analyze_located_file(&path, format_hint, &cancel)
    }));
    let event = match analysis {
        Ok(Ok(report)) => {
            if cancel.is_cancelled() {
                McpEvent::Cancelled { run_id }
            } else {
                let published = catch_unwind(AssertUnwindSafe(|| {
                    shared.backend.publish_snapshot(&cancel)
                }));
                match published {
                    Ok(Ok(snapshot)) => McpEvent::Analyzed {
                        run_id,
                        path: path.clone(),
                        report,
                        snapshot,
                    },
                    Ok(Err(OrchestratorError::Cancelled)) => McpEvent::Cancelled { run_id },
                    Ok(Err(error)) => McpEvent::Failed {
                        run_id,
                        message: friendly_orchestrator_error(&error),
                    },
                    Err(_) => McpEvent::Failed {
                        run_id,
                        message: "已读取并静态分析所选的 MCP 配置文件，但发布共享诊断快照时发生内部异常；未更新页面，请重新选择该配置重试。"
                            .to_owned(),
                    },
                }
            }
        }
        Ok(Err(McpAnalysisError::Cancelled)) => McpEvent::Cancelled { run_id },
        Ok(Err(error)) => McpEvent::Failed {
            run_id,
            message: friendly_analysis_error(&error),
        },
        Err(_) => McpEvent::Failed {
            run_id,
            message:
                "静态分析过程发生内部异常，本次未更新选择或报告；当前已显示的内容保持不变，请重试。"
                    .to_owned(),
        },
    };
    // Clear busy before delivering the terminal event so the UI can start the
    // next operation immediately upon observing completion/cancellation.
    finish_active(&shared, run_id);
    let _ = shared.sender.try_send(event);
}

/// UI-safe explanation for a failed read/decode. Never includes file content.
pub fn friendly_analysis_error(error: &McpAnalysisError) -> String {
    match error {
        McpAnalysisError::Cancelled => "分析已取消，未更新当前选择或报告。".to_owned(),
        McpAnalysisError::NotFound => {
            "无法读取所选的 MCP 配置文件：文件不存在或已被移动。请确认路径后重新选择；当前已显示的配置与报告保持不变。"
                .to_owned()
        }
        McpAnalysisError::PermissionDenied => {
            "无法读取所选的 MCP 配置文件：没有读取权限。请检查文件权限后重试；当前已显示的配置与报告保持不变。"
                .to_owned()
        }
        McpAnalysisError::TooLarge { max_bytes } => format!(
            "所选的 MCP 配置文件超过静态分析大小上限（最多 {max_bytes} 字节），未解析其内容。当前已显示的配置与报告保持不变。"
        ),
        McpAnalysisError::InvalidUtf8 => {
            "所选的 MCP 配置文件不是有效的 UTF-8 文本，未解析其内容。当前已显示的配置与报告保持不变。"
                .to_owned()
        }
        McpAnalysisError::ReadFailed => {
            "读取所选的 MCP 配置文件时发生文件系统错误，未更新当前选择或报告。请稍后重试；当前已显示的内容保持不变。"
                .to_owned()
        }
    }
}

fn friendly_orchestrator_error(error: &OrchestratorError) -> String {
    match error {
        OrchestratorError::Cancelled => "分析已取消，未发布新的诊断快照。".to_owned(),
        OrchestratorError::UnknownChecker(id) => format!(
            "已完成静态分析，但共享诊断编排器未注册 mcp.config 检查项（{id}），未能发布快照。请重试或重启 VibeCheck。"
        ),
        OrchestratorError::Internal(message) if !message.trim().is_empty() => format!(
            "已完成静态分析，但发布共享诊断快照失败：{}。当前页面保留上一次有效报告，请重新选择该配置重试。",
            message.trim()
        ),
        OrchestratorError::Internal(_) => {
            "已完成静态分析，但发布共享诊断快照失败。当前页面保留上一次有效报告，请重新选择该配置重试。"
                .to_owned()
        }
    }
}

/// Long-form static status label used for whole-report and per-server badges.
/// Every variant explicitly says the server was not started, so a passing
/// static result can never be read as a live connection result.
pub fn static_outcome_label(outcome: McpCheckOutcome) -> &'static str {
    match outcome {
        McpCheckOutcome::Passed => "静态检查通过（未启动服务器）",
        McpCheckOutcome::Warning => "静态检查发现警告（未启动服务器）",
        McpCheckOutcome::Failed => "静态检查未通过（未启动服务器）",
        McpCheckOutcome::Unknown => "静态检查未完成（未启动服务器）",
    }
}

/// Human-readable configuration family shown on known-location candidates.
pub fn mcp_format_label(format: McpConfigFormat) -> &'static str {
    match format {
        McpConfigFormat::JsonStandard => "标准 JSON / JSONC",
        McpConfigFormat::CodexToml => "Codex TOML",
        McpConfigFormat::OpenCodeJson => "OpenCode JSON",
        McpConfigFormat::ZCodeJson => "ZCode JSON",
        McpConfigFormat::CrushJson => "Crush JSON",
        McpConfigFormat::ClineJson => "Cline JSON",
        McpConfigFormat::ZedJson => "Zed JSON",
        McpConfigFormat::LiveAgentJson => "LiveAgent JSON",
        McpConfigFormat::OiJson => "oi JSON",
        McpConfigFormat::FxJson => "fx JSON",
        McpConfigFormat::OpenClawJson => "OpenClaw JSON",
        McpConfigFormat::GrokToml => "Grok TOML",
        McpConfigFormat::Unsupported => "暂不支持自动解析",
    }
}

/// Existence-only metadata label for a known candidate.
pub fn mcp_existence_label(exists: bool) -> &'static str {
    if exists { "存在" } else { "未发现文件" }
}

/// What the active MCP worker is doing, as shown by the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpActivity {
    RefreshingCandidates { run_id: u64 },
    ChoosingFile { run_id: u64 },
    Analyzing { run_id: u64, path: PathBuf },
}

impl McpActivity {
    pub fn run_id(&self) -> u64 {
        match self {
            Self::RefreshingCandidates { run_id }
            | Self::ChoosingFile { run_id }
            | Self::Analyzing { run_id, .. } => *run_id,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::RefreshingCandidates { .. } => "正在刷新候选配置列表",
            Self::ChoosingFile { .. } => "正在等待选择 JSON 配置文件",
            Self::Analyzing { .. } => "正在后台静态分析配置",
        }
    }
}

/// Pure UI-facing MCP page state. Only the UI thread mutates this value.
#[derive(Clone, Debug, Default)]
pub struct McpState {
    selected_path: Option<PathBuf>,
    report: Option<McpDiagnosticReport>,
    selected_server_index: usize,
    candidates: Vec<DiscoveredMcpLocation>,
    active: Option<McpActivity>,
    cancel_requested: bool,
    error: Option<String>,
}

impl McpState {
    /// Builds the initial page state from the shared service snapshot. This
    /// never starts analysis or opens a dialog.
    pub fn new(initial: McpInitialState) -> Self {
        Self {
            selected_path: initial.selected_path,
            report: initial.latest_report,
            selected_server_index: 0,
            candidates: Vec::new(),
            active: None,
            cancel_requested: false,
            error: None,
        }
    }

    pub fn selected_path(&self) -> Option<&Path> {
        self.selected_path.as_deref()
    }

    pub fn report(&self) -> Option<&McpDiagnosticReport> {
        self.report.as_ref()
    }

    pub fn servers(&self) -> &[McpServerReport] {
        self.report
            .as_ref()
            .map(|report| report.servers.as_slice())
            .unwrap_or(&[])
    }

    pub fn selected_server_index(&self) -> usize {
        self.selected_server_index
    }

    pub fn selected_server(&self) -> Option<&McpServerReport> {
        self.servers().get(self.selected_server_index)
    }

    /// Selected server, clamped so a stale index can never point at nothing
    /// when at least one server exists.
    pub fn selected_server_clamped(&self) -> Option<&McpServerReport> {
        let servers = self.servers();
        if servers.is_empty() {
            None
        } else {
            servers.get(self.selected_server_index.min(servers.len() - 1))
        }
    }

    pub fn candidates(&self) -> &[DiscoveredMcpLocation] {
        &self.candidates
    }

    pub fn active(&self) -> Option<&McpActivity> {
        self.active.as_ref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn is_busy(&self) -> bool {
        self.active.is_some()
    }

    pub fn is_cancel_requested(&self) -> bool {
        self.cancel_requested
    }

    /// RFC 3339 analysis timestamp of the latest displayed report, if any.
    pub fn last_analyzed_at(&self) -> Option<&str> {
        self.report
            .as_ref()
            .map(|report| report.analyzed_at.as_str())
    }

    /// Accepts a newly started worker run only when no other run is displayed
    /// as active. Returns whether state changed.
    pub fn begin_run(&mut self, start: &McpRunStart) -> bool {
        if self.active.is_some() {
            return false;
        }
        self.active = Some(match start.operation {
            McpOperation::RefreshCandidates => McpActivity::RefreshingCandidates {
                run_id: start.run_id,
            },
            McpOperation::Import => McpActivity::ChoosingFile {
                run_id: start.run_id,
            },
            McpOperation::Select => McpActivity::Analyzing {
                run_id: start.run_id,
                path: start.target.clone().unwrap_or_default(),
            },
        });
        self.cancel_requested = false;
        true
    }

    /// Shows a synchronous start failure (for example a thread spawn error)
    /// without clearing the previous report. Ignored while another run is busy.
    pub fn record_start_error(&mut self, message: impl Into<String>) -> bool {
        if self.active.is_some() {
            return false;
        }
        let message = message.into();
        if self.error.as_deref() == Some(message.as_str()) {
            return false;
        }
        self.error = Some(message);
        true
    }

    /// Marks that the user asked to cancel the active operation.
    pub fn request_cancel(&mut self) -> bool {
        if self.active.is_none() || self.cancel_requested {
            return false;
        }
        self.cancel_requested = true;
        true
    }

    /// Applies one worker event. Events from a different generation (a stale
    /// run), events of the wrong kind for the active operation, and terminal
    /// events with no active run are ignored. Returns whether state changed.
    pub fn apply_event(&mut self, event: &McpEvent) -> bool {
        let Some(active) = self.active.as_ref() else {
            return false;
        };
        if active.run_id() != event.run_id() {
            return false;
        }
        match event {
            McpEvent::FileChosen { run_id, path } => {
                if !matches!(active, McpActivity::ChoosingFile { .. }) {
                    return false;
                }
                self.active = Some(McpActivity::Analyzing {
                    run_id: *run_id,
                    path: path.clone(),
                });
                true
            }
            McpEvent::CandidatesRefreshed { candidates, .. } => {
                if !matches!(active, McpActivity::RefreshingCandidates { .. }) {
                    return false;
                }
                self.candidates = candidates.clone();
                self.finish();
                true
            }
            McpEvent::PickCancelled { .. } | McpEvent::Cancelled { .. } => {
                self.finish();
                true
            }
            McpEvent::Analyzed { path, report, .. } => {
                if !matches!(active, McpActivity::Analyzing { .. }) {
                    return false;
                }
                self.selected_path = Some(path.clone());
                self.report = Some(report.clone());
                self.selected_server_index = 0;
                self.error = None;
                self.finish();
                true
            }
            McpEvent::Failed { message, .. } => {
                // Keep the previous selected path, report and server choice;
                // only surface the readable error.
                self.error = Some(message.clone());
                self.finish();
                true
            }
        }
    }

    fn finish(&mut self) {
        self.active = None;
        self.cancel_requested = false;
    }

    /// Selects one server from the latest report. Out-of-range or unchanged
    /// selections do nothing and return false.
    pub fn select_server(&mut self, index: usize) -> bool {
        let count = self.servers().len();
        if index >= count || index == self.selected_server_index {
            return false;
        }
        self.selected_server_index = index;
        true
    }
}
