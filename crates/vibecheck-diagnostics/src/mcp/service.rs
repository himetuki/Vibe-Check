//! Thread-safe MCP analysis state and aggregate diagnostic checker.
//!
//! This module never imports or stores a process runner and never starts an
//! MCP server. The checker reads one atomic clone of the service state and
//! returns both the aggregate result and the exact privacy-safe report that
//! produced it, so snapshots cannot mix two analyses.

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use vibecheck_core::{
    CancellationToken, DiagnosticCategory, DiagnosticCheckOutput, DiagnosticChecker,
    DiagnosticGroup, DiagnosticIssue, DiagnosticResult, DiagnosticStatus, IssueSeverity,
    MCP_CONFIG_CHECKER_ID, MCP_CONFIG_CHECKER_NAME, MCP_CONFIG_WEIGHT, MCP_OFFICIAL_URL,
    MCP_STATIC_BOUNDARY_ZH, MCP_STATIC_CHECK_METHOD_ZH, McpCheck, McpCheckOutcome,
    McpDiagnosticReport, mcp_static_faq,
};

use super::analyzer::analyze_known_file_with_dependencies;
use super::discovery::discover_candidates;
use super::{
    DEFAULT_MCP_CONFIG_MAX_BYTES, McpAnalysisError, McpEnvironmentProbe, SystemEnvironmentProbe,
};
use crate::ecosystem::McpConfigFormat;
use crate::process::{ExecutableResolver, SystemExecutableResolver};

#[derive(Clone, Default)]
struct ServiceState {
    selected_path: Option<PathBuf>,
    latest_report: Option<McpDiagnosticReport>,
}

/// Consistent copy of the service's selected path and latest report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct McpDiagnosticsState {
    pub selected_path: Option<PathBuf>,
    pub latest_report: Option<McpDiagnosticReport>,
}

struct ServiceInner {
    resolver: Arc<dyn ExecutableResolver>,
    environment: Arc<dyn McpEnvironmentProbe>,
    max_config_bytes: usize,
    state: RwLock<ServiceState>,
}

/// Cloneable, thread-safe MCP static analysis service.
///
/// `analyze_file` reads a deliberately selected file, updates the selected
/// path and latest report together, and returns the report. Parse and schema
/// failures are represented as `Ok(FailedReport)`; I/O, size, UTF-8, and
/// cancellation failures return `Err` and leave the previous state untouched.
#[derive(Clone)]
pub struct McpDiagnosticsService {
    inner: Arc<ServiceInner>,
}

impl McpDiagnosticsService {
    /// Creates a service using the real read-only filesystem/PATH resolver and
    /// process-environment existence probe, with a 2 MiB configuration limit.
    pub fn new() -> Self {
        Self::with_dependencies(
            Arc::new(SystemExecutableResolver::new()),
            Arc::new(SystemEnvironmentProbe),
            DEFAULT_MCP_CONFIG_MAX_BYTES,
        )
    }

    /// Creates a service with injected read-only dependencies and a byte cap.
    pub fn with_dependencies(
        resolver: Arc<dyn ExecutableResolver>,
        environment: Arc<dyn McpEnvironmentProbe>,
        max_config_bytes: usize,
    ) -> Self {
        Self {
            inner: Arc::new(ServiceInner {
                resolver,
                environment,
                max_config_bytes,
                state: RwLock::new(ServiceState::default()),
            }),
        }
    }

    /// Analyzes one explicitly selected file and atomically updates selection.
    ///
    /// Syntax and structural errors produce a `Failed` report and update state
    /// because they are diagnostic outcomes. Read/size/UTF-8/cancellation
    /// errors return `Err` without replacing the previously valid state.
    pub fn analyze_file<P: AsRef<Path>>(
        &self,
        path: P,
        cancel: Option<&CancellationToken>,
    ) -> Result<McpDiagnosticReport, McpAnalysisError> {
        self.analyze_known_file(path, None, cancel)
    }

    /// Analyzes one explicitly selected file with an optional format hint and
    /// atomically updates selection. `None` auto-detects `.toml`/known shapes;
    /// standard JSON behavior is unchanged. Syntax/shape/unsupported-format
    /// failures produce `Ok(Failed report)` and update state just like JSON
    /// syntax failures. Read/size/UTF-8/cancellation errors return `Err` and
    /// leave the previous state untouched.
    pub fn analyze_known_file<P: AsRef<Path>>(
        &self,
        path: P,
        format_hint: Option<McpConfigFormat>,
        cancel: Option<&CancellationToken>,
    ) -> Result<McpDiagnosticReport, McpAnalysisError> {
        let path = path.as_ref();
        if is_cancelled(cancel) {
            return Err(McpAnalysisError::Cancelled);
        }
        let report = analyze_known_file_with_dependencies(
            path,
            format_hint,
            self.inner.resolver.as_ref(),
            self.inner.environment.as_ref(),
            self.inner.max_config_bytes,
            cancel,
        )?;
        if is_cancelled(cancel) {
            return Err(McpAnalysisError::Cancelled);
        }
        {
            let mut state = write_lock(&self.inner.state);
            state.selected_path = Some(path.to_path_buf());
            state.latest_report = Some(report.clone());
        }
        Ok(report)
    }

    /// Returns the selected path and latest report from one read lock.
    pub fn state(&self) -> McpDiagnosticsState {
        let state = read_lock(&self.inner.state);
        McpDiagnosticsState {
            selected_path: state.selected_path.clone(),
            latest_report: state.latest_report.clone(),
        }
    }

    pub fn selected_path(&self) -> Option<PathBuf> {
        read_lock(&self.inner.state).selected_path.clone()
    }

    pub fn latest_report(&self) -> Option<McpDiagnosticReport> {
        read_lock(&self.inner.state).latest_report.clone()
    }

    pub fn last_analyzed_at(&self) -> Option<String> {
        read_lock(&self.inner.state)
            .latest_report
            .as_ref()
            .map(|report| report.analyzed_at.clone())
    }

    /// Clears the selection so subsequent checker runs report `Skipped`.
    pub fn clear_selection(&self) {
        let mut state = write_lock(&self.inner.state);
        state.selected_path = None;
        state.latest_report = None;
    }

    /// Convenience wrapper for the finite user-level candidate discovery.
    pub fn discover_candidates(&self) -> Vec<PathBuf> {
        discover_candidates()
    }
}

impl Default for McpDiagnosticsService {
    fn default() -> Self {
        Self::new()
    }
}

/// Aggregate `mcp.config` checker backed by a shared MCP service.
#[derive(Clone)]
pub struct McpDiagnosticChecker {
    service: McpDiagnosticsService,
}

impl McpDiagnosticChecker {
    /// Creates the checker; cloning the service shares the selected path and
    /// latest report between Task-10's controller and this checker.
    pub fn new(service: McpDiagnosticsService) -> Self {
        Self { service }
    }

    /// Creates the checker from an already shared service handle.
    pub fn from_shared(service: Arc<McpDiagnosticsService>) -> Self {
        Self {
            service: (*service).clone(),
        }
    }

    /// Borrows the underlying shared service.
    pub fn service(&self) -> &McpDiagnosticsService {
        &self.service
    }

    fn produce_output(&self, cancel: &CancellationToken) -> DiagnosticCheckOutput {
        if cancel.is_cancelled() {
            let mut result = base_result();
            result.status = DiagnosticStatus::Skipped;
            result.summary =
                format!("MCP 配置静态检查已取消，未形成结论。{MCP_STATIC_BOUNDARY_ZH}");
            result.explanation = format!(
                "检查在开始前已取消，未读取配置状态、未调用命令解析器、未执行任何命令；取消不会被当作通过。{MCP_STATIC_BOUNDARY_ZH}"
            );
            result
                .metadata
                .insert("cancelled".to_owned(), "true".to_owned());
            return DiagnosticCheckOutput {
                result,
                mcp_report: None,
            };
        }

        let state = self.service.state();
        match (state.selected_path, state.latest_report) {
            (Some(_), Some(report)) => DiagnosticCheckOutput {
                result: result_from_report(&report),
                mcp_report: Some(report),
            },
            (None, _) => DiagnosticCheckOutput {
                result: skipped_result(),
                mcp_report: None,
            },
            (Some(path), None) => {
                let mut result = base_result();
                result.status = DiagnosticStatus::Failed;
                result.summary = format!(
                    "已选择 MCP 配置文件，但缺少最近分析报告，未形成静态结论。{MCP_STATIC_BOUNDARY_ZH}"
                );
                result.explanation = format!(
                    "服务保存了配置路径但缺少对应报告，可能是内部状态不一致；VibeCheck 不会执行配置中的命令或参数。请重新分析配置文件。{MCP_STATIC_BOUNDARY_ZH}"
                );
                result.details = Some(format!("已选择的路径：{}", path.to_string_lossy()));
                result
                    .metadata
                    .insert("configured".to_owned(), "true".to_owned());
                DiagnosticCheckOutput {
                    result,
                    mcp_report: None,
                }
            }
        }
    }
}

impl DiagnosticChecker for McpDiagnosticChecker {
    fn id(&self) -> &str {
        MCP_CONFIG_CHECKER_ID
    }

    fn name(&self) -> &str {
        MCP_CONFIG_CHECKER_NAME
    }

    fn category(&self) -> DiagnosticCategory {
        DiagnosticCategory::Mcp
    }

    fn check(&self, cancel: &CancellationToken) -> DiagnosticResult {
        self.produce_output(cancel).result
    }

    fn check_with_report(&self, cancel: &CancellationToken) -> DiagnosticCheckOutput {
        self.produce_output(cancel)
    }

    fn provides_mcp_report(&self) -> bool {
        true
    }
}

fn base_result() -> DiagnosticResult {
    let mut result = DiagnosticResult::new(
        MCP_CONFIG_CHECKER_ID,
        MCP_CONFIG_CHECKER_NAME,
        DiagnosticCategory::Mcp,
        DiagnosticGroup::Mcp,
    );
    result.weight = MCP_CONFIG_WEIGHT;
    result.warning_credit = 0.5;
    result.is_optional = false;
    result.check_method = MCP_STATIC_CHECK_METHOD_ZH.to_owned();
    result.official_url = Some(MCP_OFFICIAL_URL.to_owned());
    result.faq = mcp_static_faq();
    result
        .metadata
        .insert("static_only".to_owned(), "true".to_owned());
    result.metadata.insert(
        "protocol_handshake_performed".to_owned(),
        "false".to_owned(),
    );
    result
        .metadata
        .insert("command_execution_performed".to_owned(), "false".to_owned());
    result
}

fn skipped_result() -> DiagnosticResult {
    let mut result = base_result();
    result.status = DiagnosticStatus::Skipped;
    result.summary = format!(
        "尚未选择 MCP 配置文件，未执行静态检查（未启动服务器、未握手）。{MCP_STATIC_BOUNDARY_ZH}"
    );
    result.details = None;
    result.explanation = format!(
        "未选择配置时不读取用户文件、不调用命令解析器，此项按 Skipped 处理，不计入得分分母，也不代表环境正常或异常。{MCP_STATIC_BOUNDARY_ZH}"
    );
    result.issues.clear();
    result
        .metadata
        .insert("configured".to_owned(), "false".to_owned());
    result
}

fn result_from_report(report: &McpDiagnosticReport) -> DiagnosticResult {
    let mut result = base_result();
    result.status = match report.status {
        McpCheckOutcome::Passed => DiagnosticStatus::Passed,
        McpCheckOutcome::Warning => DiagnosticStatus::Warning,
        McpCheckOutcome::Failed => DiagnosticStatus::Failed,
        McpCheckOutcome::Unknown => DiagnosticStatus::Unknown,
    };
    result.summary = ensure_static_boundary(&report.summary);
    result.explanation = ensure_static_boundary(&report.explanation);
    result.details = Some(render_report_details(report));
    result.issues = collect_issues(report);
    result.executable_path = None;
    result.detected_version = None;

    let passed = report
        .servers
        .iter()
        .filter(|server| server.status == McpCheckOutcome::Passed)
        .count();
    let warning = report
        .servers
        .iter()
        .filter(|server| server.status == McpCheckOutcome::Warning)
        .count();
    let failed = report
        .servers
        .iter()
        .filter(|server| server.status == McpCheckOutcome::Failed)
        .count();
    let argument_count_total: usize = report
        .servers
        .iter()
        .map(|server| server.argument_count)
        .sum();
    let env_name_count_total: usize = report
        .servers
        .iter()
        .map(|server| server.environment_variable_names.len())
        .sum();
    result
        .metadata
        .insert("configured".to_owned(), "true".to_owned());
    result
        .metadata
        .insert("config_path".to_owned(), report.config_path.clone());
    result
        .metadata
        .insert("analyzed_at".to_owned(), report.analyzed_at.clone());
    result
        .metadata
        .insert("server_count".to_owned(), report.servers.len().to_string());
    result
        .metadata
        .insert("passed_server_count".to_owned(), passed.to_string());
    result
        .metadata
        .insert("warning_server_count".to_owned(), warning.to_string());
    result
        .metadata
        .insert("failed_server_count".to_owned(), failed.to_string());
    result.metadata.insert(
        "argument_count_total".to_owned(),
        argument_count_total.to_string(),
    );
    result.metadata.insert(
        "environment_variable_name_count_total".to_owned(),
        env_name_count_total.to_string(),
    );
    result
}

fn ensure_static_boundary(text: &str) -> String {
    if text.contains(MCP_STATIC_BOUNDARY_ZH) {
        text.to_owned()
    } else if text.is_empty() {
        MCP_STATIC_BOUNDARY_ZH.to_owned()
    } else {
        format!("{text} {MCP_STATIC_BOUNDARY_ZH}")
    }
}

fn collect_issues(report: &McpDiagnosticReport) -> Vec<DiagnosticIssue> {
    let mut issues = Vec::new();
    for check in &report.file_checks {
        push_issue(&mut issues, None, check);
    }
    for server in &report.servers {
        for check in &server.checks {
            push_issue(&mut issues, Some(&server.name), check);
        }
    }
    issues
}

fn push_issue(issues: &mut Vec<DiagnosticIssue>, server: Option<&str>, check: &McpCheck) {
    let severity = match check.outcome {
        McpCheckOutcome::Failed => IssueSeverity::High,
        McpCheckOutcome::Warning => IssueSeverity::Medium,
        McpCheckOutcome::Passed | McpCheckOutcome::Unknown => return,
    };
    let title = match server {
        Some(name) => format!("{name}：{}", check.title),
        None => check.title.clone(),
    };
    issues.push(DiagnosticIssue {
        code: format!(
            "mcp.{}.{}",
            if server.is_some() { "server" } else { "file" },
            check.kind.code()
        ),
        title,
        message: check.explanation.clone(),
        severity,
        recommendation: check.recommendation.clone(),
    });
}

fn render_report_details(report: &McpDiagnosticReport) -> String {
    let mut lines = vec![
        format!("配置文件：{}", report.config_path),
        format!("分析时间：{}", report.analyzed_at),
        format!("总体状态：{}", report.status.label_zh()),
        format!("静态边界：{}", MCP_STATIC_BOUNDARY_ZH),
    ];
    lines.push("文件级检查：".to_owned());
    if report.file_checks.is_empty() {
        lines.push("- 无文件级检查项。".to_owned());
    }
    for check in &report.file_checks {
        lines.push(format_check_line(check));
    }
    if report.servers.is_empty() {
        lines.push("服务器：无".to_owned());
    } else {
        lines.push(format!("服务器（{} 个）：", report.servers.len()));
        for server in &report.servers {
            let command = server.command.as_deref().unwrap_or("（缺失或无效）");
            let environment = if server.environment_variable_names.is_empty() {
                "无".to_owned()
            } else {
                server.environment_variable_names.join("、")
            };
            lines.push(format!(
                "- {}｜状态：{}｜command：{}｜参数数量：{}｜env 名称：{}",
                server.name,
                server.status.label_zh(),
                command,
                server.argument_count,
                environment
            ));
            for check in &server.checks {
                lines.push(format!("  {}", format_check_line(check)));
            }
        }
    }
    lines.push(MCP_STATIC_BOUNDARY_ZH.to_owned());
    lines.join("\n")
}

fn format_check_line(check: &McpCheck) -> String {
    let mut line = format!(
        "- [{}] {}：{}",
        check.outcome.label_zh(),
        check.title,
        check.explanation
    );
    if let Some(recommendation) = &check.recommendation {
        line.push_str(&format!(" 建议：{recommendation}"));
    }
    line
}

fn is_cancelled(cancel: Option<&CancellationToken>) -> bool {
    cancel.is_some_and(CancellationToken::is_cancelled)
}

fn read_lock<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn write_lock<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
