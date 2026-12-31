//! Read-only PowerShell availability and version detection.

use std::sync::Arc;

use vibecheck_core::{
    CancellationToken, DiagnosticChecker, DiagnosticResult, DiagnosticStatus, IssueSeverity,
};

use crate::process::{
    ExecutableResolver, ProcessRequest, ProcessRunner, SafeProcessRunner, SystemExecutableResolver,
};
use crate::system::common::{cancelled_result, faq, issue, new_result};

pub const ID: &str = "system.powershell";
pub const NAME: &str = "PowerShell 版本";
pub const WEIGHT: f64 = 2.0;

/// Fixed, audited arguments passed directly as separate argv values.
pub const POWERSHELL_VERSION_ARGS: [&str; 5] = [
    "-NoLogo",
    "-NoProfile",
    "-NonInteractive",
    "-Command",
    "$PSVersionTable.PSVersion.ToString()",
];
pub const POWERSHELL_TIMEOUT_MS: u64 = 10_000;
pub const POWERSHELL_MAX_OUTPUT_CHARS: usize = 2_048;

const NOT_FOUND_RECOMMENDATION: &str = "如开发流程需要 PowerShell，可从 Microsoft Learn 的官方安装指南安装 PowerShell 7；VibeCheck 不会自动安装或修改系统。";
const UNVERIFIED_RECOMMENDATION: &str = "请确认 PowerShell 可手动启动且未被安全软件拦截；VibeCheck 不会修改执行策略、不会加载用户配置，也不会记录原始输出。";

/// Checks `pwsh` first, then `powershell`, using the safe process runner.
pub struct PowerShellChecker {
    resolver: Arc<dyn ExecutableResolver>,
    runner: Arc<dyn ProcessRunner>,
}

impl PowerShellChecker {
    /// Creates the production checker with the Task-01 resolver and runner.
    pub fn new() -> Self {
        let resolver: Arc<dyn ExecutableResolver> = Arc::new(SystemExecutableResolver::new());
        let runner: Arc<dyn ProcessRunner> =
            Arc::new(SafeProcessRunner::with_shared_resolver(resolver.clone()));
        Self { resolver, runner }
    }

    /// Injects shared resolver and runner implementations for deterministic tests.
    pub fn from_shared(
        resolver: Arc<dyn ExecutableResolver>,
        runner: Arc<dyn ProcessRunner>,
    ) -> Self {
        Self { resolver, runner }
    }

    fn base_result() -> DiagnosticResult {
        let mut result = new_result(ID, NAME, WEIGHT);
        result.check_method =
            "只读解析 PATH 定位 pwsh，其次 powershell；使用 SafeProcessRunner 以固定参数 -NoLogo -NoProfile -NonInteractive -Command \"$PSVersionTable.PSVersion.ToString()\" 读取版本，10 秒超时、输出限长并支持取消；不加载用户配置。"
                .to_owned();
        result.explanation = "PowerShell 是 Windows 上常见的命令行与自动化环境，许多开发工具的安装脚本和终端会调用它。VibeCheck 优先查找 PowerShell 7（pwsh），其次查找 Windows PowerShell（powershell）。入口存在但版本读取失败时会标为 Unknown，而不是误报未安装；本项不会执行你的脚本，也不会更改执行策略。"
            .to_owned();
        result.official_url = Some(
            "https://learn.microsoft.com/powershell/scripting/install/installing-powershell-on-windows"
                .to_owned(),
        );
        result.faq = vec![
            faq(
                "为什么优先检查 pwsh？",
                "pwsh 是 PowerShell 7 及更新版本的命令名；Windows 自带的 Windows PowerShell 5.1 命令名是 powershell。优先检查 pwsh 可以识别较新版本，同时仍兼容只带内置版本的电脑。",
            ),
            faq(
                "找到了 PowerShell，但版本显示 Unknown 怎么办？",
                "Unknown 表示找到了入口，但版本读取超时、返回非零退出码，或输出无法识别为版本号；这并不等于未安装。可先手动运行 pwsh 或 powershell 排查启动问题，再重新检查。",
            ),
            faq(
                "检查会执行我的脚本或更改执行策略吗？",
                "不会。检查只使用固定参数读取 $PSVersionTable.PSVersion，不加载用户配置文件，不执行用户提供的脚本，也不修改执行策略。",
            ),
        ];
        result
    }

    fn mark_not_found(mut result: DiagnosticResult) -> DiagnosticResult {
        result.status = DiagnosticStatus::NotFound;
        result.summary = "未找到可用的 PowerShell：已依次检查 pwsh 与 powershell。".to_owned();
        result.details = Some(
            "解析顺序：先 pwsh（PowerShell 7+），再 powershell（Windows PowerShell）。\n解析结果：两个命令名均未在 PATH 中解析到存在的可执行文件。\n说明：未找到不等于系统故障，部分精简系统或自定义环境可能不包含 PowerShell。"
                .to_owned(),
        );
        result.issues.push(issue(
            "powershell.not_found",
            "未找到 PowerShell",
            "已依次检查 pwsh 与 powershell，均未解析到可执行入口。依赖 PowerShell 的开发脚本可能无法运行。",
            IssueSeverity::High,
            Some(NOT_FOUND_RECOMMENDATION),
        ));
        result
    }

    fn mark_version_unknown(
        mut result: DiagnosticResult,
        issue_code: &str,
        title: &str,
        summary: &str,
        message: impl Into<String>,
        error_type: &str,
        exit_code: Option<i32>,
    ) -> DiagnosticResult {
        result.status = DiagnosticStatus::Unknown;
        result.summary = summary.to_owned();
        let mut details = format!(
            "已找到 PowerShell 入口，但未能验证版本（错误类型：{error_type}）。\n入口路径保留在结构化路径字段中；本项不保存原始 stdout、stderr 或错误文本。"
        );
        if let Some(code) = exit_code {
            details.push_str(&format!("\n退出码：{code}"));
        }
        result.details = Some(details);
        result
            .metadata
            .insert("error_type".to_owned(), error_type.to_owned());
        if let Some(code) = exit_code {
            result
                .metadata
                .insert("exit_code".to_owned(), code.to_string());
        }
        result.issues.push(issue(
            issue_code,
            title,
            message,
            IssueSeverity::Medium,
            Some(UNVERIFIED_RECOMMENDATION),
        ));
        result
    }
}

impl Default for PowerShellChecker {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagnosticChecker for PowerShellChecker {
    fn id(&self) -> &str {
        ID
    }

    fn name(&self) -> &str {
        NAME
    }

    fn category(&self) -> vibecheck_core::DiagnosticCategory {
        vibecheck_core::DiagnosticCategory::System
    }

    fn check(&self, cancel: &CancellationToken) -> DiagnosticResult {
        let mut result = Self::base_result();
        if cancel.is_cancelled() {
            return cancelled_result(result);
        }

        let (command, path) = if let Some(path) = self.resolver.resolve("pwsh") {
            ("pwsh", path)
        } else if let Some(path) = self.resolver.resolve("powershell") {
            ("powershell", path)
        } else {
            if cancel.is_cancelled() {
                return cancelled_result(result);
            }
            return Self::mark_not_found(result);
        };

        result.executable_path = Some(path.display().to_string());
        result
            .metadata
            .insert("entry_command".to_owned(), command.to_owned());
        result.metadata.insert(
            "entry_family".to_owned(),
            if command == "pwsh" {
                "powershell_7"
            } else {
                "windows_powershell"
            }
            .to_owned(),
        );
        if cancel.is_cancelled() {
            return cancelled_result(result);
        }

        let request = ProcessRequest::new(path)
            .args(POWERSHELL_VERSION_ARGS.iter().copied())
            .timeout_ms(POWERSHELL_TIMEOUT_MS)
            .max_output_chars(POWERSHELL_MAX_OUTPUT_CHARS);
        let outcome = self.runner.run(&request, cancel);
        if cancel.is_cancelled() || outcome.cancelled {
            return cancelled_result(result);
        }
        if outcome.timed_out {
            return Self::mark_version_unknown(
                result,
                "powershell.version_timeout",
                "PowerShell 版本检查超时",
                "已找到 PowerShell 入口，但版本检查超时，暂时无法确认版本。",
                "已找到 PowerShell 入口，但版本检查在超时前未完成；入口存在不等于版本可用。",
                "timeout",
                None,
            );
        }
        if !outcome.started {
            return Self::mark_version_unknown(
                result,
                "powershell.probe_not_started",
                "PowerShell 版本检查未启动",
                "已找到 PowerShell 入口，但版本检查未能启动，暂时无法确认版本。",
                "已找到 PowerShell 入口，但未能启动版本检测进程。",
                "not_started",
                None,
            );
        }
        if outcome.error_message.is_some() || outcome.exit_code.is_none() {
            return Self::mark_version_unknown(
                result,
                "powershell.version_probe_error",
                "PowerShell 版本检查异常",
                "已找到 PowerShell 入口，但版本检查未正常完成，暂时无法确认版本。",
                "版本检测进程运行期间发生内部错误或未返回退出码。",
                "runner_error",
                outcome.exit_code,
            );
        }

        match outcome.exit_code {
            Some(0) => {}
            Some(code) => {
                return Self::mark_version_unknown(
                    result,
                    "powershell.version_nonzero_exit",
                    "PowerShell 版本检查返回错误",
                    "已找到 PowerShell 入口，但版本检查返回非零退出码，暂时无法确认版本。",
                    format!("版本检测进程以退出码 {code} 结束，未能正常读取版本。"),
                    "nonzero_exit",
                    Some(code),
                );
            }
            None => {
                return Self::mark_version_unknown(
                    result,
                    "powershell.version_probe_error",
                    "PowerShell 版本检查异常",
                    "已找到 PowerShell 入口，但版本检查未正常完成，暂时无法确认版本。",
                    "版本检测进程未返回退出码。",
                    "runner_error",
                    None,
                );
            }
        }

        let Some(version) = parse_version_output(&outcome.stdout) else {
            return Self::mark_version_unknown(
                result,
                "powershell.version_unparseable",
                "PowerShell 版本输出无法识别",
                "已找到 PowerShell 入口，但返回内容无法识别为版本号，暂时无法确认版本。",
                "版本检测进程正常结束，但输出不能解析为有效的 PowerShell 版本号。",
                "unparseable_output",
                None,
            );
        };

        result.status = DiagnosticStatus::Passed;
        result.detected_version = Some(version.clone());
        result.summary = format!("已找到 PowerShell {version}（{command}），可正常读取版本。");
        result.details = Some(format!(
            "检测入口：{command}（{}）\n已识别版本：{version}\n解析顺序：优先 pwsh，其次 powershell。\n只读说明：使用固定安全参数读取版本，未执行用户脚本，未修改执行策略；路径仅保存在结构化路径字段中。",
            if command == "pwsh" {
                "PowerShell 7+"
            } else {
                "Windows PowerShell"
            }
        ));
        result
    }
}

fn parse_version_output(stdout: &str) -> Option<String> {
    // Windows PowerShell can emit UTF-16LE on redirected stdout. The safe
    // runner decodes bytes as UTF-8, so ASCII version digits may retain NULs
    // or replacement characters around a byte-order mark.
    let cleaned: String = stdout
        .chars()
        .filter(|character| !matches!(character, '\0' | '\u{FEFF}'))
        .collect();
    let mut candidate = cleaned.trim().trim_matches('\u{FFFD}').trim();
    if candidate.is_empty() {
        return None;
    }
    for prefix in ["PowerShell", "pwsh"] {
        if candidate.len() > prefix.len()
            && candidate
                .get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        {
            let rest = &candidate[prefix.len()..];
            if rest.chars().next().is_some_and(|ch| ch.is_whitespace()) {
                candidate = rest.trim();
                break;
            }
        }
    }
    if let Some(rest) = candidate
        .strip_prefix('v')
        .or_else(|| candidate.strip_prefix('V'))
        && rest
            .as_bytes()
            .first()
            .is_some_and(|byte| byte.is_ascii_digit())
    {
        candidate = rest;
    }
    normalize_version_token(candidate)
}

fn normalize_version_token(token: &str) -> Option<String> {
    if token.is_empty()
        || token
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
    {
        return None;
    }
    let suffix_index = token.find(['-', '+']);
    let (core, suffix) = match suffix_index {
        Some(index) => (&token[..index], Some(&token[index..])),
        None => (token, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    if !(2..=4).contains(&parts.len()) {
        return None;
    }
    let mut numbers = Vec::with_capacity(parts.len());
    for part in parts {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        numbers.push(part.parse::<u32>().ok()?);
    }
    if numbers[0] == 0 {
        return None;
    }
    if let Some(suffix) = suffix {
        let suffix_bytes = suffix.as_bytes();
        if suffix_bytes.len() < 2 {
            return None;
        }
        let tail = &suffix_bytes[1..];
        if tail[0] == b'-' || tail[0] == b'+' {
            return None;
        }
        if !tail
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'.' | b'-' | b'+'))
        {
            return None;
        }
    }
    let mut normalized = numbers
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(".");
    if let Some(suffix) = suffix {
        normalized.push_str(suffix);
    }
    Some(normalized)
}
