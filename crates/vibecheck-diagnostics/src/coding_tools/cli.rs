//! Required built-in AI coding CLI checkers.
//!
//! Each CLI is an independent [`DiagnosticChecker`] instance. It resolves only
//! its own bare command through the injected [`ExecutableResolver`], runs only
//! the fixed `--version` argument through the injected [`ProcessRunner`], and
//! never enters an interactive session. Failures to verify a found entry stay
//! [`DiagnosticStatus::Unknown`]; only a missing executable is `NotFound`.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

use vibecheck_core::{
    CancellationToken, DiagnosticCategory, DiagnosticChecker, DiagnosticGroup, DiagnosticIssue,
    DiagnosticResult, DiagnosticStatus, FaqEntry, IssueSeverity,
};

use super::catalog::{CliSpec, CodingCliTool};
use super::parser::{ParsedVersion, parse_version};
use super::{CODING_TOOL_MAX_OUTPUT_CHARS, CODING_TOOL_TIMEOUT_MS, CODING_TOOL_VERSION_ARGS};
use crate::process::{
    ExecutableResolver, ProcessRequest, ProcessRunner, SafeProcessRunner, SystemExecutableResolver,
};

const MAX_ERROR_DISPLAY_CHARS: usize = 200;
const FAILURE_ADVICE: &str = "请稍后重新检查；若问题持续，请关闭并重新打开 VibeCheck，并检查安全软件是否拦截了 VibeCheck 的子进程。这是检查工具自身的异常，不代表对应软件没有安装；VibeCheck 不会自动修复系统。";

/// Injectable checker for one built-in AI coding CLI.
///
/// The checker stores only its tool descriptor and shared dependencies; it is
/// `Send + Sync` and keeps no state between checks.
pub struct CodingCliChecker {
    tool: CodingCliTool,
    resolver: Arc<dyn ExecutableResolver>,
    runner: Arc<dyn ProcessRunner>,
}

impl CodingCliChecker {
    /// Creates a checker with the real read-only PATH resolver and safe process
    /// runner. Prefer [`super::coding_cli_checkers`] to share one resolver
    /// snapshot and runner across the four CLI checkers.
    pub fn new(tool: CodingCliTool) -> Self {
        Self::with_system_dependencies(tool)
    }

    /// Creates a checker backed by the real host dependencies.
    pub fn with_system_dependencies(tool: CodingCliTool) -> Self {
        let resolver: Arc<dyn ExecutableResolver> = Arc::new(SystemExecutableResolver::new());
        let runner: Arc<dyn ProcessRunner> = Arc::new(SafeProcessRunner::with_shared_resolver(
            Arc::clone(&resolver),
        ));
        Self::with_dependencies(tool, resolver, runner)
    }

    /// Creates a checker with injected executable resolution and process
    /// execution. The caller is responsible for supplying a runner able to
    /// launch the paths returned by the resolver.
    pub fn with_dependencies(
        tool: CodingCliTool,
        resolver: Arc<dyn ExecutableResolver>,
        runner: Arc<dyn ProcessRunner>,
    ) -> Self {
        Self {
            tool,
            resolver,
            runner,
        }
    }

    /// Convenience constructor for the Codex CLI checker.
    pub fn codex() -> Self {
        Self::new(CodingCliTool::Codex)
    }

    /// Convenience constructor for the Claude Code checker.
    pub fn claude_code() -> Self {
        Self::new(CodingCliTool::ClaudeCode)
    }

    /// Convenience constructor for the Gemini CLI checker.
    pub fn gemini_cli() -> Self {
        Self::new(CodingCliTool::GeminiCli)
    }

    /// Convenience constructor for the OpenCode checker.
    pub fn opencode() -> Self {
        Self::new(CodingCliTool::OpenCode)
    }

    /// Returns which built-in CLI this checker inspects.
    pub fn tool(&self) -> CodingCliTool {
        self.tool
    }

    fn check_inner(&self, cancel: &CancellationToken) -> DiagnosticResult {
        let spec = self.tool.spec();
        let mut result = base_result(self.tool);
        if cancel.is_cancelled() {
            return finish_cancelled(
                spec,
                result,
                None,
                "检查在开始前已取消，未解析可执行入口，也未启动任何进程。",
            );
        }

        let resolution = catch_unwind(AssertUnwindSafe(|| self.resolver.resolve(spec.command)));
        let path = match resolution {
            Ok(Some(path)) => path,
            Ok(None) => return finish_not_found(spec, result),
            Err(_) => {
                if cancel.is_cancelled() {
                    return finish_cancelled(
                        spec,
                        result,
                        None,
                        "检查在解析入口时被取消，没有形成有效结论。",
                    );
                }
                return finish_failed(spec, result, None, FailureKind::ResolverPanic, None);
            }
        };
        result.executable_path = Some(path.to_string_lossy().into_owned());
        result
            .metadata
            .insert("resolved_command".to_owned(), spec.command.to_owned());

        if cancel.is_cancelled() {
            return finish_cancelled(
                spec,
                result,
                Some(&path),
                "检查在解析入口后被取消，未启动版本命令。",
            );
        }

        let request = ProcessRequest::new(path.clone())
            .args(
                CODING_TOOL_VERSION_ARGS
                    .iter()
                    .map(|argument| (*argument).to_owned()),
            )
            .timeout_ms(CODING_TOOL_TIMEOUT_MS)
            .max_output_chars(CODING_TOOL_MAX_OUTPUT_CHARS);
        let execution = match catch_unwind(AssertUnwindSafe(|| self.runner.run(&request, cancel))) {
            Ok(execution) => execution,
            Err(_) => {
                if cancel.is_cancelled() {
                    return finish_cancelled(
                        spec,
                        result,
                        Some(&path),
                        "检查在运行版本命令时被取消，没有形成有效结论。",
                    );
                }
                return finish_failed(spec, result, Some(&path), FailureKind::RunnerPanic, None);
            }
        };

        if execution.cancelled || cancel.is_cancelled() {
            let reason = if execution.cancelled && !cancel.is_cancelled() {
                "进程运行器报告版本检查已取消，没有形成有效结论。"
            } else {
                "检查在版本命令执行期间被取消，结果已丢弃，没有形成有效结论。"
            };
            return finish_cancelled(spec, result, Some(&path), reason);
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
            return finish_unknown(
                spec,
                result,
                &path,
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
            return finish_failed(
                spec,
                result,
                Some(&path),
                FailureKind::RunnerInfrastructureError,
                exposed,
            );
        }

        if execution.timed_out {
            return finish_unknown(
                spec,
                result,
                &path,
                UnverifiedKind::Timeout,
                execution.exit_code,
                None,
            );
        }

        if execution.exit_code != Some(0) {
            return finish_unknown(
                spec,
                result,
                &path,
                UnverifiedKind::ExitCode,
                execution.exit_code,
                None,
            );
        }

        if effectively_empty(&execution.stdout) && effectively_empty(&execution.stderr) {
            return finish_unknown(
                spec,
                result,
                &path,
                UnverifiedKind::EmptyOutput,
                execution.exit_code,
                None,
            );
        }

        match parse_version(self.tool, &execution.stdout, &execution.stderr) {
            Some(parsed) => finish_passed(spec, result, &path, parsed),
            None => finish_unknown(
                spec,
                result,
                &path,
                UnverifiedKind::UnrecognizedVersion,
                execution.exit_code,
                None,
            ),
        }
    }
}

impl DiagnosticChecker for CodingCliChecker {
    fn id(&self) -> &str {
        self.tool.id()
    }

    fn name(&self) -> &str {
        self.tool.name()
    }

    fn category(&self) -> DiagnosticCategory {
        DiagnosticCategory::CodingTools
    }

    fn check(&self, cancel: &CancellationToken) -> DiagnosticResult {
        self.check_inner(cancel)
    }
}

fn base_result(tool: CodingCliTool) -> DiagnosticResult {
    let spec = tool.spec();
    let mut result = DiagnosticResult::new(
        spec.id,
        spec.name,
        DiagnosticCategory::CodingTools,
        DiagnosticGroup::CodingTools,
    );
    result.status = DiagnosticStatus::Unknown;
    result.weight = spec.weight;
    result.warning_credit = 0.5;
    result.is_optional = false;
    result.check_method = spec.check_method.to_owned();
    result.explanation = spec.explanation.to_owned();
    result.official_url = Some(spec.official_url.to_owned());
    result.faq = spec
        .faq
        .iter()
        .map(|(question, answer)| FaqEntry {
            question: (*question).to_owned(),
            answer: (*answer).to_owned(),
        })
        .collect();
    result.metadata.insert("kind".to_owned(), "cli".to_owned());
    result
        .metadata
        .insert("fixed_args".to_owned(), CODING_TOOL_VERSION_ARGS.join(" "));
    result
        .metadata
        .insert("timeout_ms".to_owned(), CODING_TOOL_TIMEOUT_MS.to_string());
    result.metadata.insert(
        "max_output_chars".to_owned(),
        CODING_TOOL_MAX_OUTPUT_CHARS.to_string(),
    );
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

fn make_issue(
    spec: &CliSpec,
    suffix: &str,
    title: String,
    message: String,
    severity: IssueSeverity,
    recommendation: &str,
) -> DiagnosticIssue {
    DiagnosticIssue {
        code: format!("{}.{}", spec.id, suffix),
        title,
        message,
        severity,
        recommendation: Some(recommendation.to_owned()),
    }
}

fn finish_cancelled(
    spec: &CliSpec,
    mut result: DiagnosticResult,
    path: Option<&Path>,
    reason: &str,
) -> DiagnosticResult {
    result.status = DiagnosticStatus::Skipped;
    result.detected_version = None;
    result.executable_path = path.map(|value| value.to_string_lossy().into_owned());
    result
        .metadata
        .insert("cancelled".to_owned(), "true".to_owned());
    result.summary = format!("{} 检查已取消，未完成验证。", spec.name);
    result.issues = vec![make_issue(
        spec,
        "cancelled",
        "检查已取消".to_owned(),
        format!("{} 的检查在完成前被取消，没有生成有效结论。", spec.name),
        IssueSeverity::Info,
        "可稍后重新检查该项。",
    )];
    let mut lines = Vec::new();
    if let Some(path) = path {
        lines.push(format!("实际解析入口：{}", path.to_string_lossy()));
    }
    lines.push(format!("命中的命令名：{}", spec.command));
    lines.push(format!(
        "固定版本参数：{}",
        CODING_TOOL_VERSION_ARGS.join(" ")
    ));
    lines.push(reason.to_owned());
    lines.push("未保存原始版本命令输出。".to_owned());
    result.details = Some(lines.join("\n"));
    result
}

fn finish_not_found(spec: &CliSpec, mut result: DiagnosticResult) -> DiagnosticResult {
    result.status = DiagnosticStatus::NotFound;
    result.detected_version = None;
    result.executable_path = None;
    result
        .metadata
        .insert("failure_kind".to_owned(), "not_found".to_owned());
    result.summary = format!(
        "未发现 CLI：当前 PATH 中没有解析到 {} 的可执行入口。",
        spec.name
    );
    let severity = if spec.weight >= 7.0 {
        IssueSeverity::High
    } else {
        IssueSeverity::Medium
    };
    result.issues = vec![make_issue(
        spec,
        "not_found",
        format!("未发现 {}", spec.name),
        format!(
            "在当前 PATH 的可执行入口解析中没有找到 `{}`（{} CLI）。这可能是尚未安装，也可能是安装目录还没有加入 PATH；未启动任何进程，不能单凭这一结果判断原因，也不代表任何图形界面或其它工具未安装。",
            spec.command, spec.name
        ),
        severity,
        spec.install_advice,
    )];
    result.details = Some(format!(
        "已尝试的命令名：{}。\n解析结果：未在只读的 PATH 来源中找到可执行文件；未启动任何版本检查进程。\n“未发现”可能是未安装，也可能是安装目录尚未加入 PATH；图形界面检查结果与任何 CLI 状态相互独立。",
        spec.command
    ));
    result
}

fn process_details(
    spec: &CliSpec,
    path: &Path,
    outcome_lines: &[String],
    runner_error: Option<&str>,
) -> String {
    let mut lines = vec![
        format!("实际解析入口：{}", path.to_string_lossy()),
        format!("命中的命令名：{}", spec.command),
        format!("固定版本参数：{}", CODING_TOOL_VERSION_ARGS.join(" ")),
        format!(
            "检查边界：超时 {CODING_TOOL_TIMEOUT_MS} 毫秒；标准输出与标准错误各最多保留 {CODING_TOOL_MAX_OUTPUT_CHARS} 个字符；未进入交互模式。"
        ),
    ];
    lines.extend(outcome_lines.iter().cloned());
    if let Some(error) = runner_error {
        lines.push(format!("运行器说明：{error}"));
    }
    lines.push("原始版本命令输出不会写入结果或元数据。".to_owned());
    lines.join("\n")
}

fn failure_details(
    spec: &CliSpec,
    path: Option<&Path>,
    kind: FailureKind,
    runner_error: Option<&str>,
) -> String {
    if let Some(path) = path {
        let outcome = vec![format!("异常类型：{}。", kind.summary_reason())];
        process_details(spec, path, &outcome, runner_error)
    } else {
        format!(
            "命中的命令名：{}。\n固定版本参数：{}。\n异常类型：{}。\n未形成有效结论，未启动任何版本检查进程；这既不能证明软件已安装，也不能证明软件未安装。",
            spec.command,
            CODING_TOOL_VERSION_ARGS.join(" "),
            kind.summary_reason()
        )
    }
}

fn finish_failed(
    spec: &CliSpec,
    mut result: DiagnosticResult,
    path: Option<&Path>,
    kind: FailureKind,
    runner_error: Option<&str>,
) -> DiagnosticResult {
    result.status = DiagnosticStatus::Failed;
    result.detected_version = None;
    result.executable_path = path.map(|value| value.to_string_lossy().into_owned());
    result
        .metadata
        .insert("failure_kind".to_owned(), kind.as_str().to_owned());
    result.summary = format!(
        "{} 检测失败：{}。这是检查过程异常，不代表软件未安装。",
        spec.name,
        kind.summary_reason()
    );
    result.issues = vec![make_issue(
        spec,
        kind.as_str(),
        format!("{} 检测过程异常", spec.name),
        format!(
            "检查 {} 时，{}。这是 VibeCheck 检查过程或进程运行环境的问题，不代表 {} 没有安装。",
            spec.name,
            kind.message_clause(),
            spec.name
        ),
        IssueSeverity::High,
        FAILURE_ADVICE,
    )];
    result.details = Some(failure_details(spec, path, kind, runner_error));
    result
}

fn finish_passed(
    spec: &CliSpec,
    mut result: DiagnosticResult,
    path: &Path,
    parsed: ParsedVersion,
) -> DiagnosticResult {
    result.status = DiagnosticStatus::Passed;
    result.detected_version = Some(parsed.version.clone());
    result.executable_path = Some(path.to_string_lossy().into_owned());
    result.metadata.insert(
        "version_source".to_owned(),
        parsed.source.as_str().to_owned(),
    );
    result
        .metadata
        .insert("exit_code".to_owned(), "0".to_owned());
    result.summary = format!(
        "{} 检查通过：已发现 CLI 入口，版本 {}，版本命令执行成功。",
        spec.name, parsed.version
    );
    result.issues.clear();
    let outcome = vec![
        format!("版本输出来源：{}。", parsed.source.as_str()),
        format!("检测到的版本：{}。", parsed.version),
        "退出码：0。".to_owned(),
    ];
    result.details = Some(process_details(spec, path, &outcome, None));
    result
}

fn unknown_reason(kind: UnverifiedKind, exit_code: Option<i32>) -> String {
    match kind {
        UnverifiedKind::Timeout => {
            format!("版本命令超过 {CODING_TOOL_TIMEOUT_MS} 毫秒未完成")
        }
        UnverifiedKind::ExitCode => match exit_code {
            Some(code) => format!("版本命令以非零退出码 {code} 结束"),
            None => "版本命令没有返回可确认的退出码".to_owned(),
        },
        UnverifiedKind::EmptyOutput => "版本命令没有输出任何版本信息".to_owned(),
        UnverifiedKind::UnrecognizedVersion => "版本输出不是可识别的版本格式".to_owned(),
        UnverifiedKind::NotStarted => "未能启动版本检查进程".to_owned(),
    }
}

fn finish_unknown(
    spec: &CliSpec,
    mut result: DiagnosticResult,
    path: &Path,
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
    result.summary = format!("{} 已找到但无法验证：{}。", spec.name, reason);
    result.issues = vec![make_issue(
        spec,
        kind.as_str(),
        format!("{} 无法验证", spec.name),
        format!(
            "已找到 {} 的 CLI 入口，但版本检查没有成功完成：{}。这不能说明软件没有安装。",
            spec.name, reason
        ),
        IssueSeverity::Medium,
        spec.verify_advice,
    )];
    let mut outcome = vec![format!("未完成原因：{reason}。")];
    if let Some(code) = exit_code {
        outcome.push(format!("退出码：{code}。"));
    }
    result.details = Some(process_details(spec, path, &outcome, runner_error));
    result
}

fn effectively_empty(text: &str) -> bool {
    text.trim_matches(|character: char| {
        character.is_whitespace() || character == '\u{feff}' || character == '\0'
    })
    .is_empty()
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
