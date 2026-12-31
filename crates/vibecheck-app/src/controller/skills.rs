//! GPU-independent state and background worker for the read-only Skills page.
//!
//! Production scans the current user's registered Agent skill roots through
//! [`scan_skills`] on a named worker thread. The UI thread only applies worker
//! events, and results from superseded refresh generations are ignored. This
//! module never writes, syncs, deletes, or executes a skill.

use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use async_channel::{Receiver, Sender};
use vibecheck_diagnostics::{
    EcosystemContext, SkillInventory, SkillRecord, SkillScanIssue, SkillSourceKind, SkillStatus,
    scan_skills,
};
use vibecheck_infrastructure::Redactor;

/// Blocking scan seam. Called only on a controller worker thread.
pub trait SkillsBackend: Send + Sync + 'static {
    fn scan(&self) -> Result<SkillInventory, String>;
}

/// Production backend: read-only scan over the process path environment.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessSkillsBackend;

impl SkillsBackend for ProcessSkillsBackend {
    fn scan(&self) -> Result<SkillInventory, String> {
        Ok(scan_skills(&EcosystemContext::from_process()))
    }
}

/// Visible lifecycle phase of the Skills page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SkillsPhase {
    #[default]
    Idle,
    Loading,
    Ready,
    Failed,
}

impl SkillsPhase {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Idle => "等待扫描",
            Self::Loading => "正在扫描",
            Self::Ready => "扫描完成",
            Self::Failed => "扫描失败",
        }
    }
}

/// Events sent from a Skills scan worker to the UI thread.
#[derive(Clone, Debug, PartialEq)]
pub enum SkillsEvent {
    Loaded {
        run_id: u64,
        inventory: SkillInventory,
    },
    Failed {
        run_id: u64,
        message: String,
    },
}

impl SkillsEvent {
    pub fn run_id(&self) -> u64 {
        match self {
            Self::Loaded { run_id, .. } | Self::Failed { run_id, .. } => *run_id,
        }
    }
}

/// Synchronous acknowledgement returned when a scan worker was spawned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillsRunStart {
    pub run_id: u64,
}

/// Synchronous reason a scan could not be started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillsStartError {
    SpawnFailed(String),
}

impl std::fmt::Display for SkillsStartError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SpawnFailed(error) => write!(
                formatter,
                "无法启动技能扫描后台任务：{error}。当前显示的内容保持不变，请稍后重试。"
            ),
        }
    }
}

impl std::error::Error for SkillsStartError {}

struct SkillsLifecycle {
    next_run_id: u64,
}

struct SkillsShared {
    backend: Arc<dyn SkillsBackend>,
    sender: Sender<SkillsEvent>,
    lifecycle: Mutex<SkillsLifecycle>,
}

/// Cloneable worker controller. Clones share one generation counter and
/// event channel. Refreshing does not wait for an older scan: the newest
/// accepted run id wins and older worker events are ignored by the state.
#[derive(Clone)]
pub struct SkillsController {
    shared: Arc<SkillsShared>,
}

impl SkillsController {
    /// Creates a controller over an injected backend and the receiver the UI
    /// event task must consume.
    pub fn new(backend: Arc<dyn SkillsBackend>) -> (Self, Receiver<SkillsEvent>) {
        let (sender, receiver) = async_channel::unbounded();
        let controller = Self {
            shared: Arc::new(SkillsShared {
                backend,
                sender,
                lifecycle: Mutex::new(SkillsLifecycle { next_run_id: 1 }),
            }),
        };
        (controller, receiver)
    }

    /// Production wiring over the real current-user filesystem scanner.
    pub fn production() -> (Self, Receiver<SkillsEvent>) {
        Self::new(Arc::new(ProcessSkillsBackend))
    }

    /// Spawns one read-only scan generation on a named background thread.
    pub fn start_refresh(&self) -> Result<SkillsRunStart, SkillsStartError> {
        let run_id = {
            let mut lifecycle = lock_unpoisoned(&self.shared.lifecycle);
            let run_id = lifecycle.next_run_id;
            lifecycle.next_run_id = lifecycle.next_run_id.wrapping_add(1).max(1);
            run_id
        };
        let shared = Arc::clone(&self.shared);
        let started = thread::Builder::new()
            .name(format!("vibecheck-skills-{run_id}"))
            .spawn(move || run_scan_worker(shared, run_id));
        match started {
            Ok(_handle) => Ok(SkillsRunStart { run_id }),
            Err(error) => Err(SkillsStartError::SpawnFailed(error.to_string())),
        }
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn run_scan_worker(shared: Arc<SkillsShared>, run_id: u64) {
    let outcome = catch_unwind(AssertUnwindSafe(|| shared.backend.scan()));
    let event = match outcome {
        Ok(Ok(inventory)) => SkillsEvent::Loaded {
            run_id,
            inventory: redact_inventory(&Redactor::new(), &inventory),
        },
        Ok(Err(message)) if !message.trim().is_empty() => SkillsEvent::Failed {
            run_id,
            message: message.trim().to_owned(),
        },
        Ok(Err(_)) => SkillsEvent::Failed {
            run_id,
            message: "技能扫描未能完成，未返回可显示的原因；当前显示的内容保持不变，请稍后重试。"
                .to_owned(),
        },
        Err(_) => SkillsEvent::Failed {
            run_id,
            message: "技能扫描发生内部异常，本次未更新结果；当前显示的内容保持不变，请稍后重试。"
                .to_owned(),
        },
    };
    let _ = shared.sender.try_send(event);
}

/// Pure UI-facing Skills page state. Only the UI thread mutates this value.
#[derive(Clone, Debug, Default)]
pub struct SkillsState {
    run_id: Option<u64>,
    phase: SkillsPhase,
    inventory: Option<SkillInventory>,
    error: Option<String>,
    expanded: BTreeSet<String>,
}

impl SkillsState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn phase(&self) -> SkillsPhase {
        self.phase
    }

    pub fn inventory(&self) -> Option<&SkillInventory> {
        self.inventory.as_ref()
    }

    pub fn skills(&self) -> &[SkillRecord] {
        self.inventory
            .as_ref()
            .map(|inventory| inventory.skills.as_slice())
            .unwrap_or(&[])
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn is_loading(&self) -> bool {
        self.phase == SkillsPhase::Loading
    }

    pub fn latest_run_id(&self) -> Option<u64> {
        self.run_id
    }

    /// Accepts a newly spawned run if its generation is newer than the
    /// displayed one. A manual refresh supersedes a still-running older scan
    /// while keeping the last valid inventory visible during the refresh.
    pub fn begin_run(&mut self, start: &SkillsRunStart) -> bool {
        if self.run_id.is_some_and(|current| start.run_id <= current) {
            return false;
        }
        self.run_id = Some(start.run_id);
        self.phase = SkillsPhase::Loading;
        self.error = None;
        true
    }

    /// Records a synchronous worker-spawn failure without inventing results.
    pub fn record_start_error(&mut self, message: impl Into<String>) -> bool {
        let message = message.into();
        if self.phase == SkillsPhase::Failed && self.error.as_deref() == Some(message.as_str()) {
            return false;
        }
        self.phase = SkillsPhase::Failed;
        self.error = Some(message);
        true
    }

    /// Applies one worker event. Only a terminal event for the newest active
    /// loading generation is accepted; stale or duplicate events are ignored.
    pub fn apply_event(&mut self, event: &SkillsEvent) -> bool {
        if self.phase != SkillsPhase::Loading || self.run_id != Some(event.run_id()) {
            return false;
        }
        match event {
            SkillsEvent::Loaded { inventory, .. } => {
                self.inventory = Some(inventory.clone());
                self.error = None;
                self.phase = SkillsPhase::Ready;
                true
            }
            SkillsEvent::Failed { message, .. } => {
                // Keep any last valid inventory; the error banner explains
                // that the scan failed and the previous result is still shown.
                self.error = Some(message.clone());
                self.phase = SkillsPhase::Failed;
                true
            }
        }
    }

    pub fn is_details_open(&self, key: &str) -> bool {
        self.expanded.contains(key)
    }

    /// Toggles expandable details for one skill. Callers pass a stable key
    /// such as the de-duplicated physical directory path.
    pub fn toggle_details(&mut self, key: &str) -> bool {
        if !self.expanded.remove(key) {
            self.expanded.insert(key.to_owned());
        }
        true
    }
}

/// Simplified Chinese status label for a skill record.
pub fn skill_status_label(status: SkillStatus) -> &'static str {
    match status {
        SkillStatus::Valid => "有效",
        SkillStatus::Warning => "警告",
        SkillStatus::Invalid => "无效",
    }
}

/// Human-readable source kind label.
pub fn skill_source_label(kind: SkillSourceKind) -> &'static str {
    match kind {
        SkillSourceKind::Shared => "共享技能",
        SkillSourceKind::Agent => "Agent 专属",
    }
}

/// Friendly display name for a stable ecosystem agent id; unknown ids stay as
/// the engine emitted them instead of being hidden.
pub fn agent_label(id: &str) -> &str {
    match id {
        "codex" => "Codex CLI",
        "claude" => "Claude Code",
        "gemini" => "Gemini CLI",
        "opencode" => "OpenCode",
        "cursor" => "Cursor",
        "copilot" => "GitHub Copilot CLI",
        "qwen" => "Qwen Code",
        "kimi" => "Kimi Code",
        "droid" => "Factory Droid",
        "zcode" => "ZCode",
        "dsh" => "DeepSeek Harness",
        "trae" => "Trae",
        "vscode" => "Visual Studio Code",
        "claude-desktop" => "Claude Desktop",
        _ => id,
    }
}

/// Applies the platform's shared credential redactor before an untrusted skill
/// description is put into a UI model. Ordinary prose is preserved.
pub fn redact_description(raw: &str) -> String {
    Redactor::new().redact(raw)
}

/// Redacts every untrusted string before an inventory crosses from the
/// scan worker into UI-visible state. Descriptions and warnings alone are not
/// enough: a forged skill name, directory name, or scan issue can also contain
/// a credential-shaped value. Counts, statuses and ordinary prose are kept.
fn redact_inventory(redactor: &Redactor, inventory: &SkillInventory) -> SkillInventory {
    SkillInventory {
        schema_version: redactor.redact(&inventory.schema_version),
        generated_at: redactor.redact(&inventory.generated_at),
        home: redactor.redact(&inventory.home),
        roots_scanned: inventory.roots_scanned,
        shared_roots: inventory
            .shared_roots
            .iter()
            .map(|root| redactor.redact(root))
            .collect(),
        skills: inventory
            .skills
            .iter()
            .map(|skill| SkillRecord {
                name: redactor.redact(&skill.name),
                description: redactor.redact(&skill.description),
                directory_path: redactor.redact(&skill.directory_path),
                skill_file_path: redactor.redact(&skill.skill_file_path),
                root: redactor.redact(&skill.root),
                source_kind: skill.source_kind,
                agent_ids: skill
                    .agent_ids
                    .iter()
                    .map(|agent_id| redactor.redact(agent_id))
                    .collect(),
                status: skill.status,
                warnings: skill
                    .warnings
                    .iter()
                    .map(|warning| redactor.redact(warning))
                    .collect(),
            })
            .collect(),
        issues: inventory
            .issues
            .iter()
            .map(|issue| SkillScanIssue {
                root: redactor.redact(&issue.root),
                message: redactor.redact(&issue.message),
            })
            .collect(),
        summary: inventory.summary.clone(),
    }
}
