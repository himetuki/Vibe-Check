//! Explicitly confirmed, non-scoring version probes for custom tools.
//!
//! Confirmation is represented by the opaque
//! [`ConfirmedCustomToolProbe`] capability from the core crate. Both planning
//! (static path lookup only) and probing require it. The convenience boolean
//! entry point returns `Skipped` immediately when unconfirmed and touches
//! neither resolver nor runner. A confirmed probe always resolves again, sends
//! the parsed arguments as independent argv through the audited
//! [`ProcessRunner`], and saves only a recognized version token, never raw
//! stdout/stderr.

mod arguments;
mod version;

pub use arguments::{
    CustomToolArgumentsError, CustomToolArgumentsErrorKind, tokenize_version_arguments,
};
pub use version::{CustomToolVersionSource, ParsedCustomToolVersion, parse_custom_tool_version};

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

use vibecheck_core::{
    CancellationToken, ConfirmedCustomToolProbe, CustomToolDefinition, CustomToolPlanStatus,
    CustomToolProbePlan, CustomToolValidationError, DiagnosticCategory, DiagnosticGroup,
    DiagnosticIssue, DiagnosticResult, DiagnosticStatus, FaqEntry, IssueSeverity,
};

use crate::process::{
    ExecutableResolver, ProcessRequest, ProcessRunner, SafeProcessRunner, SystemExecutableResolver,
};

/// Default timeout for one confirmed custom-tool version command.
pub const CUSTOM_TOOL_PROBE_TIMEOUT_MS: u64 = 8_000;
/// Maximum characters retained from each stream by the audited process runner.
pub const CUSTOM_TOOL_PROBE_MAX_OUTPUT_CHARS: usize = 4_096;

const MAX_ERROR_DISPLAY_CHARS: usize = 200;
const CHECK_METHOD: &str = "每次经用户明确确认后，先静态解析可执行入口，再以独立参数执行版本命令；普通程序不走 shell，批处理仅走既有安全白名单。";
const EXPLANATION: &str = "自定义工具属于可选检查，权重为 0，不计入核心评分或覆盖率。未确认时不会解析路径或启动进程；找到程序但版本命令非零、超时或输出无法识别时只说明无法验证版本，不代表未安装。";

/// Injectable probe service backed by the audited Task-01 resolver and runner.
///
/// `with_dependencies` is intended for deterministic tests and embedding.
/// `new` constructs `SystemExecutableResolver` and `SafeProcessRunner` sharing
/// the same resolver snapshot.
pub struct CustomToolProbeService {
    resolver: Arc<dyn ExecutableResolver>,
    runner: Arc<dyn ProcessRunner>,
    timeout_ms: u64,
}

impl CustomToolProbeService {
    /// Creates the production service with read-only PATH resolution and the
    /// audited process runner (including its batch-shim allowlist).
    pub fn new() -> Self {
        let resolver: Arc<dyn ExecutableResolver> = Arc::new(SystemExecutableResolver::new());
        let runner: Arc<dyn ProcessRunner> = Arc::new(SafeProcessRunner::with_shared_resolver(
            Arc::clone(&resolver),
        ));
        Self::with_dependencies(resolver, runner)
    }

    /// Creates a service with explicit resolver and runner dependencies.
    pub fn with_dependencies(
        resolver: Arc<dyn ExecutableResolver>,
        runner: Arc<dyn ProcessRunner>,
    ) -> Self {
        Self {
            resolver,
            runner,
            timeout_ms: CUSTOM_TOOL_PROBE_TIMEOUT_MS,
        }
    }

    /// Overrides the per-probe timeout in milliseconds (minimum 1 ms).
    pub fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = timeout_ms.max(1);
        self
    }

    /// Returns the timeout applied to confirmed probes.
    pub fn timeout_ms(&self) -> u64 {
        self.timeout_ms
    }

    /// Creates a one-definition confirmation capability for the UI confirm click.
    ///
    /// The returned value snapshots a validated definition. It is intentionally
    /// neither cloneable nor serializable and must be created anew for each
    /// confirmed check.
    pub fn confirm(
        &self,
        definition: &CustomToolDefinition,
    ) -> Result<ConfirmedCustomToolProbe, CustomToolValidationError> {
        ConfirmedCustomToolProbe::confirm(definition)
    }

    /// Builds the static confirmation plan for an explicitly confirmed tool.
    ///
    /// This performs read-only executable lookup and argv parsing only; it
    /// never invokes the runner. Calling `plan` itself requires the opaque
    /// confirmation capability, so an unconfirmed caller cannot even trigger
    /// resolution through this API.
    pub fn plan(&self, confirmed: &ConfirmedCustomToolProbe) -> CustomToolProbePlan {
        let definition = confirmed.definition();
        let arguments = match tokenize_version_arguments(&definition.version_arguments) {
            Ok(arguments) => arguments,
            Err(error) => {
                return CustomToolProbePlan {
                    definition_id: definition.id.clone(),
                    name: definition.name.clone(),
                    command: definition.command.clone(),
                    arguments: Vec::new(),
                    executable_path: None,
                    status: CustomToolPlanStatus::InvalidArguments,
                    message: format!(
                        "版本参数格式无效：{error} 尚未解析命令，也不会启动任何进程。"
                    ),
                };
            }
        };

        let resolution = catch_unwind(AssertUnwindSafe(|| {
            self.resolver.resolve(&definition.command)
        }));
        match resolution {
            Ok(Some(path)) => CustomToolProbePlan {
                definition_id: definition.id.clone(),
                name: definition.name.clone(),
                command: definition.command.clone(),
                arguments,
                executable_path: Some(path.to_string_lossy().into_owned()),
                status: CustomToolPlanStatus::Ready,
                message: "已静态解析到可执行文件；尚未启动进程。确认执行时会重新解析，并使用逐个参数启动版本检查。".to_owned(),
            },
            Ok(None) => CustomToolProbePlan {
                definition_id: definition.id.clone(),
                name: definition.name.clone(),
                command: definition.command.clone(),
                arguments,
                executable_path: None,
                status: CustomToolPlanStatus::NotFound,
                message: "未找到该命令对应的现有可执行文件；不会启动任何进程。".to_owned(),
            },
            Err(_) => CustomToolProbePlan {
                definition_id: definition.id.clone(),
                name: definition.name.clone(),
                command: definition.command.clone(),
                arguments,
                executable_path: None,
                status: CustomToolPlanStatus::LookupFailed,
                message: "静态解析可执行文件时发生内部异常；不会启动任何进程。".to_owned(),
            },
        }
    }

    /// Probes a custom tool only when `confirmed` is explicitly true.
    ///
    /// `false` returns `Skipped` with the waiting-for-confirmation message
    /// before validation, resolution, or runner access. `true` validates and
    /// snapshots the definition, then performs the same confirmed probe as
    /// [`Self::probe_confirmed`]. UI code should prefer creating
    /// [`ConfirmedCustomToolProbe`] on the user's confirm click and calling
    /// `probe_confirmed`; this boolean entry is convenient for status checks.
    pub fn probe(
        &self,
        definition: &CustomToolDefinition,
        confirmed: bool,
        cancel: &CancellationToken,
    ) -> DiagnosticResult {
        if !confirmed {
            return waiting_for_confirmation(definition);
        }
        match ConfirmedCustomToolProbe::confirm(definition) {
            Ok(confirmation) => self.probe_confirmed(&confirmation, cancel),
            Err(error) => invalid_definition_result(definition, &error),
        }
    }

    /// Performs one explicitly confirmed, bounded, cancellable version probe.
    ///
    /// The definition snapshot inside `confirmed` is authoritative. Resolution
    /// is always repeated here rather than trusting a path supplied by the UI.
    /// Raw stdout/stderr are dropped after extracting at most one version token.
    pub fn probe_confirmed(
        &self,
        confirmed: &ConfirmedCustomToolProbe,
        cancel: &CancellationToken,
    ) -> DiagnosticResult {
        let definition = confirmed.definition();
        let mut result = base_result(definition);
        result
            .metadata
            .insert("confirmed".to_owned(), "true".to_owned());
        let timeout_ms = self.timeout_ms;

        if cancel.is_cancelled() {
            return finish_cancelled(
                result,
                None,
                "检查在开始前已取消，未解析路径，也未启动任何进程。",
                timeout_ms,
            );
        }

        let arguments = match tokenize_version_arguments(&definition.version_arguments) {
            Ok(arguments) => arguments,
            Err(error) => return finish_invalid_arguments(result, &error, timeout_ms),
        };
        result
            .metadata
            .insert("argument_count".to_owned(), arguments.len().to_string());

        let resolution = catch_unwind(AssertUnwindSafe(|| {
            self.resolver.resolve(&definition.command)
        }));
        if cancel.is_cancelled() {
            let path = match &resolution {
                Ok(Some(path)) => Some(path.as_path()),
                _ => None,
            };
            return finish_cancelled(
                result,
                path,
                "检查在静态解析可执行入口时被取消，没有启动任何进程，也未形成有效结论。",
                timeout_ms,
            );
        }
        let path = match resolution {
            Ok(Some(path)) => path,
            Ok(None) => return finish_not_found(result, timeout_ms),
            Err(_) => {
                return finish_failed(
                    result,
                    None,
                    "resolver_panic",
                    "可执行文件解析器内部异常，未能启动版本检查进程。",
                    None,
                    timeout_ms,
                );
            }
        };
        result.executable_path = Some(path.to_string_lossy().into_owned());

        if cancel.is_cancelled() {
            return finish_cancelled(
                result,
                Some(&path),
                "检查在启动进程前被取消，没有启动任何进程，也未形成有效结论。",
                timeout_ms,
            );
        }

        let request = ProcessRequest::new(path.clone())
            .args(arguments)
            .timeout_ms(timeout_ms)
            .max_output_chars(CUSTOM_TOOL_PROBE_MAX_OUTPUT_CHARS);
        let execution = catch_unwind(AssertUnwindSafe(|| self.runner.run(&request, cancel)));
        let execution = match execution {
            Ok(execution) => execution,
            Err(_) => {
                if cancel.is_cancelled() {
                    return finish_cancelled(
                        result,
                        Some(&path),
                        "检查在版本命令运行期间被取消，没有形成有效结论。",
                        timeout_ms,
                    );
                }
                return finish_failed(
                    result,
                    Some(&path),
                    "runner_panic",
                    "版本检查执行器内部异常，未能可靠取得结果。",
                    None,
                    timeout_ms,
                );
            }
        };

        if execution.cancelled || cancel.is_cancelled() {
            return finish_cancelled(
                result,
                Some(&path),
                "检查在版本命令运行期间被取消，已请求终止进程树，没有形成有效结论。",
                timeout_ms,
            );
        }

        if !execution.started {
            let runner_error = sanitize_optional(execution.error_message.as_deref());
            return finish_failed(
                result,
                Some(&path),
                "not_started",
                "无法启动版本检查进程（可能是路径失效、权限不足，或批处理参数未通过安全白名单）。",
                runner_error.as_deref(),
                timeout_ms,
            );
        }

        if let Some(error) = execution.error_message.as_deref() {
            let runner_error = sanitize_optional(Some(error));
            return finish_failed(
                result,
                Some(&path),
                "runner_error",
                "版本检查进程启动后发生基础设施异常，未能可靠取得结果。",
                runner_error.as_deref(),
                timeout_ms,
            );
        }

        if execution.timed_out {
            return finish_unknown(result, UnknownReason::Timeout { timeout_ms }, timeout_ms);
        }

        if execution.exit_code != Some(0) {
            return finish_unknown(
                result,
                UnknownReason::ExitCode(execution.exit_code),
                timeout_ms,
            );
        }

        match parse_custom_tool_version(&execution.stdout, &execution.stderr) {
            Some(parsed) => finish_passed(result, parsed, timeout_ms),
            None => finish_unknown(result, UnknownReason::UnrecognizedVersion, timeout_ms),
        }
    }
}

impl Default for CustomToolProbeService {
    fn default() -> Self {
        Self::new()
    }
}

fn base_result(definition: &CustomToolDefinition) -> DiagnosticResult {
    let display_name = display_name(definition);
    let display_id = if definition.id.trim().is_empty() {
        "invalid".to_owned()
    } else {
        sanitize_inline(&definition.id, 80)
    };
    let mut result = DiagnosticResult::new(
        format!("custom.{display_id}"),
        display_name,
        DiagnosticCategory::CodingTools,
        DiagnosticGroup::CodingTools,
    );
    result.weight = 0.0;
    result.is_optional = true;
    result.check_method = CHECK_METHOD.to_owned();
    result.explanation = EXPLANATION.to_owned();
    result.official_url = None;
    result.faq = vec![
        FaqEntry {
            question: "为什么自定义工具不影响健康度？".to_owned(),
            answer: "自定义工具只用于展示你主动发起的版本探测结果；它是可选检查，权重为 0，不计入核心评分或覆盖率。".to_owned(),
        },
        FaqEntry {
            question: "找到程序但无法验证版本，是否说明没有安装？".to_owned(),
            answer: "不是。版本命令非零退出、超时或输出无法识别时只表示无法验证版本；结果会保留已解析路径，不把它误报为未找到。".to_owned(),
        },
    ];
    result
        .metadata
        .insert("custom".to_owned(), "true".to_owned());
    result.metadata.insert("kind".to_owned(), "cli".to_owned());
    result
        .metadata
        .insert("definition_id".to_owned(), display_id);
    result
}

fn display_name(definition: &CustomToolDefinition) -> String {
    let cleaned = sanitize_inline(&definition.name, 80);
    if cleaned.is_empty() {
        "自定义工具".to_owned()
    } else {
        cleaned
    }
}

fn waiting_for_confirmation(definition: &CustomToolDefinition) -> DiagnosticResult {
    let mut result = base_result(definition);
    result.status = DiagnosticStatus::Skipped;
    result.detected_version = None;
    result.executable_path = None;
    result
        .metadata
        .insert("confirmed".to_owned(), "false".to_owned());
    result
        .metadata
        .insert("probe_state".to_owned(), "awaiting_confirmation".to_owned());
    result.summary = format!(
        "等待用户确认：尚未检查自定义工具 {}，未解析路径，未启动任何进程。",
        result.name
    );
    result.details = Some(
        "尚未执行探测。只有用户在确认层每次明确确认后，才会静态解析命令并启动版本检查进程；添加、加载、启动和列表刷新都不会自动探测。"
            .to_owned(),
    );
    result.issues.clear();
    result
}

fn invalid_definition_result(
    definition: &CustomToolDefinition,
    error: &CustomToolValidationError,
) -> DiagnosticResult {
    let mut result = base_result(definition);
    result.status = DiagnosticStatus::Failed;
    result.detected_version = None;
    result.executable_path = None;
    result
        .metadata
        .insert("confirmed".to_owned(), "true".to_owned());
    result
        .metadata
        .insert("failure_kind".to_owned(), "invalid_definition".to_owned());
    result.summary = format!(
        "自定义工具 {} 检查失败：定义无效，未解析路径，也未启动任何进程。",
        result.name
    );
    result.issues = vec![DiagnosticIssue {
        code: format!("{}.invalid_definition", result.id),
        title: "自定义工具定义无效".to_owned(),
        message: format!("{error} 未解析命令，也未启动任何进程。"),
        severity: IssueSeverity::Medium,
        recommendation: Some("请修正名称或命令后重新保存；VibeCheck 不会执行无效定义。".to_owned()),
    }];
    result.details = Some(format!(
        "定义校验失败：{error}\n未解析命令，也未启动任何进程。\n这是可选自定义检查，权重为 0，不影响核心评分。"
    ));
    result
}

fn finish_invalid_arguments(
    mut result: DiagnosticResult,
    error: &CustomToolArgumentsError,
    timeout_ms: u64,
) -> DiagnosticResult {
    result.status = DiagnosticStatus::Failed;
    result.detected_version = None;
    result.executable_path = None;
    result
        .metadata
        .insert("failure_kind".to_owned(), "invalid_arguments".to_owned());
    result.summary = format!(
        "自定义工具 {} 检查失败：版本参数格式无效，未解析路径，也未启动任何进程。",
        result.name
    );
    result.issues = vec![DiagnosticIssue {
        code: format!("{}.invalid_arguments", result.id),
        title: "版本参数格式无效".to_owned(),
        message: format!("{error} 未解析命令，也未启动任何进程。"),
        severity: IssueSeverity::Medium,
        recommendation: Some(
            "请检查双引号是否配对；双引号内可用 \\\" 表示字面引号、用 \\\\ 表示反斜杠。".to_owned(),
        ),
    }];
    result.details = Some(probe_details(
        &result,
        None,
        timeout_ms,
        &format!("版本参数解析失败：{error}"),
        None,
    ));
    result
}

fn finish_not_found(mut result: DiagnosticResult, timeout_ms: u64) -> DiagnosticResult {
    result.status = DiagnosticStatus::NotFound;
    result.detected_version = None;
    result.executable_path = None;
    result
        .metadata
        .insert("failure_kind".to_owned(), "not_found".to_owned());
    result.summary = format!(
        "未找到自定义工具 {} 的可执行入口；未启动任何版本检查进程。",
        result.name
    );
    result.issues = vec![DiagnosticIssue {
        code: format!("{}.not_found", result.id),
        title: "未找到自定义工具".to_owned(),
        message: format!(
            "当前只读的 PATH/显式路径解析没有找到 {} 的命令入口。这可能是命令名称有误，也可能是软件尚未安装或安装目录未加入 PATH；未启动任何进程。",
            result.name
        ),
        severity: IssueSeverity::Info,
        recommendation: Some(
            "请核对命令名称或填写可执行文件的完整路径；如果尚未安装，请通过软件官方渠道安装。VibeCheck 不会自动下载或安装。"
                .to_owned(),
        ),
    }];
    result.details = Some(probe_details(
        &result,
        None,
        timeout_ms,
        "静态解析未找到现有可执行文件，未启动任何进程。",
        None,
    ));
    result
}

fn finish_passed(
    mut result: DiagnosticResult,
    parsed: ParsedCustomToolVersion,
    timeout_ms: u64,
) -> DiagnosticResult {
    result.status = DiagnosticStatus::Passed;
    result.detected_version = Some(parsed.version.clone());
    result.metadata.insert(
        "version_source".to_owned(),
        parsed.source.as_str().to_owned(),
    );
    result
        .metadata
        .insert("exit_code".to_owned(), "0".to_owned());
    result.summary = format!(
        "自定义工具 {} 版本检查通过，检测到版本 {}。",
        result.name, parsed.version
    );
    result.issues.clear();
    result.details = Some(probe_details(
        &result,
        result.executable_path.as_deref().map(Path::new),
        timeout_ms,
        &format!(
            "退出码为 0；从{}识别到版本标记 {}。",
            source_label(parsed.source),
            parsed.version
        ),
        None,
    ));
    result
}

enum UnknownReason {
    Timeout { timeout_ms: u64 },
    ExitCode(Option<i32>),
    UnrecognizedVersion,
}

fn finish_unknown(
    mut result: DiagnosticResult,
    reason: UnknownReason,
    timeout_ms: u64,
) -> DiagnosticResult {
    let (failure_kind, outcome) = match reason {
        UnknownReason::Timeout { timeout_ms } => (
            "timeout",
            format!("版本检查超过 {timeout_ms} 毫秒未完成，进程树已被请求终止。"),
        ),
        UnknownReason::ExitCode(Some(code)) => (
            "exit_code",
            format!("版本检查进程以非零退出码 {code} 结束。"),
        ),
        UnknownReason::ExitCode(None) => (
            "exit_code",
            "版本检查进程没有返回可确认的退出码。".to_owned(),
        ),
        UnknownReason::UnrecognizedVersion => (
            "unrecognized_version",
            "退出码为 0，但输出中没有可识别的点分数字版本标记（或没有输出）。".to_owned(),
        ),
    };
    result.status = DiagnosticStatus::Unknown;
    result.detected_version = None;
    result
        .metadata
        .insert("failure_kind".to_owned(), failure_kind.to_owned());
    match &reason {
        UnknownReason::Timeout { .. } => {
            result
                .metadata
                .insert("timed_out".to_owned(), "true".to_owned());
        }
        UnknownReason::ExitCode(Some(code)) => {
            result
                .metadata
                .insert("exit_code".to_owned(), code.to_string());
        }
        UnknownReason::ExitCode(None) | UnknownReason::UnrecognizedVersion => {}
    }
    result.summary = format!("自定义工具 {} 已找到但无法验证：{outcome}", result.name);
    result.issues = vec![DiagnosticIssue {
        code: format!("{}.unknown", result.id),
        title: "自定义工具已找到但无法验证".to_owned(),
        message: format!(
            "已解析到 {} 的可执行入口，但版本检查未完成：{outcome} 这不代表软件没有安装，VibeCheck 未保存原始输出。",
            result.name
        ),
        severity: IssueSeverity::Low,
        recommendation: Some(
            "请确认该工具支持所填写的版本参数，并可在终端手动运行相同的版本参数核对；若是批处理参数包含被拒绝的元字符，请改用工具提供的安全参数。"
                .to_owned(),
        ),
    }];
    result.details = Some(probe_details(
        &result,
        result.executable_path.as_deref().map(Path::new),
        timeout_ms,
        &outcome,
        None,
    ));
    result
}

#[allow(clippy::too_many_arguments)]
fn finish_failed(
    mut result: DiagnosticResult,
    path: Option<&Path>,
    failure_kind: &str,
    outcome: &str,
    runner_error: Option<&str>,
    timeout_ms: u64,
) -> DiagnosticResult {
    result.status = DiagnosticStatus::Failed;
    result.detected_version = None;
    result.executable_path = path.map(|value| value.to_string_lossy().into_owned());
    result
        .metadata
        .insert("failure_kind".to_owned(), failure_kind.to_owned());
    if let Some(message) = runner_error {
        result
            .metadata
            .insert("runner_error".to_owned(), message.to_owned());
    }
    result.summary = format!("自定义工具 {} 检查失败：{outcome}", result.name);
    result.issues = vec![DiagnosticIssue {
        code: format!("{}.failed", result.id),
        title: "自定义工具检查失败".to_owned(),
        message: format!(
            "检查 {} 时发生进程启动或运行基础设施异常：{outcome} 这不代表工具一定没有安装。",
            result.name
        ),
        severity: IssueSeverity::Medium,
        recommendation: Some(
            "请检查执行权限、安全软件是否拦截子进程，以及参数格式和程序文件是否仍存在，然后经确认重试；VibeCheck 不会自动修复系统。"
                .to_owned(),
        ),
    }];
    result.details = Some(probe_details(
        &result,
        path,
        timeout_ms,
        outcome,
        runner_error,
    ));
    result
}

fn finish_cancelled(
    mut result: DiagnosticResult,
    path: Option<&Path>,
    outcome: &str,
    timeout_ms: u64,
) -> DiagnosticResult {
    result.status = DiagnosticStatus::Skipped;
    result.detected_version = None;
    result.executable_path = path.map(|value| value.to_string_lossy().into_owned());
    result
        .metadata
        .insert("cancelled".to_owned(), "true".to_owned());
    result
        .metadata
        .insert("failure_kind".to_owned(), "cancelled".to_owned());
    result.summary = format!("自定义工具 {} 检查已取消，未完成验证。", result.name);
    result.issues = vec![DiagnosticIssue {
        code: format!("{}.cancelled", result.id),
        title: "自定义工具检查已取消".to_owned(),
        message: format!("{} 的检查在完成前被取消，没有生成有效结论。", result.name),
        severity: IssueSeverity::Info,
        recommendation: Some("可稍后重新发起检查；届时仍需再次明确确认。".to_owned()),
    }];
    result.details = Some(probe_details(&result, path, timeout_ms, outcome, None));
    result
}

fn source_label(source: CustomToolVersionSource) -> &'static str {
    match source {
        CustomToolVersionSource::Stdout => "标准输出",
        CustomToolVersionSource::Stderr => "标准错误",
    }
}

fn probe_details(
    result: &DiagnosticResult,
    path: Option<&Path>,
    timeout_ms: u64,
    outcome: &str,
    runner_error: Option<&str>,
) -> String {
    let mut lines = Vec::new();
    match path {
        Some(path) => lines.push(format!("实际解析入口：{}", path.to_string_lossy())),
        None => lines.push("实际解析入口：未解析到可执行文件。".to_owned()),
    }
    let argument_count = result
        .metadata
        .get("argument_count")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    lines.push(format!(
        "版本参数：{argument_count} 个独立 argv 参数（不经 shell 解释或展开）。"
    ));
    lines.push(format!(
        "检查边界：超时 {timeout_ms} 毫秒；标准输出和标准错误各最多保留 {CUSTOM_TOOL_PROBE_MAX_OUTPUT_CHARS} 个字符；只保存识别出的版本标记，不保存原始输出。"
    ));
    lines.push(format!("检查结果：{outcome}"));
    if let Some(error) = runner_error {
        lines.push(format!("运行器说明：{error}"));
    }
    lines.push("这是可选自定义检查，权重为 0，不计入核心评分或覆盖率。".to_owned());
    lines.join("\n")
}

fn sanitize_optional(message: Option<&str>) -> Option<String> {
    message.and_then(|text| {
        let cleaned = sanitize_inline(text, MAX_ERROR_DISPLAY_CHARS);
        (!cleaned.is_empty()).then_some(cleaned)
    })
}

fn sanitize_inline(text: &str, max_chars: usize) -> String {
    let mut output = String::new();
    let mut pending_space = false;
    for character in text.chars() {
        let is_space = character.is_whitespace()
            || character.is_control()
            || matches!(character, '\u{2028}' | '\u{2029}');
        if is_space {
            pending_space = !output.is_empty();
            continue;
        }
        if pending_space {
            output.push(' ');
            pending_space = false;
        }
        output.push(character);
    }
    let trimmed = output.trim();
    if trimmed.chars().count() > max_chars {
        let mut shortened: String = trimmed.chars().take(max_chars).collect();
        shortened.push('…');
        shortened
    } else {
        trimmed.to_owned()
    }
}
