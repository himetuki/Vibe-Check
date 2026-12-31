//! Read-only development environment and optional auxiliary checkers.
//!
//! Every process-backed checker resolves one executable statically, asks the
//! shared [`ProcessRunner`] to run a fixed read-only version argument with an
//! 8 second timeout and a 4,096-character per-stream output cap, and parses the
//! result conservatively. Optional GUI and Android SDK checks never start a
//! process. All checkers share the same result contract and support dependency
//! injection for deterministic tests.

mod catalog;
mod discovery;
mod parser;

pub use catalog::EnvironmentTool;
pub use discovery::{HostEnvironment, SystemHostEnvironment};

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use vibecheck_core::{
    CancellationToken, DiagnosticCategory, DiagnosticChecker, DiagnosticIssue, DiagnosticResult,
    DiagnosticStatus, FaqEntry, IssueSeverity,
};

use crate::process::{
    ExecutableResolver, ProcessRequest, ProcessRunner, SafeProcessRunner, SystemExecutableResolver,
};
use catalog::{ProbeKind, ToolSpec, spec};
use discovery::{LocationOutcome, LocationProblem, detect_android_sdk, detect_vscode_gui};
use parser::{ParsedVersion, VersionParser, VersionSource, parse_version};

/// Timeout passed explicitly to every process-backed version probe.
pub const VERSION_CHECK_TIMEOUT_MS: u64 = 8_000;
/// Maximum characters retained per output stream for every version probe.
pub const VERSION_CHECK_MAX_OUTPUT_CHARS: usize = 4_096;
/// At most this many PATH directories are inspected for non-executed hints.
pub const MAX_PATH_HINT_DIRECTORIES: usize = 32;
/// At most this many additional same-name candidates are listed as hints.
pub const MAX_PATH_HINTS: usize = 8;

const PATH_HINT_EXTENSIONS: [&str; 4] = ["exe", "cmd", "bat", "com"];
const MAX_ERROR_DISPLAY_CHARS: usize = 200;
const FAILURE_ADVICE: &str = "请稍后重新检查；若问题持续，请关闭并重新打开 VibeCheck，并检查安全软件是否拦截了 VibeCheck 的子进程。这是检查工具自身的异常，不代表对应软件没有安装；VibeCheck 不会自动修复系统。";

struct SystemDependencies {
    resolver: Arc<dyn ExecutableResolver>,
    runner: Arc<dyn ProcessRunner>,
    host: Arc<dyn HostEnvironment>,
}

impl SystemDependencies {
    fn new() -> Self {
        let resolver: Arc<dyn ExecutableResolver> = Arc::new(SystemExecutableResolver::new());
        let runner: Arc<dyn ProcessRunner> = Arc::new(SafeProcessRunner::with_shared_resolver(
            Arc::clone(&resolver),
        ));
        let host: Arc<dyn HostEnvironment> = Arc::new(SystemHostEnvironment);
        Self {
            resolver,
            runner,
            host,
        }
    }
}

/// One injectable built-in environment checker.
///
/// The checker stores only the tool descriptor and shared dependencies; it is
/// `Send + Sync` and creates no state between checks.
pub struct EnvironmentChecker {
    tool: EnvironmentTool,
    resolver: Arc<dyn ExecutableResolver>,
    runner: Arc<dyn ProcessRunner>,
    host: Arc<dyn HostEnvironment>,
}

impl EnvironmentChecker {
    /// Creates a checker with injected executable resolution and process
    /// execution. The caller is responsible for supplying a runner that can
    /// launch the paths returned by the resolver. Real host variables are used
    /// for the optional GUI/SDK locations.
    pub fn new(
        tool: EnvironmentTool,
        resolver: Arc<dyn ExecutableResolver>,
        runner: Arc<dyn ProcessRunner>,
    ) -> Self {
        Self::with_host_environment(tool, resolver, runner, Arc::new(SystemHostEnvironment))
    }

    /// Creates a checker with all three dependencies injectable. Tests use a
    /// small map-backed [`HostEnvironment`] to avoid consulting real variables.
    pub fn with_host_environment(
        tool: EnvironmentTool,
        resolver: Arc<dyn ExecutableResolver>,
        runner: Arc<dyn ProcessRunner>,
        host: Arc<dyn HostEnvironment>,
    ) -> Self {
        Self {
            tool,
            resolver,
            runner,
            host,
        }
    }

    /// Creates one checker backed by the real read-only system resolver and
    /// safe process runner. Prefer the factories when creating several
    /// checkers so they share one resolver snapshot.
    pub fn with_system_dependencies(tool: EnvironmentTool) -> Self {
        let dependencies = SystemDependencies::new();
        Self::with_host_environment(
            tool,
            dependencies.resolver,
            dependencies.runner,
            dependencies.host,
        )
    }

    /// Returns which built-in tool this checker inspects.
    pub fn tool(&self) -> EnvironmentTool {
        self.tool
    }

    fn check_inner(&self, cancel: &CancellationToken) -> DiagnosticResult {
        let tool_spec = spec(self.tool);
        let result = base_result(self.tool);
        if cancel.is_cancelled() {
            return cancelled_result(
                tool_spec,
                result,
                None,
                "检查在开始前已取消，未读取任何可执行入口，也未启动任何进程。".to_owned(),
            );
        }
        match tool_spec.probe {
            ProbeKind::Process {
                commands,
                args,
                parser,
            } => self.check_process(tool_spec, commands, args, parser, result, cancel),
            ProbeKind::VsCodeGui => self.check_vscode(tool_spec, result, cancel),
            ProbeKind::AndroidSdk => self.check_android_sdk(tool_spec, result, cancel),
        }
    }

    fn check_process(
        &self,
        tool_spec: &'static ToolSpec,
        commands: &'static [&'static str],
        args: &'static [&'static str],
        parser: VersionParser,
        mut result: DiagnosticResult,
        cancel: &CancellationToken,
    ) -> DiagnosticResult {
        let mut found: Option<(PathBuf, &'static str)> = None;
        for &command in commands {
            let resolution = catch_unwind(AssertUnwindSafe(|| self.resolver.resolve(command)));
            match resolution {
                Ok(Some(path)) => {
                    found = Some((path, command));
                    break;
                }
                Ok(None) => {}
                Err(_) => {
                    if cancel.is_cancelled() {
                        return cancelled_result(
                            tool_spec,
                            result,
                            None,
                            "检查在解析入口时被取消，没有形成有效结论。".to_owned(),
                        );
                    }
                    let details = process_failure_details(
                        None,
                        None,
                        args,
                        None,
                        FailureKind::ResolverPanic,
                        None,
                    );
                    return finish_failed(
                        tool_spec,
                        result,
                        None,
                        FailureKind::ResolverPanic,
                        details,
                    );
                }
            }
        }

        let Some((path, command)) = found else {
            if tool_spec.is_optional {
                return finish_optional_process_not_found(tool_spec, result, commands);
            }
            return finish_not_found(tool_spec, result, commands);
        };
        result.executable_path = Some(path.to_string_lossy().into_owned());
        result
            .metadata
            .insert("resolved_command".to_owned(), command.to_owned());

        let hints = match collect_path_hints(commands, &path, self.resolver.as_ref()) {
            Ok(hints) => hints,
            Err(()) => {
                if cancel.is_cancelled() {
                    return finish_process_cancelled(
                        tool_spec,
                        result,
                        &path,
                        command,
                        args,
                        &PathHints::default(),
                    );
                }
                let details = process_failure_details(
                    Some(&path),
                    Some(command),
                    args,
                    None,
                    FailureKind::ResolverPanic,
                    None,
                );
                return finish_failed(
                    tool_spec,
                    result,
                    Some(&path),
                    FailureKind::ResolverPanic,
                    details,
                );
            }
        };
        attach_hints(&mut result, &hints);

        if cancel.is_cancelled() {
            return finish_process_cancelled(tool_spec, result, &path, command, args, &hints);
        }

        let request = ProcessRequest::new(path.clone())
            .args(args.iter().map(|argument| (*argument).to_owned()))
            .timeout_ms(VERSION_CHECK_TIMEOUT_MS)
            .max_output_chars(VERSION_CHECK_MAX_OUTPUT_CHARS);
        let execution = catch_unwind(AssertUnwindSafe(|| self.runner.run(&request, cancel)));
        let execution = match execution {
            Ok(execution) => execution,
            Err(_) => {
                if cancel.is_cancelled() {
                    return finish_process_cancelled(
                        tool_spec, result, &path, command, args, &hints,
                    );
                }
                let details = process_failure_details(
                    Some(&path),
                    Some(command),
                    args,
                    Some(&hints),
                    FailureKind::RunnerPanic,
                    None,
                );
                return finish_failed(
                    tool_spec,
                    result,
                    Some(&path),
                    FailureKind::RunnerPanic,
                    details,
                );
            }
        };

        if execution.cancelled || cancel.is_cancelled() {
            return finish_process_cancelled(tool_spec, result, &path, command, args, &hints);
        }

        if !execution.started {
            let runner_error = execution
                .error_message
                .as_deref()
                .map(sanitize_inline)
                .filter(|message| !message.is_empty());
            if let Some(message) = &runner_error {
                result
                    .metadata
                    .insert("runner_error".to_owned(), message.clone());
            }
            return finish_process_unknown(
                tool_spec,
                result,
                &path,
                command,
                args,
                &hints,
                UnverifiedKind::NotStarted,
                execution.exit_code,
                runner_error.as_deref(),
            );
        }

        if let Some(error) = execution.error_message.as_deref() {
            let runner_error = sanitize_inline(error);
            let exposed = (!runner_error.is_empty()).then_some(runner_error.as_str());
            if let Some(message) = exposed {
                result
                    .metadata
                    .insert("runner_error".to_owned(), message.to_owned());
            }
            let details = process_failure_details(
                Some(&path),
                Some(command),
                args,
                Some(&hints),
                FailureKind::RunnerInfrastructureError,
                exposed,
            );
            return finish_failed(
                tool_spec,
                result,
                Some(&path),
                FailureKind::RunnerInfrastructureError,
                details,
            );
        }

        if execution.timed_out {
            return finish_process_unknown(
                tool_spec,
                result,
                &path,
                command,
                args,
                &hints,
                UnverifiedKind::Timeout,
                execution.exit_code,
                None,
            );
        }

        if execution.exit_code != Some(0) {
            return finish_process_unknown(
                tool_spec,
                result,
                &path,
                command,
                args,
                &hints,
                UnverifiedKind::ExitCode,
                execution.exit_code,
                None,
            );
        }

        if effectively_empty(&execution.stdout) && effectively_empty(&execution.stderr) {
            return finish_process_unknown(
                tool_spec,
                result,
                &path,
                command,
                args,
                &hints,
                UnverifiedKind::EmptyOutput,
                execution.exit_code,
                None,
            );
        }

        match parse_version(parser, &execution.stdout, &execution.stderr) {
            Some(parsed) => {
                finish_process_passed(tool_spec, result, &path, command, args, &hints, parsed)
            }
            None => finish_process_unknown(
                tool_spec,
                result,
                &path,
                command,
                args,
                &hints,
                UnverifiedKind::UnrecognizedVersion,
                execution.exit_code,
                None,
            ),
        }
    }

    fn check_vscode(
        &self,
        tool_spec: &'static ToolSpec,
        mut result: DiagnosticResult,
        cancel: &CancellationToken,
    ) -> DiagnosticResult {
        let resolution = catch_unwind(AssertUnwindSafe(|| self.resolver.resolve("Code.exe")));
        let candidate = match resolution {
            Ok(candidate) => candidate,
            Err(_) => {
                if cancel.is_cancelled() {
                    return cancelled_result(
                        tool_spec,
                        result,
                        None,
                        "检查在解析 Code.exe 时被取消，没有形成有效结论。".to_owned(),
                    );
                }
                let details = "异常类型：可执行文件解析器内部异常（panic）。\n未读取到可验证的 GUI 程序路径；这不代表 VS Code 没有安装。\n这是可选检查，权重为 0，不影响基础评分。".to_owned();
                return finish_failed(tool_spec, result, None, FailureKind::ResolverPanic, details);
            }
        };

        if cancel.is_cancelled() {
            return location_cancelled(tool_spec, result, candidate.as_deref());
        }

        let outcome = detect_vscode_gui(self.host.as_ref(), candidate.as_deref());
        if cancel.is_cancelled() {
            let path = match &outcome {
                LocationOutcome::Found { path, .. }
                | LocationOutcome::Inconclusive { path, .. } => Some(path.as_path()),
                LocationOutcome::NotFound { .. } => None,
            };
            return location_cancelled(tool_spec, result, path);
        }

        match outcome {
            LocationOutcome::Found { path, source } => {
                result.status = DiagnosticStatus::Passed;
                result.executable_path = Some(path.to_string_lossy().into_owned());
                result.detected_version = None;
                result
                    .metadata
                    .insert("source".to_owned(), source.to_owned());
                result
                    .metadata
                    .insert("cli_verified".to_owned(), "false".to_owned());
                result
                    .metadata
                    .insert("verified_scope".to_owned(), "file_exists".to_owned());
                result.summary = "已发现 VS Code 图形界面程序（GUI），仅确认 Code.exe 文件存在；未验证或运行 code 命令行工具。".to_owned();
                result.issues.clear();
                result.details = Some(format!(
                    "发现的程序文件：{}（来源：{}）。\n验证范围：仅确认该路径存在且为普通文件。\n未做的事：没有启动 VS Code，没有检查或运行 code 命令，不验证编辑器能否正常打开。\n这是可选检查，权重为 0，不影响基础评分。",
                    path.to_string_lossy(),
                    location_source_label(source)
                ));
                result
            }
            LocationOutcome::NotFound { checked } => {
                result
                    .metadata
                    .insert("checked_locations".to_owned(), checked.to_string());
                let summary = "未发现 VS Code 图形界面程序（已检查 PATH 中的 Code.exe 与固定安装目录）；这是可选检查，跳过不影响基础评分。".to_owned();
                let message = "未发现 VS Code 的 Code.exe 图形界面程序（仅检查 PATH 与固定安装目录）；该项为可选检查，权重为 0，不影响基础评分。".to_owned();
                let details = format!(
                    "已检查位置：PATH 中的 Code.exe 与固定的用户/系统安装目录（共检查 {checked} 个不同位置，仅查询文件是否存在）。\n未做的事：没有启动 VS Code，也没有检查 code 命令行工具。\n这是可选检查，权重为 0，不影响基础评分。"
                );
                finish_optional_not_found(tool_spec, result, summary, message, details)
            }
            LocationOutcome::Inconclusive {
                path,
                source,
                problem,
            } => finish_location_unknown(tool_spec, result, path, source, problem),
        }
    }

    fn check_android_sdk(
        &self,
        tool_spec: &'static ToolSpec,
        mut result: DiagnosticResult,
        cancel: &CancellationToken,
    ) -> DiagnosticResult {
        let outcome = detect_android_sdk(self.host.as_ref());
        if cancel.is_cancelled() {
            let path = match &outcome {
                LocationOutcome::Found { path, .. }
                | LocationOutcome::Inconclusive { path, .. } => Some(path.as_path()),
                LocationOutcome::NotFound { .. } => None,
            };
            return location_cancelled(tool_spec, result, path);
        }

        match outcome {
            LocationOutcome::Found { path, source } => {
                result.status = DiagnosticStatus::Passed;
                result.executable_path = Some(path.to_string_lossy().into_owned());
                result.detected_version = None;
                result
                    .metadata
                    .insert("source".to_owned(), source.to_owned());
                result
                    .metadata
                    .insert("verified_scope".to_owned(), "directory_exists".to_owned());
                result
                    .metadata
                    .insert("sdk_components_verified".to_owned(), "false".to_owned());
                result.summary = format!(
                    "已发现 Android SDK 根目录（来源：{}），仅确认目录存在；未运行任何 SDK 工具。",
                    location_source_label(source)
                );
                result.issues.clear();
                result.details = Some(format!(
                    "SDK 根目录：{}（来源：{}）。\n验证范围：仅确认该路径存在且是目录。\n未做的事：没有运行 adb、sdkmanager 等 SDK 工具，不验证平台版本、构建工具、许可证或组件完整性。\n这是可选检查，权重为 0，不影响基础评分。",
                    path.to_string_lossy(),
                    location_source_label(source)
                ));
                result
            }
            LocationOutcome::NotFound { checked } => {
                result
                    .metadata
                    .insert("checked_locations".to_owned(), checked.to_string());
                let summary = "未发现 Android SDK 根目录（已检查 ANDROID_HOME、ANDROID_SDK_ROOT 与默认位置）；这是可选检查，跳过不影响基础评分。".to_owned();
                let message = "未发现 Android SDK 根目录（仅检查 ANDROID_HOME、ANDROID_SDK_ROOT 与默认本地应用数据目录）；该项为可选检查，权重为 0，不影响基础评分。".to_owned();
                let details = format!(
                    "已检查位置：环境变量 ANDROID_HOME、ANDROID_SDK_ROOT 指向的目录，以及默认的本地应用数据目录下的 Android\\Sdk（共检查 {checked} 个不同位置，仅查询目录是否存在）。\n未做的事：没有运行任何 SDK 工具，没有递归扫描磁盘或用户项目。\n这是可选检查，权重为 0，不影响基础评分。"
                );
                finish_optional_not_found(tool_spec, result, summary, message, details)
            }
            LocationOutcome::Inconclusive {
                path,
                source,
                problem,
            } => finish_location_unknown(tool_spec, result, path, source, problem),
        }
    }
}

impl DiagnosticChecker for EnvironmentChecker {
    fn id(&self) -> &str {
        spec(self.tool).id
    }

    fn name(&self) -> &str {
        spec(self.tool).name
    }

    fn category(&self) -> DiagnosticCategory {
        DiagnosticCategory::Environment
    }

    fn check(&self, cancel: &CancellationToken) -> DiagnosticResult {
        self.check_inner(cancel)
    }
}

/// Six required development basics: Git, Node.js, npm, pnpm, Python and uv.
pub fn development_checkers() -> Vec<Arc<dyn DiagnosticChecker>> {
    system_checkers(&EnvironmentTool::DEVELOPMENT)
}

/// Six optional checks: Java in the development group plus ADB, Docker, WSL,
/// VS Code and Android SDK in the development auxiliary group.
pub fn auxiliary_checkers() -> Vec<Arc<dyn DiagnosticChecker>> {
    system_checkers(&EnvironmentTool::AUXILIARY)
}

/// All 12 environment checkers in display/registration order.
pub fn environment_checkers() -> Vec<Arc<dyn DiagnosticChecker>> {
    system_checkers(&EnvironmentTool::ALL)
}

/// Required checkers built with injected process dependencies. The real host
/// environment is used for the optional location checks (not present here).
pub fn development_checkers_with(
    resolver: Arc<dyn ExecutableResolver>,
    runner: Arc<dyn ProcessRunner>,
) -> Vec<Arc<dyn DiagnosticChecker>> {
    checkers_with(&EnvironmentTool::DEVELOPMENT, resolver, runner)
}

/// Optional checkers built with injected process dependencies.
pub fn auxiliary_checkers_with(
    resolver: Arc<dyn ExecutableResolver>,
    runner: Arc<dyn ProcessRunner>,
) -> Vec<Arc<dyn DiagnosticChecker>> {
    checkers_with(&EnvironmentTool::AUXILIARY, resolver, runner)
}

/// All environment checkers built with injected process dependencies.
pub fn environment_checkers_with(
    resolver: Arc<dyn ExecutableResolver>,
    runner: Arc<dyn ProcessRunner>,
) -> Vec<Arc<dyn DiagnosticChecker>> {
    checkers_with(&EnvironmentTool::ALL, resolver, runner)
}

fn system_checkers(tools: &[EnvironmentTool]) -> Vec<Arc<dyn DiagnosticChecker>> {
    let dependencies = SystemDependencies::new();
    tools
        .iter()
        .map(|&tool| {
            Arc::new(EnvironmentChecker::with_host_environment(
                tool,
                Arc::clone(&dependencies.resolver),
                Arc::clone(&dependencies.runner),
                Arc::clone(&dependencies.host),
            )) as Arc<dyn DiagnosticChecker>
        })
        .collect()
}

fn checkers_with(
    tools: &[EnvironmentTool],
    resolver: Arc<dyn ExecutableResolver>,
    runner: Arc<dyn ProcessRunner>,
) -> Vec<Arc<dyn DiagnosticChecker>> {
    let host: Arc<dyn HostEnvironment> = Arc::new(SystemHostEnvironment);
    tools
        .iter()
        .map(|&tool| {
            Arc::new(EnvironmentChecker::with_host_environment(
                tool,
                Arc::clone(&resolver),
                Arc::clone(&runner),
                Arc::clone(&host),
            )) as Arc<dyn DiagnosticChecker>
        })
        .collect()
}

fn base_result(tool: EnvironmentTool) -> DiagnosticResult {
    let tool_spec = spec(tool);
    let mut result = DiagnosticResult::new(
        tool_spec.id,
        tool_spec.name,
        DiagnosticCategory::Environment,
        tool_spec.group,
    );
    result.weight = tool_spec.weight;
    result.is_optional = tool_spec.is_optional;
    result.check_method = tool_spec.check_method.to_owned();
    result.explanation = tool_spec.explanation.to_owned();
    result.official_url = Some(tool_spec.official_url.to_owned());
    result.faq = tool_spec
        .faq
        .iter()
        .map(|(question, answer)| FaqEntry {
            question: (*question).to_owned(),
            answer: (*answer).to_owned(),
        })
        .collect();
    result
        .metadata
        .insert("kind".to_owned(), tool_spec.kind_label().to_owned());
    if let ProbeKind::Process { args, .. } = tool_spec.probe {
        result
            .metadata
            .insert("fixed_args".to_owned(), args.join(" "));
        result
            .metadata
            .insert("path_hints_note".to_owned(), "仅提示，未执行".to_owned());
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FailureKind {
    ResolverPanic,
    RunnerPanic,
    RunnerInfrastructureError,
}

impl FailureKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::ResolverPanic => "resolver_panic",
            Self::RunnerPanic => "runner_panic",
            Self::RunnerInfrastructureError => "runner_infrastructure_error",
        }
    }

    fn summary_reason(self) -> &'static str {
        match self {
            Self::ResolverPanic => "可执行文件解析器内部异常",
            Self::RunnerPanic => "版本检查执行器内部异常",
            Self::RunnerInfrastructureError => "版本检查进程已启动，但运行环境异常",
        }
    }

    fn message_clause(self) -> &'static str {
        match self {
            Self::ResolverPanic => "解析可执行入口时发生内部异常（panic），未能继续检测",
            Self::RunnerPanic => "执行版本检查时发生内部异常（panic），未能取得结果",
            Self::RunnerInfrastructureError => {
                "版本检查进程已启动，但运行器返回了基础设施错误，未能可靠取得结果"
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UnverifiedKind {
    Timeout,
    ExitCode,
    EmptyOutput,
    UnrecognizedVersion,
    NotStarted,
}

impl UnverifiedKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::ExitCode => "exit_code",
            Self::EmptyOutput => "empty_output",
            Self::UnrecognizedVersion => "unrecognized_version",
            Self::NotStarted => "not_started",
        }
    }
}

fn missing_severity(tool_spec: &ToolSpec) -> IssueSeverity {
    if tool_spec.is_optional {
        IssueSeverity::Info
    } else if tool_spec.weight >= 7.0 {
        IssueSeverity::High
    } else {
        IssueSeverity::Medium
    }
}

fn unknown_severity(tool_spec: &ToolSpec) -> IssueSeverity {
    if tool_spec.is_optional {
        IssueSeverity::Low
    } else {
        IssueSeverity::Medium
    }
}

fn failed_severity(tool_spec: &ToolSpec) -> IssueSeverity {
    if tool_spec.is_optional {
        IssueSeverity::Medium
    } else {
        IssueSeverity::High
    }
}

fn optional_note(tool_spec: &ToolSpec) -> &'static str {
    if tool_spec.is_optional {
        "该项为可选检查，权重为 0，不影响基础评分。"
    } else {
        ""
    }
}

fn make_issue(
    tool_spec: &ToolSpec,
    suffix: &str,
    title: String,
    message: String,
    severity: IssueSeverity,
    recommendation: &str,
) -> DiagnosticIssue {
    DiagnosticIssue {
        code: format!("{}.{}", tool_spec.id, suffix),
        title,
        message,
        severity,
        recommendation: Some(recommendation.to_owned()),
    }
}

fn cancelled_result(
    tool_spec: &ToolSpec,
    mut result: DiagnosticResult,
    path: Option<&Path>,
    details: String,
) -> DiagnosticResult {
    result.status = DiagnosticStatus::Skipped;
    result.detected_version = None;
    result.executable_path = path.map(|value| value.to_string_lossy().into_owned());
    result
        .metadata
        .insert("cancelled".to_owned(), "true".to_owned());
    result.summary = format!("{} 检查已取消，未完成验证。", tool_spec.name);
    result.issues = vec![make_issue(
        tool_spec,
        "cancelled",
        "检查已取消".to_owned(),
        format!(
            "{} 的检查在完成前被取消，没有生成有效结论。",
            tool_spec.name
        ),
        IssueSeverity::Info,
        "可稍后重新检查该项。",
    )];
    result.details = Some(details);
    result
}

fn finish_not_found(
    tool_spec: &ToolSpec,
    mut result: DiagnosticResult,
    commands: &[&str],
) -> DiagnosticResult {
    result.status = DiagnosticStatus::NotFound;
    result.detected_version = None;
    result.executable_path = None;
    result
        .metadata
        .insert("failure_kind".to_owned(), "not_found".to_owned());
    result.summary = format!("未在当前 PATH 中找到 {} 的可执行入口。", tool_spec.name);
    result.issues = vec![make_issue(
        tool_spec,
        "not_found",
        format!("未找到 {}", tool_spec.name),
        format!(
            "在当前 PATH 的可执行入口解析中没有找到 {}。这可能是尚未安装，也可能是安装目录还没有加入 PATH；未启动任何进程，不能单凭这一结果判断原因。",
            tool_spec.name
        ),
        missing_severity(tool_spec),
        tool_spec.install_advice,
    )];
    result.details = Some(format!(
        "已尝试的命令名：{}。\n解析结果：未在只读的 PATH 来源中找到可执行文件。\n未启动任何版本检查进程；“未发现”可能是未安装，也可能是安装目录尚未加入 PATH。",
        commands.join("、")
    ));
    result
}

fn finish_optional_process_not_found(
    tool_spec: &ToolSpec,
    result: DiagnosticResult,
    commands: &[&str],
) -> DiagnosticResult {
    let summary = format!(
        "未发现 {}（可选检查）：当前 PATH 中没有解析到可执行入口；跳过不影响基础评分。",
        tool_spec.name
    );
    let message = format!(
        "未在当前 PATH 中找到 {} 的可执行入口；该项为可选检查，权重为 0，不影响基础评分。",
        tool_spec.name
    );
    let details = format!(
        "已尝试的命令名：{}。\n解析结果：未在只读的 PATH 来源中找到可执行文件；未启动任何版本检查进程。\n这是可选检查，权重为 0，不影响基础评分；未发现可选组件不代表电脑存在故障，VibeCheck 也不会自动安装。",
        commands.join("、")
    );
    finish_optional_not_found(tool_spec, result, summary, message, details)
}

fn finish_optional_not_found(
    tool_spec: &ToolSpec,
    mut result: DiagnosticResult,
    summary: String,
    message: String,
    details: String,
) -> DiagnosticResult {
    result.status = DiagnosticStatus::Skipped;
    result.detected_version = None;
    result.executable_path = None;
    result
        .metadata
        .insert("failure_kind".to_owned(), "optional_not_found".to_owned());
    result.summary = summary;
    result.issues = vec![make_issue(
        tool_spec,
        "optional_not_found",
        format!("未发现可选组件 {}", tool_spec.name),
        message,
        IssueSeverity::Info,
        tool_spec.install_advice,
    )];
    result.details = Some(details);
    result
}

fn finish_failed(
    tool_spec: &ToolSpec,
    mut result: DiagnosticResult,
    path: Option<&Path>,
    kind: FailureKind,
    details: String,
) -> DiagnosticResult {
    result.status = DiagnosticStatus::Failed;
    result.detected_version = None;
    result.executable_path = path.map(|value| value.to_string_lossy().into_owned());
    result
        .metadata
        .insert("failure_kind".to_owned(), kind.as_str().to_owned());
    let optional_tail = if tool_spec.is_optional {
        "（可选检查，不影响基础评分）"
    } else {
        ""
    };
    result.summary = format!(
        "{} 检测失败：{}。{}",
        tool_spec.name,
        kind.summary_reason(),
        optional_tail
    );
    result.issues = vec![make_issue(
        tool_spec,
        kind.as_str(),
        format!("{} 检测过程异常", tool_spec.name),
        format!(
            "检查 {} 时，{}。这是 VibeCheck 检查过程或进程运行环境的问题，不代表 {} 没有安装。{}",
            tool_spec.name,
            kind.message_clause(),
            tool_spec.name,
            optional_note(tool_spec)
        ),
        failed_severity(tool_spec),
        FAILURE_ADVICE,
    )];
    result.details = Some(details);
    result
}

#[derive(Default)]
struct PathHints {
    candidates: Vec<String>,
    truncated: bool,
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .to_lowercase()
        .trim_end_matches('\\')
        .to_owned()
}

fn collect_path_hints(
    commands: &[&str],
    primary: &Path,
    resolver: &dyn ExecutableResolver,
) -> Result<PathHints, ()> {
    let directories =
        catch_unwind(AssertUnwindSafe(|| resolver.effective_path_directories())).map_err(|_| ())?;
    let mut hints = PathHints::default();
    let mut seen = HashSet::new();
    seen.insert(path_key(primary));
    if directories.len() > MAX_PATH_HINT_DIRECTORIES {
        hints.truncated = true;
    }

    'outer: for directory in directories.iter().take(MAX_PATH_HINT_DIRECTORIES) {
        for &command in commands {
            for extension in PATH_HINT_EXTENSIONS {
                let candidate = directory.join(format!("{command}.{extension}"));
                if !seen.insert(path_key(&candidate)) {
                    continue;
                }
                if candidate.is_file() {
                    if hints.candidates.len() >= MAX_PATH_HINTS {
                        hints.truncated = true;
                        break 'outer;
                    }
                    hints
                        .candidates
                        .push(candidate.to_string_lossy().into_owned());
                }
            }
        }
    }
    Ok(hints)
}

fn attach_hints(result: &mut DiagnosticResult, hints: &PathHints) {
    result.metadata.insert(
        "path_hint_count".to_owned(),
        hints.candidates.len().to_string(),
    );
    result.metadata.insert(
        "path_hints_truncated".to_owned(),
        hints.truncated.to_string(),
    );
    if !hints.candidates.is_empty() {
        result
            .metadata
            .insert("path_hints".to_owned(), hints.candidates.join("\n"));
    }
}

fn append_hint_lines(lines: &mut Vec<String>, hints: &PathHints) {
    if !hints.candidates.is_empty() {
        lines.push("其它同名候选（仅提示，未执行；不代表可用、版本或推荐使用）：".to_owned());
        for hint in &hints.candidates {
            lines.push(format!("- {hint}"));
        }
        if hints.truncated {
            lines.push("候选提示已达数量或目录上限，更多同名文件未列出。".to_owned());
        }
    } else if hints.truncated {
        lines.push(
            "同名候选提示：只读枚举达到目录上限，未列出全部可能的其它候选（仅提示，未执行）。"
                .to_owned(),
        );
    }
}

fn process_details(
    path: &Path,
    command: &str,
    args: &[&str],
    hints: &PathHints,
    outcome_lines: &[String],
    runner_error: Option<&str>,
) -> String {
    let mut lines = vec![
        format!("实际解析入口：{}", path.to_string_lossy()),
        format!("命中的命令名：{command}"),
        format!("固定版本参数：{}", args.join(" ")),
        format!(
            "检查边界：超时 {VERSION_CHECK_TIMEOUT_MS} 毫秒；标准输出与标准错误各最多保留 {VERSION_CHECK_MAX_OUTPUT_CHARS} 个字符。"
        ),
    ];
    lines.extend(outcome_lines.iter().cloned());
    if let Some(error) = runner_error {
        lines.push(format!("运行器说明：{error}"));
    }
    append_hint_lines(&mut lines, hints);
    lines.join("\n")
}

fn process_failure_details(
    path: Option<&Path>,
    command: Option<&str>,
    args: &[&str],
    hints: Option<&PathHints>,
    kind: FailureKind,
    runner_error: Option<&str>,
) -> String {
    let outcome = vec![format!("异常类型：{}。", kind.summary_reason())];
    if let Some(path) = path {
        let empty_hints = PathHints::default();
        let hints = hints.unwrap_or(&empty_hints);
        process_details(
            path,
            command.unwrap_or(""),
            args,
            hints,
            &outcome,
            runner_error,
        )
    } else {
        "异常类型：可执行文件解析器内部异常（panic）。\n未启动任何版本检查进程；这既不能证明软件已安装，也不能证明软件未安装。"
            .to_owned()
    }
}

fn finish_process_cancelled(
    tool_spec: &ToolSpec,
    result: DiagnosticResult,
    path: &Path,
    command: &str,
    args: &[&str],
    hints: &PathHints,
) -> DiagnosticResult {
    let details = process_details(
        path,
        command,
        args,
        hints,
        &["检查在进行中被取消，没有形成有效结论。".to_owned()],
        None,
    );
    cancelled_result(tool_spec, result, Some(path), details)
}

fn effectively_empty(text: &str) -> bool {
    text.trim_matches(|character: char| {
        character.is_whitespace() || character == '\u{feff}' || character == '\0'
    })
    .is_empty()
}

fn source_label(source: VersionSource) -> &'static str {
    match source {
        VersionSource::Stdout => "标准输出",
        VersionSource::Stderr => "标准错误",
    }
}

fn finish_process_passed(
    tool_spec: &ToolSpec,
    mut result: DiagnosticResult,
    path: &Path,
    command: &str,
    args: &[&str],
    hints: &PathHints,
    parsed: ParsedVersion,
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
    let mut outcome = vec![
        format!("版本输出来源：{}。", source_label(parsed.source)),
        format!("检测到的版本：{}。", parsed.version),
    ];
    if let Some(revision) = &parsed.platform_tools_revision {
        result
            .metadata
            .insert("platform_tools_revision".to_owned(), revision.clone());
        outcome.push(format!("ADB platform-tools 修订：{revision}。"));
    }
    result.summary = format!(
        "{} 版本检查通过，检测到版本 {}，入口可用。",
        tool_spec.name, parsed.version
    );
    result.issues.clear();
    result.details = Some(process_details(path, command, args, hints, &outcome, None));
    result
}

fn unknown_reason(kind: UnverifiedKind, exit_code: Option<i32>) -> String {
    match kind {
        UnverifiedKind::Timeout => {
            format!("版本检查超过 {VERSION_CHECK_TIMEOUT_MS} 毫秒未完成")
        }
        UnverifiedKind::ExitCode => match exit_code {
            Some(code) => format!("版本检查进程以非零退出码 {code} 结束"),
            None => "版本检查进程没有返回可确认的退出码".to_owned(),
        },
        UnverifiedKind::EmptyOutput => "版本检查进程没有输出任何版本信息".to_owned(),
        UnverifiedKind::UnrecognizedVersion => "输出不是可识别的版本格式".to_owned(),
        UnverifiedKind::NotStarted => "未能启动版本检查进程".to_owned(),
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_process_unknown(
    tool_spec: &ToolSpec,
    mut result: DiagnosticResult,
    path: &Path,
    command: &str,
    args: &[&str],
    hints: &PathHints,
    kind: UnverifiedKind,
    exit_code: Option<i32>,
    runner_error: Option<&str>,
) -> DiagnosticResult {
    let reason = unknown_reason(kind, exit_code);
    result.status = DiagnosticStatus::Unknown;
    result.detected_version = None;
    result.executable_path = Some(path.to_string_lossy().into_owned());
    result
        .metadata
        .insert("failure_kind".to_owned(), kind.as_str().to_owned());
    match kind {
        UnverifiedKind::Timeout => {
            result
                .metadata
                .insert("timed_out".to_owned(), "true".to_owned());
        }
        UnverifiedKind::NotStarted => {
            result
                .metadata
                .insert("started".to_owned(), "false".to_owned());
        }
        _ => {}
    }
    if let Some(code) = exit_code {
        result
            .metadata
            .insert("exit_code".to_owned(), code.to_string());
    }
    result.summary = if tool_spec.is_optional {
        format!(
            "{} 已找到但无法验证：{}（这是可选检查，不影响基础评分）。",
            tool_spec.name, reason
        )
    } else {
        format!("{} 已找到但无法验证：{}。", tool_spec.name, reason)
    };
    let title = if tool_spec.is_optional {
        format!("可选组件 {} 无法验证", tool_spec.name)
    } else {
        format!("{} 无法验证", tool_spec.name)
    };
    result.issues = vec![make_issue(
        tool_spec,
        kind.as_str(),
        title,
        format!(
            "已找到 {} 的可执行入口，但版本检查没有成功完成：{}。这不能说明软件没有安装。{}",
            tool_spec.name,
            reason,
            optional_note(tool_spec)
        ),
        unknown_severity(tool_spec),
        tool_spec.verify_advice,
    )];

    let mut outcome = vec![format!("未完成原因：{reason}。")];
    if let Some(code) = exit_code {
        outcome.push(format!("退出码：{code}。"));
    }
    result.details = Some(process_details(
        path,
        command,
        args,
        hints,
        &outcome,
        runner_error,
    ));
    result
}

fn location_source_label(source: &str) -> &str {
    match source {
        "path" => "PATH 静态解析结果",
        "local_app_data" => "本地应用数据目录（%LOCALAPPDATA%）固定安装位置",
        "program_files" => "%ProgramFiles% 固定安装位置",
        "program_files_x86" => "%ProgramFiles(x86)% 固定安装位置",
        "ANDROID_HOME" => "环境变量 ANDROID_HOME",
        "ANDROID_SDK_ROOT" => "环境变量 ANDROID_SDK_ROOT",
        "default_local_app_data" => "默认本地应用数据目录（%LOCALAPPDATA%\\Android\\Sdk）",
        other => other,
    }
}

fn location_cancelled(
    tool_spec: &ToolSpec,
    result: DiagnosticResult,
    path: Option<&Path>,
) -> DiagnosticResult {
    let details = match path {
        Some(path) => format!(
            "候选路径：{}\n检查在进行中被取消，没有形成有效结论。",
            path.to_string_lossy()
        ),
        None => "检查在进行中被取消，没有形成有效结论。".to_owned(),
    };
    cancelled_result(tool_spec, result, path, details)
}

fn location_problem_reason(problem: LocationProblem) -> String {
    match problem {
        LocationProblem::NotAFile => "候选路径存在，但不是普通文件".to_owned(),
        LocationProblem::NotADirectory => "候选路径存在，但不是目录".to_owned(),
        LocationProblem::Inaccessible => {
            "无法读取候选路径的文件信息（可能没有访问权限）".to_owned()
        }
    }
}

fn finish_location_unknown(
    tool_spec: &ToolSpec,
    mut result: DiagnosticResult,
    path: PathBuf,
    source: &'static str,
    problem: LocationProblem,
) -> DiagnosticResult {
    let reason = location_problem_reason(problem);
    result.status = DiagnosticStatus::Unknown;
    result.detected_version = None;
    result.executable_path = Some(path.to_string_lossy().into_owned());
    result
        .metadata
        .insert("failure_kind".to_owned(), problem.as_str().to_owned());
    result
        .metadata
        .insert("source".to_owned(), source.to_owned());
    result.summary = format!(
        "{} 无法验证：{}（这是可选检查，不影响基础评分）。",
        tool_spec.name, reason
    );
    result.issues = vec![make_issue(
        tool_spec,
        problem.as_str(),
        format!("可选组件 {} 无法验证", tool_spec.name),
        format!(
            "无法确认 {} 的位置：{}。该项为可选检查，权重为 0，不影响基础评分；无法验证不等于未安装，也不代表已可用。",
            tool_spec.name, reason
        ),
        unknown_severity(tool_spec),
        tool_spec.verify_advice,
    )];

    let mut details = vec![
        format!("候选路径：{}", path.to_string_lossy()),
        format!("来源：{}", location_source_label(source)),
        format!("无法验证的原因：{reason}。"),
    ];
    match tool_spec.probe {
        ProbeKind::VsCodeGui => details.push(
            "验证范围：仅检查 Code.exe 是否为可读取的普通文件；没有启动 GUI，也没有验证 code 命令行。"
                .to_owned(),
        ),
        ProbeKind::AndroidSdk => details.push(
            "验证范围：仅检查 SDK 根目录是否存在且为目录；没有运行任何 SDK 工具，也没有验证组件完整性。"
                .to_owned(),
        ),
        ProbeKind::Process { .. } => {}
    }
    details.push("这是可选检查，权重为 0，不影响基础评分；无法验证不等于未安装。".to_owned());
    result.details = Some(details.join("\n"));
    result
}

fn sanitize_inline(text: &str) -> String {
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
    if trimmed.chars().count() > MAX_ERROR_DISPLAY_CHARS {
        let mut shortened: String = trimmed.chars().take(MAX_ERROR_DISPLAY_CHARS).collect();
        shortened.push('…');
        shortened
    } else {
        trimmed.to_owned()
    }
}
