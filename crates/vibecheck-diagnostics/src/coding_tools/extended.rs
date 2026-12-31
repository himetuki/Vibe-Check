//! Optional, zero-weight CLI detection for additional Coding Agents.
//!
//! These checkers are separate from the four required 1.0 Coding CLI tools and
//! from the two optional GUI checkers. Every checker resolves one bare command,
//! invokes only the fixed `--version` argument through the bounded safe runner,
//! and keeps only the parsed version token. Raw process output is discarded.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

use vibecheck_core::{
    CancellationToken, DiagnosticCategory, DiagnosticChecker, DiagnosticGroup, DiagnosticIssue,
    DiagnosticResult, DiagnosticStatus, FaqEntry, IssueSeverity,
};

use super::parser::parse_extended_version;
use super::{CODING_TOOL_MAX_OUTPUT_CHARS, CODING_TOOL_TIMEOUT_MS, CODING_TOOL_VERSION_ARGS};
use crate::process::{
    ExecutableResolver, ProcessRequest, ProcessRunner, SafeProcessRunner, SystemExecutableResolver,
};

/// One optional extended Coding Agent CLI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExtendedCodingAgent {
    Cursor,
    Copilot,
    Qwen,
    Kimi,
    Droid,
}

impl ExtendedCodingAgent {
    /// Extended checkers in stable registration order.
    pub const ALL: [Self; 5] = [
        Self::Cursor,
        Self::Copilot,
        Self::Qwen,
        Self::Kimi,
        Self::Droid,
    ];

    fn index(self) -> usize {
        match self {
            Self::Cursor => 0,
            Self::Copilot => 1,
            Self::Qwen => 2,
            Self::Kimi => 3,
            Self::Droid => 4,
        }
    }

    pub(crate) fn spec(self) -> &'static ExtendedCliSpec {
        &EXTENDED_CLI_SPECS[self.index()]
    }

    /// Stable Agent id from the Task-17 ecosystem registry (`cursor`, ...).
    pub fn agent_id(self) -> &'static str {
        self.spec().agent_id
    }

    /// Diagnostic result identifier (`agent.<id>`).
    pub fn id(self) -> &'static str {
        self.spec().id
    }

    /// Human-readable product name.
    pub fn name(self) -> &'static str {
        self.spec().name
    }

    /// Bare command resolved through the read-only executable resolver.
    pub fn command(self) -> &'static str {
        self.spec().command
    }

    /// Optional checks never affect the health score.
    pub fn weight(self) -> f64 {
        0.0
    }

    /// Every extended Coding Agent checker is optional.
    pub fn is_optional(self) -> bool {
        true
    }
}

pub(crate) struct ExtendedCliSpec {
    pub(crate) agent_id: &'static str,
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) command: &'static str,
    pub(crate) official_url: &'static str,
    pub(crate) explanation: &'static str,
    pub(crate) check_method: &'static str,
    pub(crate) labels: &'static [&'static str],
    pub(crate) faq: &'static [(&'static str, &'static str)],
    pub(crate) install_advice: &'static str,
    pub(crate) verify_advice: &'static str,
}

static EXTENDED_CLI_SPECS: [ExtendedCliSpec; 5] = [
    ExtendedCliSpec {
        agent_id: "cursor",
        id: "agent.cursor",
        name: "Cursor",
        command: "cursor-agent",
        official_url: "https://cursor.com/cli",
        explanation: "Cursor CLI 是 Cursor 提供的终端编码代理。本项属于 1.1 扩展可选检测，只检查 `cursor-agent` 的入口与版本，不验证 Cursor 编辑器、账号、模型或项目配置；权重为 0，不计分。",
        check_method: "只读解析 PATH 中的 `cursor-agent` 入口，仅对第一个命中的文件通过安全进程运行器执行固定参数 `cursor-agent --version`。超时 8000 毫秒，标准输出与标准错误各最多保留 4096 个字符；这是扩展可选检查，权重为 0，不进入交互模式，也不执行编码任务。",
        labels: &["cursor-agent", "cursor agent", "cursor cli", "cursor"],
        faq: &[
            (
                "为什么提示未发现可选 CLI？",
                "表示当前 PATH 中没有解析到 `cursor-agent` 入口，可能是未安装或安装目录不在 PATH。此项为扩展可选检查，缺失不会降低健康度、覆盖率或扣分；未发现 CLI 也不代表 Cursor 编辑器未安装。",
            ),
            (
                "为什么找到了入口却显示无法验证？",
                "已找到 `cursor-agent` 入口，但固定版本命令超时、失败、无输出或输出不是可识别的版本格式。入口路径会保留；请手动运行 `cursor-agent --version` 排查，不要直接认定未安装。",
            ),
            (
                "这项检查会启动交互会话或读取凭据吗？",
                "不会主动进入交互会话或读取账号、项目配置；只通过安全运行器执行固定参数 `--version`，超时与输出均有上限，结果只保留解析出的版本号，不保存原始输出。",
            ),
        ],
        install_advice: "此项为可选扩展检测，不影响评分。如需使用 Cursor CLI，请参考其官方文档安装，并确认 `cursor-agent` 所在目录位于 PATH；VibeCheck 不会自动安装或修改 PATH。",
        verify_advice: "请在终端手动运行 `cursor-agent --version`，确认能快速输出版本号并检查入口是否完整；这是可选检查，不需要为检测而重装软件。",
    },
    ExtendedCliSpec {
        agent_id: "copilot",
        id: "agent.copilot",
        name: "GitHub Copilot CLI",
        command: "copilot",
        official_url: "https://github.com/features/copilot/cli",
        explanation: "GitHub Copilot CLI 是 GitHub 提供的终端编码代理。本项属于 1.1 扩展可选检测，只检查 `copilot` 入口与版本，不验证 GitHub 登录、订阅或编辑器扩展；权重为 0，不计分。",
        check_method: "只读解析 PATH 中的 `copilot` 入口，仅对第一个命中的文件通过安全进程运行器执行固定参数 `copilot --version`。超时 8000 毫秒，标准输出与标准错误各最多保留 4096 个字符；这是扩展可选检查，权重为 0，不进入交互模式，也不执行编码任务。",
        labels: &[
            "github copilot cli",
            "github copilot",
            "copilot cli",
            "copilot",
        ],
        faq: &[
            (
                "未发现 Copilot CLI 会影响评分吗？",
                "不会。这是扩展可选检查，权重为 0；缺失、失败或无法验证都不会降低健康度或覆盖率。它只表示当前 PATH 中没有解析到 `copilot` 可执行入口。",
            ),
            (
                "为什么找到了入口却显示无法验证？",
                "已找到 `copilot` 入口，但固定版本命令超时、非零退出、无输出或输出无法识别。入口路径会保留；请手动运行 `copilot --version` 排查，不要直接认定未安装。",
            ),
            (
                "检测会登录 GitHub 或执行 Copilot 任务吗？",
                "不会。只通过安全运行器执行固定参数 `--version`，不传入提示词或仓库参数，不读取账号与项目配置；结果只保留解析出的版本号，不保存原始输出。",
            ),
        ],
        install_advice: "此项为可选扩展检测，不影响评分。如需使用 GitHub Copilot CLI，请参考官方说明安装，并确认 `copilot` 所在目录位于 PATH；VibeCheck 不会自动安装、登录或修改 PATH。",
        verify_advice: "请在终端手动运行 `copilot --version`，确认能快速输出版本号；这是可选检查，不需要为检测而重装软件。",
    },
    ExtendedCliSpec {
        agent_id: "qwen",
        id: "agent.qwen",
        name: "Qwen Code",
        command: "qwen",
        official_url: "https://github.com/QwenLM/qwen-code",
        explanation: "Qwen Code 是通义千问提供的开源终端编码代理。本项属于 1.1 扩展可选检测，只检查 `qwen` 入口与版本，不验证模型供应商、API Key 或账号配置；权重为 0，不计分。",
        check_method: "只读解析 PATH 中的 `qwen` 入口，仅对第一个命中的文件通过安全进程运行器执行固定参数 `qwen --version`。超时 8000 毫秒，标准输出与标准错误各最多保留 4096 个字符；这是扩展可选检查，权重为 0，不进入交互模式，也不执行编码任务。",
        labels: &["qwen code", "qwen-code", "qwen cli", "qwen"],
        faq: &[
            (
                "未发现 Qwen Code 会影响评分吗？",
                "不会。这是扩展可选检查，权重为 0，不影响健康度与覆盖率。只表示当前 PATH 没有解析到 `qwen` 入口；未发现也不代表其它 Qwen 工具未安装。",
            ),
            (
                "为什么找到了入口却显示无法验证？",
                "已找到 `qwen` 入口，但固定版本命令超时、失败、无输出或输出无法识别。入口路径会保留；请手动运行 `qwen --version` 排查，不要直接认定未安装。",
            ),
            (
                "检测会读取模型配置或 API Key 吗？",
                "不会。只通过安全运行器执行固定参数 `--version`，超时与输出均有上限；不读取模型配置、环境变量值或项目文件，结果只保留解析出的版本号。",
            ),
        ],
        install_advice: "此项为可选扩展检测，不影响评分。如需使用 Qwen Code，请参考其官方仓库安装，并确认 `qwen` 所在目录位于 PATH；VibeCheck 不会自动安装、登录或修改模型配置。",
        verify_advice: "请在终端手动运行 `qwen --version`，确认能快速输出版本号；这是可选检查，不需要为检测而重装软件。",
    },
    ExtendedCliSpec {
        agent_id: "kimi",
        id: "agent.kimi",
        name: "Kimi Code",
        command: "kimi",
        official_url: "https://github.com/MoonshotAI/kimi-cli",
        explanation: "Kimi Code 是月之暗面提供的终端编码代理。本项属于 1.1 扩展可选检测，只检查 `kimi` 入口与版本，不验证账号、模型供应商或 MCP 配置；权重为 0，不计分。",
        check_method: "只读解析 PATH 中的 `kimi` 入口，仅对第一个命中的文件通过安全进程运行器执行固定参数 `kimi --version`。超时 8000 毫秒，标准输出与标准错误各最多保留 4096 个字符；这是扩展可选检查，权重为 0，不进入交互模式，也不执行编码任务。",
        labels: &["kimi code", "kimi-code", "kimi cli", "kimi-cli", "kimi"],
        faq: &[
            (
                "未发现 Kimi Code 会影响评分吗？",
                "不会。这是扩展可选检查，权重为 0；缺失不降低健康度或覆盖率。只表示当前 PATH 没有解析到 `kimi` 入口，可能是未安装或安装目录未加入 PATH。",
            ),
            (
                "为什么找到了入口却显示无法验证？",
                "已找到 `kimi` 入口，但固定版本命令超时、失败、无输出或输出无法识别。入口路径会保留；请手动运行 `kimi --version` 排查，不要直接认定未安装。",
            ),
            (
                "检测会读取 Kimi 的配置或登录状态吗？",
                "不会。只通过安全运行器执行固定参数 `--version`，不读取配置文件、凭据或项目目录；结果只保留解析出的版本号，不保存原始输出。",
            ),
        ],
        install_advice: "此项为可选扩展检测，不影响评分。如需使用 Kimi Code，请参考其官方说明安装，并确认 `kimi` 所在目录位于 PATH；VibeCheck 不会自动安装、登录或修改配置。",
        verify_advice: "请在终端手动运行 `kimi --version`，确认能快速输出版本号；这是可选检查，不需要为检测而重装软件。",
    },
    ExtendedCliSpec {
        agent_id: "droid",
        id: "agent.droid",
        name: "Factory Droid",
        command: "droid",
        official_url: "https://factory.ai/",
        explanation: "Factory Droid 是 Factory 提供的终端编码代理。本项属于 1.1 扩展可选检测，只检查 `droid` 入口与版本，不验证 Factory 账号、模型或 MCP 配置；权重为 0，不计分。",
        check_method: "只读解析 PATH 中的 `droid` 入口，仅对第一个命中的文件通过安全进程运行器执行固定参数 `droid --version`。超时 8000 毫秒，标准输出与标准错误各最多保留 4096 个字符；这是扩展可选检查，权重为 0，不进入交互模式，也不执行编码任务。",
        labels: &["factory droid", "factory cli", "droid cli", "droid"],
        faq: &[
            (
                "未发现 Factory Droid 会影响评分吗？",
                "不会。这是扩展可选检查，权重为 0，不影响健康度与覆盖率。只表示当前 PATH 没有解析到 `droid` 入口；未发现不代表其它 Factory 工具未安装。",
            ),
            (
                "为什么找到了入口却显示无法验证？",
                "已找到 `droid` 入口，但固定版本命令超时、失败、无输出或输出无法识别。入口路径会保留；请手动运行 `droid --version` 排查，不要直接认定未安装。",
            ),
            (
                "检测会读取 Droid 的配置或启动会话吗？",
                "不会。只通过安全运行器执行固定参数 `--version`，不进入交互会话，不读取账号、模型或项目配置；结果只保留解析出的版本号，不保存原始输出。",
            ),
        ],
        install_advice: "此项为可选扩展检测，不影响评分。如需使用 Factory Droid，请参考其官方说明安装，并确认 `droid` 所在目录位于 PATH；VibeCheck 不会自动安装、登录或修改配置。",
        verify_advice: "请在终端手动运行 `droid --version`，确认能快速输出版本号；这是可选检查，不需要为检测而重装软件。",
    },
];

/// Injectable optional checker for one extended Coding Agent CLI.
pub struct EcosystemAgentChecker {
    agent: ExtendedCodingAgent,
    resolver: Arc<dyn ExecutableResolver>,
    runner: Arc<dyn ProcessRunner>,
}

impl EcosystemAgentChecker {
    /// Creates a checker backed by the real host PATH resolver and safe runner.
    pub fn new(agent: ExtendedCodingAgent) -> Self {
        Self::with_system_dependencies(agent)
    }

    /// Creates a checker backed by the real host dependencies.
    pub fn with_system_dependencies(agent: ExtendedCodingAgent) -> Self {
        let resolver: Arc<dyn ExecutableResolver> = Arc::new(SystemExecutableResolver::new());
        let runner: Arc<dyn ProcessRunner> = Arc::new(SafeProcessRunner::with_shared_resolver(
            Arc::clone(&resolver),
        ));
        Self::with_dependencies(agent, resolver, runner)
    }

    /// Creates a checker with injected resolution and process execution.
    pub fn with_dependencies(
        agent: ExtendedCodingAgent,
        resolver: Arc<dyn ExecutableResolver>,
        runner: Arc<dyn ProcessRunner>,
    ) -> Self {
        Self {
            agent,
            resolver,
            runner,
        }
    }

    /// Returns which extended Agent CLI this checker inspects.
    pub fn agent(&self) -> ExtendedCodingAgent {
        self.agent
    }

    fn check_inner(&self, cancel: &CancellationToken) -> DiagnosticResult {
        let spec = self.agent.spec();
        let mut result = base_result(self.agent);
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
                return finish_failed(spec, result, None, FailureKind::ResolverPanic);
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
                return finish_failed(spec, result, Some(&path), FailureKind::RunnerPanic);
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
            return finish_unknown(
                spec,
                result,
                &path,
                UnverifiedKind::NotStarted,
                execution.exit_code,
            );
        }

        // A runner infrastructure error is not the Agent CLI failing its
        // version command. Keep the raw runner error out of every field.
        if execution.error_message.is_some() {
            return finish_failed(
                spec,
                result,
                Some(&path),
                FailureKind::RunnerInfrastructureError,
            );
        }

        if execution.timed_out {
            return finish_unknown(
                spec,
                result,
                &path,
                UnverifiedKind::Timeout,
                execution.exit_code,
            );
        }

        if execution.exit_code != Some(0) {
            return finish_unknown(
                spec,
                result,
                &path,
                UnverifiedKind::ExitCode,
                execution.exit_code,
            );
        }

        if effectively_empty(&execution.stdout) && effectively_empty(&execution.stderr) {
            return finish_unknown(
                spec,
                result,
                &path,
                UnverifiedKind::EmptyOutput,
                execution.exit_code,
            );
        }

        match parse_extended_version(spec.labels, &execution.stdout, &execution.stderr) {
            Some(parsed) => finish_passed(spec, result, &path, parsed),
            None => finish_unknown(
                spec,
                result,
                &path,
                UnverifiedKind::UnrecognizedVersion,
                execution.exit_code,
            ),
        }
    }
}

impl DiagnosticChecker for EcosystemAgentChecker {
    fn id(&self) -> &str {
        self.agent.id()
    }

    fn name(&self) -> &str {
        self.agent.name()
    }

    fn category(&self) -> DiagnosticCategory {
        DiagnosticCategory::CodingTools
    }

    fn check(&self, cancel: &CancellationToken) -> DiagnosticResult {
        self.check_inner(cancel)
    }
}

/// Real-host factory for the five optional extended Coding Agent checkers.
///
/// Registration order: Cursor, GitHub Copilot CLI, Qwen Code, Kimi Code,
/// Factory Droid. This factory is separate from [`super::coding_tool_checkers`],
/// which keeps its 1.0 six-checker composition unchanged.
pub fn ecosystem_agent_checkers() -> Vec<Arc<dyn DiagnosticChecker>> {
    let resolver: Arc<dyn ExecutableResolver> = Arc::new(SystemExecutableResolver::new());
    let runner: Arc<dyn ProcessRunner> = Arc::new(SafeProcessRunner::with_shared_resolver(
        Arc::clone(&resolver),
    ));
    ecosystem_agent_checkers_with(resolver, runner)
}

/// Five optional extended checkers sharing injected resolver and runner.
pub fn ecosystem_agent_checkers_with(
    resolver: Arc<dyn ExecutableResolver>,
    runner: Arc<dyn ProcessRunner>,
) -> Vec<Arc<dyn DiagnosticChecker>> {
    ExtendedCodingAgent::ALL
        .iter()
        .map(|&agent| {
            Arc::new(EcosystemAgentChecker::with_dependencies(
                agent,
                Arc::clone(&resolver),
                Arc::clone(&runner),
            )) as Arc<dyn DiagnosticChecker>
        })
        .collect()
}

fn base_result(agent: ExtendedCodingAgent) -> DiagnosticResult {
    let spec = agent.spec();
    let mut result = DiagnosticResult::new(
        spec.id,
        spec.name,
        DiagnosticCategory::CodingTools,
        DiagnosticGroup::CodingTools,
    );
    result.status = DiagnosticStatus::Unknown;
    result.weight = 0.0;
    result.warning_credit = 0.5;
    result.is_optional = true;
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
        .insert("tier".to_owned(), "extended".to_owned());
    result
        .metadata
        .insert("agent_id".to_owned(), spec.agent_id.to_owned());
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
            Self::ResolverPanic => "解析可执行入口时发生内部异常（panic）",
            Self::RunnerPanic => "执行版本检查时发生内部异常（panic）",
            Self::RunnerInfrastructureError => "版本检查进程已启动，但运行器返回基础设施错误",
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
    spec: &ExtendedCliSpec,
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
    spec: &ExtendedCliSpec,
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
    result.summary = format!(
        "可选扩展 CLI {} 检查已取消，未完成验证（不影响评分）。",
        spec.name
    );
    result.issues = vec![make_issue(
        spec,
        "cancelled",
        "检查已取消".to_owned(),
        format!(
            "{} 的可选扩展检查在完成前被取消，没有生成有效结论。",
            spec.name
        ),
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
    lines.push("未保存原始版本命令输出；这是可选扩展检查，权重为 0，不影响评分。".to_owned());
    result.details = Some(lines.join("\n"));
    result
}

fn finish_not_found(spec: &ExtendedCliSpec, mut result: DiagnosticResult) -> DiagnosticResult {
    result.status = DiagnosticStatus::Skipped;
    result.detected_version = None;
    result.executable_path = None;
    result
        .metadata
        .insert("failure_kind".to_owned(), "optional_not_found".to_owned());
    result.summary = format!(
        "未发现 {} CLI（可选扩展检查已跳过，不影响评分）。",
        spec.name
    );
    result.issues = vec![make_issue(
        spec,
        "optional_not_found",
        format!("未发现可选 CLI {}", spec.name),
        format!(
            "当前 PATH 的可执行入口解析中没有找到 `{}`（{} 的可选扩展 CLI）。这是扩展可选检查，权重为 0，不影响健康度或覆盖率；未发现可能是未安装或安装目录不在 PATH，未启动任何进程。",
            spec.command, spec.name
        ),
        IssueSeverity::Info,
        spec.install_advice,
    )];
    result.details = Some(format!(
        "已尝试的命令名：{}。\n解析结果：未在只读的 PATH 来源中找到可执行文件；未启动任何版本检查进程。\n这是可选扩展检查，权重为 0，缺失不影响评分；图形界面或其它 Agent 的检查结果相互独立。",
        spec.command
    ));
    result
}

fn process_details(spec: &ExtendedCliSpec, path: &Path, outcome_lines: &[String]) -> String {
    let mut lines = vec![
        format!("实际解析入口：{}", path.to_string_lossy()),
        format!("命中的命令名：{}", spec.command),
        format!("固定版本参数：{}", CODING_TOOL_VERSION_ARGS.join(" ")),
        format!(
            "检查边界：超时 {CODING_TOOL_TIMEOUT_MS} 毫秒；标准输出与标准错误各最多保留 {CODING_TOOL_MAX_OUTPUT_CHARS} 个字符；未进入交互模式。"
        ),
    ];
    lines.extend(outcome_lines.iter().cloned());
    lines.push("原始版本命令输出不会写入结果或元数据。".to_owned());
    lines.push("这是可选扩展检查，权重为 0，不影响评分。".to_owned());
    lines.join("\n")
}

fn finish_failed(
    spec: &ExtendedCliSpec,
    mut result: DiagnosticResult,
    path: Option<&Path>,
    kind: FailureKind,
) -> DiagnosticResult {
    result.status = DiagnosticStatus::Failed;
    result.detected_version = None;
    result.executable_path = path.map(|value| value.to_string_lossy().into_owned());
    result
        .metadata
        .insert("failure_kind".to_owned(), kind.as_str().to_owned());
    result.summary = format!(
        "可选扩展 CLI {} 检测失败：{}。这是检查过程异常，不代表软件未安装，也不影响评分。",
        spec.name,
        kind.summary_reason()
    );
    result.issues = vec![make_issue(
        spec,
        kind.as_str(),
        format!("{} 可选检测过程异常", spec.name),
        format!(
            "检查 {} 时，{}。这是 VibeCheck 检查过程或进程运行环境的问题，不代表 {} 没有安装；该项为可选扩展检查，权重为 0，不影响评分。",
            spec.name,
            kind.message_clause(),
            spec.name
        ),
        IssueSeverity::Medium,
        "请稍后重新检查；若问题持续，请关闭并重新打开 VibeCheck，并检查安全软件是否拦截了 VibeCheck 的子进程。VibeCheck 不会自动修复系统。",
    )];
    let details = if let Some(path) = path {
        process_details(
            spec,
            path,
            &[format!(
                "异常类型：{}。原始运行器错误信息未写入结果。",
                kind.summary_reason()
            )],
        )
    } else {
        format!(
            "命中的命令名：{}。\n固定版本参数：{}。\n异常类型：{}。\n未形成有效结论，未启动任何版本检查进程；不能据此判断软件是否安装。这是可选扩展检查，权重为 0，不影响评分。",
            spec.command,
            CODING_TOOL_VERSION_ARGS.join(" "),
            kind.summary_reason()
        )
    };
    result.details = Some(details);
    result
}

fn finish_passed(
    spec: &ExtendedCliSpec,
    mut result: DiagnosticResult,
    path: &Path,
    parsed: super::parser::ParsedVersion,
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
        "可选扩展 CLI {} 已发现：版本 {}，版本命令执行成功（不影响评分）。",
        spec.name, parsed.version
    );
    result.issues.clear();
    let outcome = vec![
        format!("版本输出来源：{}。", parsed.source.as_str()),
        format!("检测到的版本：{}。", parsed.version),
        "退出码：0。".to_owned(),
    ];
    result.details = Some(process_details(spec, path, &outcome));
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
    spec: &ExtendedCliSpec,
    mut result: DiagnosticResult,
    path: &Path,
    kind: UnverifiedKind,
    exit_code: Option<i32>,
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
    result.summary = format!(
        "可选扩展 CLI {} 已找到但无法验证：{}（不影响评分）。",
        spec.name, reason
    );
    result.issues = vec![make_issue(
        spec,
        kind.as_str(),
        format!("{} 可选版本检查无法验证", spec.name),
        format!(
            "已找到 {} 的 CLI 入口，但版本检查没有成功完成：{}。这不代表软件没有安装；该项为可选扩展检查，权重为 0，不影响评分。",
            spec.name, reason
        ),
        IssueSeverity::Low,
        spec.verify_advice,
    )];
    let mut outcome = vec![format!("未完成原因：{reason}。")];
    if let Some(code) = exit_code {
        outcome.push(format!("退出码：{code}。"));
    }
    result.details = Some(process_details(spec, path, &outcome));
    result
}

fn effectively_empty(text: &str) -> bool {
    text.trim_matches(|character: char| {
        character.is_whitespace() || character == '\u{feff}' || character == '\0'
    })
    .is_empty()
}
