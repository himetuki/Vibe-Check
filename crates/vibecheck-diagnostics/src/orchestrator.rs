//! Thread-safe diagnostic orchestration with transactional snapshots.
//!
//! Checkers run serially in registration order on the caller's thread. A run
//! computes into a private result vector and only publishes it after every
//! checker has completed without cancellation. Checker panics and malformed
//! results are isolated as failed items rather than escaping or corrupting the
//! committed snapshot.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard};

use vibecheck_core::{
    CancellationToken, DiagnosticCategory, DiagnosticCheckOutput, DiagnosticChecker,
    DiagnosticGroup, DiagnosticIssue, DiagnosticProgress, DiagnosticResult, DiagnosticSnapshot,
    DiagnosticStatus, IssueSeverity, OrchestratorError, SCOPE_FULL, single_scope,
};

/// Scope identifier used when a selected subset of checkers is rerun as one
/// transactional batch (for example all built-in Coding tool checkers).
pub const SCOPE_TOOLS: &str = "tools";

/// Metadata-safe description of one registered checker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredChecker {
    pub id: String,
    pub name: String,
    pub category: DiagnosticCategory,
}

struct OrchestratorInner {
    checkers: Vec<Arc<dyn DiagnosticChecker>>,
    current: Mutex<Option<DiagnosticSnapshot>>,
    /// Serializes whole runs so single-item updates cannot overwrite a full run
    /// with a stale base and concurrent full runs never interleave commits.
    run_gate: Mutex<()>,
}

/// Cloneable, `Send + Sync` diagnostic orchestrator.
#[derive(Clone)]
pub struct DiagnosticOrchestrator {
    inner: Arc<OrchestratorInner>,
}

impl DiagnosticOrchestrator {
    /// Registers checkers in stable order, keeping the first registration for a
    /// duplicate checker identifier.
    pub fn new(checkers: Vec<Arc<dyn DiagnosticChecker>>) -> Self {
        let mut seen = HashSet::new();
        let checkers = checkers
            .into_iter()
            .filter(|checker| seen.insert(checker.id().to_owned()))
            .collect();
        Self {
            inner: Arc::new(OrchestratorInner {
                checkers,
                current: Mutex::new(None),
                run_gate: Mutex::new(()),
            }),
        }
    }

    /// Returns the most recently committed snapshot, if any.
    pub fn current_snapshot(&self) -> Option<DiagnosticSnapshot> {
        lock_unpoisoned(&self.inner.current).clone()
    }

    /// Returns registered checkers in stable display/execution order.
    pub fn registered_checkers(&self) -> Vec<RegisteredChecker> {
        self.inner
            .checkers
            .iter()
            .map(|checker| RegisteredChecker {
                id: checker.id().to_owned(),
                name: checker.name().to_owned(),
                category: checker.category(),
            })
            .collect()
    }

    /// Returns whether a checker id is registered.
    pub fn has_checker(&self, checker_id: &str) -> bool {
        self.inner
            .checkers
            .iter()
            .any(|checker| checker.id() == checker_id)
    }

    /// Runs every checker serially in registration order.
    ///
    /// `progress` is called before each checker with the number already
    /// completed. Cancellation is checked before/after the callback, after each
    /// checker, and before commit. A cancelled run returns
    /// [`OrchestratorError::Cancelled`] and leaves the current snapshot untouched.
    pub fn run_all<F>(
        &self,
        mut progress: F,
        cancel: &CancellationToken,
    ) -> Result<DiagnosticSnapshot, OrchestratorError>
    where
        F: FnMut(&DiagnosticProgress),
    {
        if cancel.is_cancelled() {
            return Err(OrchestratorError::Cancelled);
        }
        let _gate = lock_unpoisoned(&self.inner.run_gate);
        if cancel.is_cancelled() {
            return Err(OrchestratorError::Cancelled);
        }

        let total = self.inner.checkers.len();
        let mut results = Vec::with_capacity(total);
        let mut mcp_report = None;
        for (index, checker) in self.inner.checkers.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(OrchestratorError::Cancelled);
            }
            let item = DiagnosticProgress {
                completed: index,
                total,
                checker_id: checker.id().to_owned(),
                name: checker.name().to_owned(),
            };
            progress(&item);
            if cancel.is_cancelled() {
                return Err(OrchestratorError::Cancelled);
            }

            let output = execute_checker(checker.as_ref(), cancel)?;
            if cancel.is_cancelled() {
                return Err(OrchestratorError::Cancelled);
            }
            if checker.provides_mcp_report() {
                mcp_report = output.mcp_report;
            }
            results.push(output.result);
        }
        if cancel.is_cancelled() {
            return Err(OrchestratorError::Cancelled);
        }

        let snapshot = DiagnosticSnapshot::new(SCOPE_FULL, results).with_mcp_report(mcp_report);
        *lock_unpoisoned(&self.inner.current) = Some(snapshot.clone());
        Ok(snapshot)
    }

    /// Reruns one checker without a progress callback. The current snapshot is
    /// used as the base; without an existing snapshot the result starts a new
    /// single-item snapshot.
    pub fn run_checker(
        &self,
        checker_id: &str,
        cancel: &CancellationToken,
    ) -> Result<DiagnosticSnapshot, OrchestratorError> {
        self.run_checker_with_progress(checker_id, |_| {}, cancel)
    }

    /// Reruns one checker, preserving every other result in order.
    ///
    /// The matching result is replaced in place (or appended when absent) and
    /// any legacy duplicates of that id are removed. Scope is
    /// `single:<checker_id>` and commit is transactional like [`Self::run_all`].
    pub fn run_checker_with_progress<F>(
        &self,
        checker_id: &str,
        mut progress: F,
        cancel: &CancellationToken,
    ) -> Result<DiagnosticSnapshot, OrchestratorError>
    where
        F: FnMut(&DiagnosticProgress),
    {
        if cancel.is_cancelled() {
            return Err(OrchestratorError::Cancelled);
        }
        let _gate = lock_unpoisoned(&self.inner.run_gate);
        if cancel.is_cancelled() {
            return Err(OrchestratorError::Cancelled);
        }

        let checker = self
            .inner
            .checkers
            .iter()
            .find(|checker| checker.id() == checker_id)
            .ok_or_else(|| OrchestratorError::UnknownChecker(checker_id.to_owned()))?;
        let (existing_results, mut retained_mcp_report) = self
            .current_snapshot()
            .map(|snapshot| (snapshot.results, snapshot.mcp_report))
            .unwrap_or_default();

        let item = DiagnosticProgress {
            completed: 0,
            total: 1,
            checker_id: checker.id().to_owned(),
            name: checker.name().to_owned(),
        };
        progress(&item);
        if cancel.is_cancelled() {
            return Err(OrchestratorError::Cancelled);
        }
        let output = execute_checker(checker.as_ref(), cancel)?;
        if cancel.is_cancelled() {
            return Err(OrchestratorError::Cancelled);
        }
        if checker.provides_mcp_report() {
            retained_mcp_report = output.mcp_report;
        }
        let new_result = output.result;

        let mut replaced = false;
        let mut results = Vec::with_capacity(existing_results.len() + 1);
        for result in existing_results {
            if result.id == checker.id() {
                if !replaced {
                    results.push(new_result.clone());
                    replaced = true;
                }
            } else {
                results.push(result);
            }
        }
        if !replaced {
            results.push(new_result);
        }

        let snapshot = DiagnosticSnapshot::new(single_scope(checker.id()), results)
            .with_mcp_report(retained_mcp_report);
        *lock_unpoisoned(&self.inner.current) = Some(snapshot.clone());
        Ok(snapshot)
    }

    /// Reruns a selected subset of registered checkers as one transactional
    /// batch. This is the same engine used by [`Self::run_all`] and
    /// [`Self::run_checker_with_progress`]; no separate scheduler is created.
    ///
    /// The current snapshot is the base. Every selected checker executes in
    /// the supplied order and its fresh result replaces the previous entry in
    /// place (legacy duplicates of that id are removed). Selected checkers
    /// that are not present yet are appended in selection order. All ids are
    /// validated before the first checker runs. The committed snapshot uses
    /// [`SCOPE_TOOLS`]; cancellation and unknown ids never publish partial
    /// updates. Checker panics are isolated exactly like the other run modes.
    pub fn run_checkers<F>(
        &self,
        checker_ids: &[String],
        mut progress: F,
        cancel: &CancellationToken,
    ) -> Result<DiagnosticSnapshot, OrchestratorError>
    where
        F: FnMut(&DiagnosticProgress),
    {
        if cancel.is_cancelled() {
            return Err(OrchestratorError::Cancelled);
        }
        let _gate = lock_unpoisoned(&self.inner.run_gate);
        if cancel.is_cancelled() {
            return Err(OrchestratorError::Cancelled);
        }
        if checker_ids.is_empty() {
            return Err(OrchestratorError::Internal(
                "没有选择任何检查项。".to_owned(),
            ));
        }

        let mut selected: Vec<Arc<dyn DiagnosticChecker>> = Vec::new();
        let mut selected_ids = HashSet::new();
        for checker_id in checker_ids {
            let checker = self
                .inner
                .checkers
                .iter()
                .find(|checker| checker.id() == checker_id)
                .ok_or_else(|| OrchestratorError::UnknownChecker(checker_id.clone()))?;
            if selected_ids.insert(checker_id.clone()) {
                selected.push(Arc::clone(checker));
            }
        }

        let total = selected.len();
        let (existing_results, mut retained_mcp_report) = self
            .current_snapshot()
            .map(|snapshot| (snapshot.results, snapshot.mcp_report))
            .unwrap_or_default();
        let mut fresh_results: Vec<(String, DiagnosticResult)> = Vec::with_capacity(total);
        for (index, checker) in selected.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(OrchestratorError::Cancelled);
            }
            let item = DiagnosticProgress {
                completed: index,
                total,
                checker_id: checker.id().to_owned(),
                name: checker.name().to_owned(),
            };
            progress(&item);
            if cancel.is_cancelled() {
                return Err(OrchestratorError::Cancelled);
            }
            let output = execute_checker(checker.as_ref(), cancel)?;
            if cancel.is_cancelled() {
                return Err(OrchestratorError::Cancelled);
            }
            if checker.provides_mcp_report() {
                retained_mcp_report = output.mcp_report;
            }
            fresh_results.push((checker.id().to_owned(), output.result));
        }
        if cancel.is_cancelled() {
            return Err(OrchestratorError::Cancelled);
        }

        let mut results = Vec::with_capacity(existing_results.len() + fresh_results.len());
        let mut emitted: HashSet<String> = HashSet::new();
        for result in existing_results {
            if let Some((_, fresh)) = fresh_results.iter().find(|(id, _)| id == &result.id) {
                if emitted.insert(result.id.clone()) {
                    results.push(fresh.clone());
                }
            } else {
                results.push(result);
            }
        }
        for (id, fresh) in fresh_results {
            if emitted.insert(id.clone()) {
                results.push(fresh);
            }
        }

        let snapshot =
            DiagnosticSnapshot::new(SCOPE_TOOLS, results).with_mcp_report(retained_mcp_report);
        *lock_unpoisoned(&self.inner.current) = Some(snapshot.clone());
        Ok(snapshot)
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn execute_checker(
    checker: &dyn DiagnosticChecker,
    cancel: &CancellationToken,
) -> Result<DiagnosticCheckOutput, OrchestratorError> {
    let outcome = catch_unwind(AssertUnwindSafe(|| checker.check_with_report(cancel)));
    if cancel.is_cancelled() {
        return Err(OrchestratorError::Cancelled);
    }
    match outcome {
        Ok(output) => Ok(normalize_output(checker, output)),
        Err(_) => Ok(DiagnosticCheckOutput::result_only(panic_result(checker))),
    }
}

fn normalize_output(
    checker: &dyn DiagnosticChecker,
    output: DiagnosticCheckOutput,
) -> DiagnosticCheckOutput {
    let result = output.result;
    let mut problems = Vec::new();
    if result.id != checker.id() {
        problems.push("Id 与注册信息不一致");
    }
    if result.name != checker.name() {
        problems.push("名称与注册信息不一致");
    }
    if result.category != checker.category() {
        problems.push("分类与注册信息不一致");
    }
    if result
        .metadata
        .get("cancelled")
        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
    {
        problems.push("未收到取消信号却返回了取消标记");
    }
    if problems.is_empty() {
        DiagnosticCheckOutput {
            result,
            mcp_report: output.mcp_report,
        }
    } else {
        DiagnosticCheckOutput::result_only(anomaly_result(checker, &problems))
    }
}

fn anomaly_result(checker: &dyn DiagnosticChecker, problems: &[&str]) -> DiagnosticResult {
    let mut result = failed_shell(
        checker,
        "orchestrator.invalid_result",
        "invalid_result",
        format!("{} 的结果格式异常，未采用不可信字段。", checker.name()),
        format!(
            "编排器发现检查器返回的结果与注册契约不一致：{}。为避免污染快照，本次结果已标记为失败；异常字段已被丢弃，不包含原始环境值或内部错误堆栈。这不代表对应软件未安装。",
            problems.join("；")
        ),
        "检查器返回了无效结果，本次未形成有效检查结论。",
        Some("请稍后重新检查该项；若持续异常，请重启 VibeCheck。"),
    );
    result
        .metadata
        .insert("failure_kind".to_owned(), "invalid_result".to_owned());
    result
        .metadata
        .insert("isolated_by".to_owned(), "orchestrator".to_owned());
    result
}

fn panic_result(checker: &dyn DiagnosticChecker) -> DiagnosticResult {
    let mut result = failed_shell(
        checker,
        "orchestrator.checker_panic",
        "checker_panic",
        format!("{} 检查异常，未生成有效结论。", checker.name()),
        "检查器执行时发生内部异常，编排器已隔离本次失败并继续执行其它检查项。这不代表对应软件未安装，也不包含原始环境值、panic 内容或错误堆栈。"
            .to_owned(),
        "检查器内部异常已被隔离，本次未形成有效检查结论。",
        Some("请稍后重新检查该项；若持续异常，请重启 VibeCheck 并检查安全软件是否拦截检查进程。"),
    );
    result
        .metadata
        .insert("failure_kind".to_owned(), "checker_panic".to_owned());
    result
        .metadata
        .insert("isolated_by".to_owned(), "orchestrator".to_owned());
    result
}

fn failed_shell(
    checker: &dyn DiagnosticChecker,
    issue_code: &str,
    method: &str,
    summary: String,
    details: String,
    message: &str,
    recommendation: Option<&str>,
) -> DiagnosticResult {
    let mut result = DiagnosticResult::new(
        checker.id(),
        checker.name(),
        checker.category(),
        fallback_group(checker.category(), checker.id()),
    );
    result.status = DiagnosticStatus::Failed;
    result.summary = summary;
    result.details = Some(details);
    result.check_method = format!("诊断编排器异常隔离（{method}）");
    result.explanation =
        "该结果由诊断编排器在检查器异常时生成，不代表软件未安装，也不会自动修复系统。".to_owned();
    result.issues = vec![DiagnosticIssue {
        code: issue_code.to_owned(),
        title: format!("{} 检查异常", checker.name()),
        message: message.to_owned(),
        severity: IssueSeverity::High,
        recommendation: recommendation.map(str::to_owned),
    }];
    result
}

fn fallback_group(category: DiagnosticCategory, checker_id: &str) -> DiagnosticGroup {
    match category {
        DiagnosticCategory::System => DiagnosticGroup::SystemBasics,
        DiagnosticCategory::Environment => {
            if checker_id.starts_with("aux.") {
                DiagnosticGroup::DevelopmentAuxiliary
            } else {
                DiagnosticGroup::DevelopmentEnvironment
            }
        }
        DiagnosticCategory::CodingTools => DiagnosticGroup::CodingTools,
        DiagnosticCategory::Mcp => DiagnosticGroup::Mcp,
    }
}
