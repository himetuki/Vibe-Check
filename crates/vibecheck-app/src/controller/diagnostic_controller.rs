//! Background diagnostic worker/controller.
//!
//! The controller owns a thread-safe active-run guard and returns immediately
//! after spawning one named worker thread. Progress and terminal events travel
//! through an unbounded `async_channel` receiver consumed asynchronously on the
//! GPUI thread. Checkers never run on that UI thread.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use async_channel::{Receiver, Sender};
use vibecheck_core::{
    CancellationToken, DiagnosticProgress, DiagnosticSnapshot, OrchestratorError,
};
use vibecheck_diagnostics::DiagnosticOrchestrator;

use super::diagnostics::{DiagnosticEvent, DiagnosticRunKind, DiagnosticRunStart};

/// Immutable checker identity exposed by a backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticCheckerInfo {
    pub id: String,
    pub name: String,
}

/// Blocking backend contract used by the controller.
///
/// Implementations are called only on a controller worker thread. They must be
/// cancellation-cooperative and must not return `Ok` after observing a
/// cancelled token; [`DiagnosticOrchestrator`] already provides both guarantees.
pub trait DiagnosticBackend: Send + Sync + 'static {
    fn checker_catalog(&self) -> Vec<DiagnosticCheckerInfo>;

    fn run_all(
        &self,
        progress: &mut dyn FnMut(&DiagnosticProgress),
        cancel: &CancellationToken,
    ) -> Result<DiagnosticSnapshot, OrchestratorError>;

    fn run_checker(
        &self,
        checker_id: &str,
        progress: &mut dyn FnMut(&DiagnosticProgress),
        cancel: &CancellationToken,
    ) -> Result<DiagnosticSnapshot, OrchestratorError>;

    /// Runs a selected subset of registered checkers as one transactional
    /// batch. Backends that do not implement selections reject the request.
    fn run_tools(
        &self,
        checker_ids: &[String],
        progress: &mut dyn FnMut(&DiagnosticProgress),
        cancel: &CancellationToken,
    ) -> Result<DiagnosticSnapshot, OrchestratorError> {
        let _ = (checker_ids, progress, cancel);
        Err(OrchestratorError::Internal(
            "当前检查后端不支持批量工具检查。".to_owned(),
        ))
    }
}

impl DiagnosticBackend for DiagnosticOrchestrator {
    fn checker_catalog(&self) -> Vec<DiagnosticCheckerInfo> {
        self.registered_checkers()
            .into_iter()
            .map(|checker| DiagnosticCheckerInfo {
                id: checker.id,
                name: checker.name,
            })
            .collect()
    }

    fn run_all(
        &self,
        progress: &mut dyn FnMut(&DiagnosticProgress),
        cancel: &CancellationToken,
    ) -> Result<DiagnosticSnapshot, OrchestratorError> {
        DiagnosticOrchestrator::run_all(self, |item| progress(item), cancel)
    }

    fn run_checker(
        &self,
        checker_id: &str,
        progress: &mut dyn FnMut(&DiagnosticProgress),
        cancel: &CancellationToken,
    ) -> Result<DiagnosticSnapshot, OrchestratorError> {
        DiagnosticOrchestrator::run_checker_with_progress(
            self,
            checker_id,
            |item| progress(item),
            cancel,
        )
    }

    fn run_tools(
        &self,
        checker_ids: &[String],
        progress: &mut dyn FnMut(&DiagnosticProgress),
        cancel: &CancellationToken,
    ) -> Result<DiagnosticSnapshot, OrchestratorError> {
        DiagnosticOrchestrator::run_checkers(self, checker_ids, |item| progress(item), cancel)
    }
}

/// Synchronous reasons a run was not accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartRunError {
    AlreadyRunning,
    UnknownChecker(String),
    NoEligibleTools,
    SpawnFailed(String),
}

impl std::fmt::Display for StartRunError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyRunning => {
                formatter.write_str("已有检查正在进行，请等待完成或取消后再试。")
            }
            Self::UnknownChecker(id) => write!(formatter, "未找到检查项“{id}”，无法单独检查。"),
            Self::NoEligibleTools => {
                formatter.write_str("当前没有已注册的内置 Coding 工具检查项。")
            }
            Self::SpawnFailed(error) => {
                write!(formatter, "无法启动后台检查：{error}。请稍后重试。")
            }
        }
    }
}

impl std::error::Error for StartRunError {}

struct ActiveRun {
    run_id: u64,
    cancel: CancellationToken,
}

struct ControllerLifecycle {
    next_run_id: u64,
    active: Option<ActiveRun>,
}

struct ControllerShared {
    backend: Arc<dyn DiagnosticBackend>,
    sender: Sender<DiagnosticEvent>,
    catalog: Vec<DiagnosticCheckerInfo>,
    lifecycle: Mutex<ControllerLifecycle>,
}

/// Cloneable controller handle. Clones share the active-run guard and event
/// channel, so two UI paths cannot start conflicting runs.
#[derive(Clone)]
pub struct DiagnosticController {
    shared: Arc<ControllerShared>,
}

impl DiagnosticController {
    /// Creates a controller for an injected backend and the receiver that the
    /// UI event task must consume.
    pub fn new(backend: Arc<dyn DiagnosticBackend>) -> (Self, Receiver<DiagnosticEvent>) {
        let catalog = backend.checker_catalog();
        let (sender, receiver) = async_channel::unbounded();
        let controller = Self {
            shared: Arc::new(ControllerShared {
                backend,
                sender,
                catalog,
                lifecycle: Mutex::new(ControllerLifecycle {
                    next_run_id: 1,
                    active: None,
                }),
            }),
        };
        (controller, receiver)
    }

    /// Convenience constructor for the production orchestrator.
    pub fn from_orchestrator(
        orchestrator: DiagnosticOrchestrator,
    ) -> (Self, Receiver<DiagnosticEvent>) {
        let backend: Arc<dyn DiagnosticBackend> = Arc::new(orchestrator);
        Self::new(backend)
    }

    pub fn checker_catalog(&self) -> &[DiagnosticCheckerInfo] {
        &self.shared.catalog
    }

    pub fn checker_count(&self) -> usize {
        self.shared.catalog.len()
    }

    pub fn has_checker(&self, checker_id: &str) -> bool {
        self.shared
            .catalog
            .iter()
            .any(|checker| checker.id == checker_id)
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

    /// Starts all registered checkers on a worker thread. At most one run may
    /// be active; a duplicate request is rejected before spawning anything.
    pub fn start_full(&self) -> Result<DiagnosticRunStart, StartRunError> {
        let total = self.shared.catalog.len();
        self.start(DiagnosticRunKind::Full, total, Vec::new())
    }

    /// Starts one registered checker on a worker thread, preserving other
    /// results according to the backend contract.
    pub fn start_checker(&self, checker_id: &str) -> Result<DiagnosticRunStart, StartRunError> {
        let checker = self
            .shared
            .catalog
            .iter()
            .find(|checker| checker.id == checker_id)
            .ok_or_else(|| StartRunError::UnknownChecker(checker_id.to_owned()))?;
        self.start(
            DiagnosticRunKind::Single {
                id: checker.id.clone(),
                name: checker.name.clone(),
            },
            1,
            Vec::new(),
        )
    }

    /// Starts every registered Coding tool checker (`tool.*`, plus the
    /// optional `agent.*` extended ecosystem agents) as one transactional
    /// selection through the shared orchestrator. It uses the same active-run
    /// guard as full and single runs, so two UI paths can never overlap or
    /// overwrite each other's snapshots.
    pub fn start_tools(&self) -> Result<DiagnosticRunStart, StartRunError> {
        let ids: Vec<String> = self
            .shared
            .catalog
            .iter()
            .filter(|checker| checker.id.starts_with("tool.") || checker.id.starts_with("agent."))
            .map(|checker| checker.id.clone())
            .collect();
        if ids.is_empty() {
            return Err(StartRunError::NoEligibleTools);
        }
        let total = ids.len();
        self.start(DiagnosticRunKind::Tools, total, ids)
    }

    fn start(
        &self,
        kind: DiagnosticRunKind,
        total: usize,
        checker_ids: Vec<String>,
    ) -> Result<DiagnosticRunStart, StartRunError> {
        let (run_id, cancel) = {
            let mut lifecycle = lock_unpoisoned(&self.shared.lifecycle);
            if lifecycle.active.is_some() {
                return Err(StartRunError::AlreadyRunning);
            }
            let run_id = lifecycle.next_run_id;
            lifecycle.next_run_id = lifecycle.next_run_id.wrapping_add(1).max(1);
            let cancel = CancellationToken::new();
            lifecycle.active = Some(ActiveRun {
                run_id,
                cancel: cancel.clone(),
            });
            (run_id, cancel)
        };
        let start = DiagnosticRunStart {
            run_id,
            kind: kind.clone(),
            total,
        };
        let shared = Arc::clone(&self.shared);
        let worker_kind = kind.clone();
        let spawn_result = thread::Builder::new()
            .name(format!("vibecheck-diagnostics-{run_id}"))
            .spawn(move || run_worker(shared, run_id, worker_kind, checker_ids, cancel));
        match spawn_result {
            Ok(_handle) => Ok(start),
            Err(error) => {
                {
                    let mut lifecycle = lock_unpoisoned(&self.shared.lifecycle);
                    if lifecycle
                        .active
                        .as_ref()
                        .is_some_and(|active| active.run_id == run_id)
                    {
                        lifecycle.active = None;
                    }
                }
                Err(StartRunError::SpawnFailed(error.to_string()))
            }
        }
    }

    /// Requests cooperative cancellation of the active run. Returns false when
    /// no run is active (the worker may already have finished and queued its
    /// terminal event).
    pub fn cancel_active(&self) -> bool {
        let lifecycle = lock_unpoisoned(&self.shared.lifecycle);
        if let Some(active) = &lifecycle.active {
            active.cancel.cancel();
            true
        } else {
            false
        }
    }
}

fn run_worker(
    shared: Arc<ControllerShared>,
    run_id: u64,
    kind: DiagnosticRunKind,
    checker_ids: Vec<String>,
    cancel: CancellationToken,
) {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let mut progress = |item: &DiagnosticProgress| {
            let event = DiagnosticEvent::Progress {
                run_id,
                progress: item.clone(),
            };
            if shared.sender.try_send(event).is_err() {
                // Receiver/UI is gone: stop cooperative checkers as soon as
                // possible instead of doing work nobody can consume.
                cancel.cancel();
            }
        };
        match &kind {
            DiagnosticRunKind::Full => shared.backend.run_all(&mut progress, &cancel),
            DiagnosticRunKind::Single { id, .. } => {
                shared.backend.run_checker(id, &mut progress, &cancel)
            }
            DiagnosticRunKind::Tools => {
                shared
                    .backend
                    .run_tools(&checker_ids, &mut progress, &cancel)
            }
        }
    }));

    // Clear busy before delivering the terminal event so the UI can start its
    // next run immediately upon observing completion/cancellation/failure.
    {
        let mut lifecycle = lock_unpoisoned(&shared.lifecycle);
        if lifecycle
            .active
            .as_ref()
            .is_some_and(|active| active.run_id == run_id)
        {
            lifecycle.active = None;
        }
    }

    let event = match outcome {
        Ok(Ok(snapshot)) => DiagnosticEvent::Completed { run_id, snapshot },
        Ok(Err(OrchestratorError::Cancelled)) => DiagnosticEvent::Cancelled { run_id },
        Ok(Err(error)) => DiagnosticEvent::Failed {
            run_id,
            message: friendly_backend_error(error),
        },
        Err(_) => DiagnosticEvent::Failed {
            run_id,
            message: "检查过程发生内部异常，本次检查已停止，未保存半成品结果。请稍后重试。"
                .to_owned(),
        },
    };
    let _ = shared.sender.try_send(event);
}

fn friendly_backend_error(error: OrchestratorError) -> String {
    match error {
        OrchestratorError::Cancelled => "检查已取消。".to_owned(),
        OrchestratorError::UnknownChecker(id) => {
            format!("未找到检查项“{id}”，无法执行检查。")
        }
        OrchestratorError::Internal(message) if !message.trim().is_empty() => {
            format!("检查未能完成：{}。请稍后重试。", message.trim())
        }
        OrchestratorError::Internal(_) => "检查未能完成，请稍后重试。".to_owned(),
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
