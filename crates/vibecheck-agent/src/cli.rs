//! Hand-written, dependency-free command-line adapter for `vibecheck-cli`.
//!
//! The parser is deliberately strict: unknown commands/options, unexpected
//! positional arguments, missing values, repeated value options, contradictory
//! values and a non-absolute `--home` are usage errors (exit 2). Runtime failures
//! are exit 1. The module only writes through the `stdout`/`stderr` writers
//! passed to [`run_cli`]; it never prints, reads stdin, or emits ANSI codes.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::Write;
use std::path::PathBuf;

use serde::Serialize;

use crate::service::{
    AgentError, AgentService, Envelope, ScanFormat, ScanOptions, SkillsOptions, TOOL_NAME, VERSION,
    context_for_home,
};
use vibecheck_infrastructure::redact;

/// Help page selector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelpTopic {
    Root,
    Scan,
    Agents,
    Skills,
    Mcp,
    McpList,
    McpInspect,
}

/// A validated CLI invocation (before it is executed).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Scan {
        format: ScanFormat,
        pretty: bool,
        mcp_config: Option<PathBuf>,
    },
    Agents {
        home: Option<PathBuf>,
        pretty: bool,
    },
    Skills {
        home: Option<PathBuf>,
        pretty: bool,
        include_invalid: bool,
    },
    McpList {
        home: Option<PathBuf>,
        pretty: bool,
    },
    McpInspect {
        path: PathBuf,
        pretty: bool,
    },
}

impl Command {
    /// Stable command name used in the JSON envelope (`mcp list`, etc.).
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Scan { .. } => "scan",
            Self::Agents { .. } => "agents",
            Self::Skills { .. } => "skills",
            Self::McpList { .. } => "mcp list",
            Self::McpInspect { .. } => "mcp inspect",
        }
    }
}

/// Result of parsing arguments: either a help/version request or a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseOutcome {
    Help(HelpTopic),
    Version,
    Command(Command),
}

/// Safe, redacted usage error (exit code 2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliParseError {
    message: String,
}

impl CliParseError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: redact(&message.into()),
        }
    }

    /// Redacted human-readable message.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for CliParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for CliParseError {}

/// Parses OS arguments (excluding argv[0]) into a typed action.
///
/// `-h/--help` and `-V/--version` are accepted only as the first argument at
/// the top level; subcommands accept `-h/--help`. A help flag may be combined
/// with otherwise valid subcommand options, but invalid arguments are still
/// rejected first. Repeated boolean flags are harmless; value options
/// (`--format`, `--home`, `--mcp-config`) may appear at most once.
pub fn parse_args<I>(args: I) -> Result<ParseOutcome, CliParseError>
where
    I: IntoIterator<Item = OsString>,
{
    let args: Vec<OsString> = args.into_iter().collect();
    let Some(first) = args.first() else {
        return Err(CliParseError::new(
            "缺少命令。使用 --help 查看用法。可用命令：scan、agents、skills、mcp。",
        ));
    };
    let Some(text) = first.to_str() else {
        return Err(CliParseError::new(format!(
            "未知命令：{}。使用 --help 查看用法。",
            display_token(first)
        )));
    };
    match text {
        "-h" | "--help" => {
            if let Some(extra) = args.get(1) {
                return Err(unexpected_argument(extra));
            }
            Ok(ParseOutcome::Help(HelpTopic::Root))
        }
        "-V" | "--version" => {
            if let Some(extra) = args.get(1) {
                return Err(unexpected_argument(extra));
            }
            Ok(ParseOutcome::Version)
        }
        "scan" => parse_scan(&args[1..]),
        "agents" => parse_agents(&args[1..]),
        "skills" => parse_skills(&args[1..]),
        "mcp" => parse_mcp(&args[1..]),
        _ => Err(CliParseError::new(format!(
            "未知命令：{}。可用命令：scan、agents、skills、mcp。使用 --help 查看用法。",
            display_token(first)
        ))),
    }
}

fn parse_scan(args: &[OsString]) -> Result<ParseOutcome, CliParseError> {
    let mut format: Option<ScanFormat> = None;
    let mut pretty = false;
    let mut mcp_config: Option<PathBuf> = None;
    let mut help = false;
    let mut index = 0;
    while index < args.len() {
        let token = &args[index];
        let Some(text) = token.to_str() else {
            return Err(unknown_option(token));
        };
        match text {
            "-h" | "--help" => {
                help = true;
                index += 1;
            }
            "--pretty" => {
                pretty = true;
                index += 1;
            }
            "--format" => {
                if format.is_some() {
                    return Err(duplicate_option("--format"));
                }
                let value = take_value(args, &mut index, "--format")?;
                let parsed = match value.to_str() {
                    Some("json") => ScanFormat::Json,
                    Some("markdown") => ScanFormat::Markdown,
                    _ => {
                        return Err(CliParseError::new(format!(
                            "--format 的值无效：{}；可用值：json、markdown。",
                            display_token(&value)
                        )));
                    }
                };
                format = Some(parsed);
            }
            "--mcp-config" => {
                if mcp_config.is_some() {
                    return Err(duplicate_option("--mcp-config"));
                }
                let value = take_value(args, &mut index, "--mcp-config")?;
                if value.is_empty() {
                    return Err(CliParseError::new("--mcp-config 需要非空路径。"));
                }
                mcp_config = Some(PathBuf::from(value));
            }
            _ if text.starts_with('-') => return Err(unknown_option(token)),
            _ => return Err(unexpected_argument(token)),
        }
    }
    if help {
        return Ok(ParseOutcome::Help(HelpTopic::Scan));
    }
    Ok(ParseOutcome::Command(Command::Scan {
        format: format.unwrap_or_default(),
        pretty,
        mcp_config,
    }))
}

fn parse_agents(args: &[OsString]) -> Result<ParseOutcome, CliParseError> {
    let mut home: Option<PathBuf> = None;
    let mut pretty = false;
    let mut help = false;
    let mut index = 0;
    while index < args.len() {
        let token = &args[index];
        let Some(text) = token.to_str() else {
            return Err(unknown_option(token));
        };
        match text {
            "-h" | "--help" => {
                help = true;
                index += 1;
            }
            "--pretty" => {
                pretty = true;
                index += 1;
            }
            "--home" => {
                if home.is_some() {
                    return Err(duplicate_option("--home"));
                }
                let value = take_value(args, &mut index, "--home")?;
                home = Some(validate_home(value)?);
            }
            _ if text.starts_with('-') => return Err(unknown_option(token)),
            _ => return Err(unexpected_argument(token)),
        }
    }
    if help {
        return Ok(ParseOutcome::Help(HelpTopic::Agents));
    }
    Ok(ParseOutcome::Command(Command::Agents { home, pretty }))
}

fn parse_skills(args: &[OsString]) -> Result<ParseOutcome, CliParseError> {
    let mut home: Option<PathBuf> = None;
    let mut pretty = false;
    let mut include_invalid = false;
    let mut help = false;
    let mut index = 0;
    while index < args.len() {
        let token = &args[index];
        let Some(text) = token.to_str() else {
            return Err(unknown_option(token));
        };
        match text {
            "-h" | "--help" => {
                help = true;
                index += 1;
            }
            "--pretty" => {
                pretty = true;
                index += 1;
            }
            "--include-invalid" => {
                include_invalid = true;
                index += 1;
            }
            "--home" => {
                if home.is_some() {
                    return Err(duplicate_option("--home"));
                }
                let value = take_value(args, &mut index, "--home")?;
                home = Some(validate_home(value)?);
            }
            _ if text.starts_with('-') => return Err(unknown_option(token)),
            _ => return Err(unexpected_argument(token)),
        }
    }
    if help {
        return Ok(ParseOutcome::Help(HelpTopic::Skills));
    }
    Ok(ParseOutcome::Command(Command::Skills {
        home,
        pretty,
        include_invalid,
    }))
}

fn parse_mcp(args: &[OsString]) -> Result<ParseOutcome, CliParseError> {
    let Some(first) = args.first() else {
        return Err(CliParseError::new(
            "mcp 需要子命令：list 或 inspect。使用 mcp --help 查看用法。",
        ));
    };
    match first.to_str() {
        Some("-h" | "--help") => {
            if let Some(extra) = args.get(1) {
                return Err(unexpected_argument(extra));
            }
            Ok(ParseOutcome::Help(HelpTopic::Mcp))
        }
        Some("list") => parse_mcp_list(&args[1..]),
        Some("inspect") => parse_mcp_inspect(&args[1..]),
        _ => Err(CliParseError::new(format!(
            "未知的 mcp 子命令：{}。可用子命令：list、inspect。",
            display_token(first)
        ))),
    }
}

fn parse_mcp_list(args: &[OsString]) -> Result<ParseOutcome, CliParseError> {
    let mut home: Option<PathBuf> = None;
    let mut pretty = false;
    let mut help = false;
    let mut index = 0;
    while index < args.len() {
        let token = &args[index];
        let Some(text) = token.to_str() else {
            return Err(unknown_option(token));
        };
        match text {
            "-h" | "--help" => {
                help = true;
                index += 1;
            }
            "--pretty" => {
                pretty = true;
                index += 1;
            }
            "--home" => {
                if home.is_some() {
                    return Err(duplicate_option("--home"));
                }
                let value = take_value(args, &mut index, "--home")?;
                home = Some(validate_home(value)?);
            }
            _ if text.starts_with('-') => return Err(unknown_option(token)),
            _ => return Err(unexpected_argument(token)),
        }
    }
    if help {
        return Ok(ParseOutcome::Help(HelpTopic::McpList));
    }
    Ok(ParseOutcome::Command(Command::McpList { home, pretty }))
}

fn parse_mcp_inspect(args: &[OsString]) -> Result<ParseOutcome, CliParseError> {
    let mut path: Option<PathBuf> = None;
    let mut pretty = false;
    let mut help = false;
    let mut index = 0;
    while index < args.len() {
        let token = &args[index];
        if let Some(text) = token.to_str() {
            match text {
                "-h" | "--help" => {
                    help = true;
                    index += 1;
                    continue;
                }
                "--pretty" => {
                    pretty = true;
                    index += 1;
                    continue;
                }
                _ if text.starts_with('-') => return Err(unknown_option(token)),
                _ => {}
            }
        }
        if path.is_some() {
            return Err(CliParseError::new(format!(
                "mcp inspect 只接受一个 <path> 参数；多余参数：{}。",
                display_token(token)
            )));
        }
        if token.is_empty() {
            return Err(CliParseError::new("mcp inspect 的 <path> 不能为空。"));
        }
        path = Some(PathBuf::from(token.clone()));
        index += 1;
    }
    if help {
        return Ok(ParseOutcome::Help(HelpTopic::McpInspect));
    }
    let Some(path) = path else {
        return Err(CliParseError::new(
            "mcp inspect 缺少必需参数 <path>。使用 mcp inspect --help 查看用法。",
        ));
    };
    Ok(ParseOutcome::Command(Command::McpInspect { path, pretty }))
}

fn take_value(
    args: &[OsString],
    index: &mut usize,
    option: &str,
) -> Result<OsString, CliParseError> {
    let Some(value) = args.get(*index + 1) else {
        return Err(CliParseError::new(format!("选项 {option} 缺少值。")));
    };
    if value.to_str().is_some_and(|text| text.starts_with('-')) {
        return Err(CliParseError::new(format!(
            "选项 {option} 缺少值（后面是另一个选项 {}）。",
            display_token(value)
        )));
    }
    *index += 2;
    Ok(value.clone())
}

fn validate_home(value: OsString) -> Result<PathBuf, CliParseError> {
    if value.is_empty() {
        return Err(CliParseError::new("--home 需要一个非空的绝对路径。"));
    }
    let path = PathBuf::from(value);
    if !path.is_absolute() {
        return Err(CliParseError::new(format!(
            "--home 需要绝对路径：{}。",
            display_token(path.as_os_str())
        )));
    }
    Ok(path)
}

fn display_token(value: &OsStr) -> String {
    redact(&value.to_string_lossy())
}

fn unknown_option(token: &OsStr) -> CliParseError {
    CliParseError::new(format!(
        "未知或不支持的选项：{}。使用 --help 查看用法。",
        display_token(token)
    ))
}

fn unexpected_argument(token: &OsStr) -> CliParseError {
    CliParseError::new(format!(
        "多余的参数：{}。使用 --help 查看用法。",
        display_token(token)
    ))
}

fn duplicate_option(option: &str) -> CliParseError {
    CliParseError::new(format!("选项重复：{option}。每个取值选项最多出现一次。"))
}

/// Executes a validated command and returns the exact text for stdout.
///
/// This is shared by [`run_cli`] and can be used by tests; it never writes to
/// stdout/stderr itself. Markdown scans return the raw `ReportGenerator`
/// Markdown document; every JSON command returns a versioned envelope.
pub fn render_command(command: &Command) -> Result<String, AgentError> {
    let service = AgentService::new();
    match command {
        Command::Scan {
            format,
            pretty,
            mcp_config,
        } => {
            let options = ScanOptions {
                format: *format,
                mcp_config: mcp_config.clone(),
            };
            let result = service.scan(&options)?;
            match format {
                ScanFormat::Json => {
                    let data = result.report_json.ok_or_else(|| {
                        AgentError::Serialization("JSON 报告对象缺失。".to_owned())
                    })?;
                    render_envelope("scan", &data, *pretty)
                }
                ScanFormat::Markdown => {
                    let mut content = result.report.content;
                    if !content.ends_with('\n') {
                        content.push('\n');
                    }
                    Ok(content)
                }
            }
        }
        Command::Agents { home, pretty } => {
            let context = context_for_home(home.as_deref());
            let data = service.agents(&context);
            render_envelope("agents", &data, *pretty)
        }
        Command::Skills {
            home,
            pretty,
            include_invalid,
        } => {
            let context = context_for_home(home.as_deref());
            let data = service.skills(
                &context,
                &SkillsOptions {
                    include_invalid: *include_invalid,
                },
            );
            render_envelope("skills", &data, *pretty)
        }
        Command::McpList { home, pretty } => {
            let context = context_for_home(home.as_deref());
            let data = service.mcp_locations(&context);
            render_envelope("mcp list", &data, *pretty)
        }
        Command::McpInspect { path, pretty } => {
            let data = service.inspect_mcp(path)?;
            render_envelope("mcp inspect", &data, *pretty)
        }
    }
}

fn render_envelope<T: Serialize>(
    command: &str,
    data: &T,
    pretty: bool,
) -> Result<String, AgentError> {
    let envelope = Envelope::new(command, data);
    let mut text = if pretty {
        serde_json::to_string_pretty(&envelope)
    } else {
        serde_json::to_string(&envelope)
    }
    .map_err(|error| AgentError::Serialization(error.to_string()))?;
    text.push('\n');
    Ok(text)
}

/// Runs the CLI with explicit writers and returns the process exit code.
///
/// `0` success (including diagnostic findings in a generated report), `1`
/// runtime/output failure, `2` usage error. stdout receives only data or help;
/// stderr receives a single-line JSON error `{"error":{"kind","message"}}` for
/// every failure. No ANSI codes, no interactive input, and all error text is
/// redacted before it is written.
pub fn run_cli(args: &[OsString], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    match parse_args(args.iter().cloned()) {
        Ok(ParseOutcome::Help(topic)) => write_success(stdout, stderr, help_text(topic)),
        Ok(ParseOutcome::Version) => {
            write_success(stdout, stderr, format!("{TOOL_NAME} {VERSION}\n"))
        }
        Ok(ParseOutcome::Command(command)) => match render_command(&command) {
            Ok(output) => write_success(stdout, stderr, output),
            Err(error) => {
                write_error(stderr, error.kind(), &error.to_string());
                1
            }
        },
        Err(error) => {
            write_error(stderr, "invalid_arguments", error.message());
            2
        }
    }
}

fn write_success(stdout: &mut dyn Write, stderr: &mut dyn Write, text: String) -> i32 {
    match stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Ok(()) => 0,
        Err(_) => {
            write_error(stderr, "output_error", "写入标准输出失败。");
            1
        }
    }
}

fn write_error(stderr: &mut dyn Write, kind: &str, message: &str) {
    let safe_message = redact(message);
    let error = serde_json::json!({
        "error": {
            "kind": kind,
            "message": safe_message,
        }
    });
    let mut line = error.to_string();
    line.push('\n');
    let _ = stderr
        .write_all(line.as_bytes())
        .and_then(|()| stderr.flush());
}

/// Returns the complete help text for `topic`.
pub fn help_text(topic: HelpTopic) -> String {
    match topic {
        HelpTopic::Root => ROOT_HELP.to_owned(),
        HelpTopic::Scan => SCAN_HELP.to_owned(),
        HelpTopic::Agents => AGENTS_HELP.to_owned(),
        HelpTopic::Skills => SKILLS_HELP.to_owned(),
        HelpTopic::Mcp => MCP_HELP.to_owned(),
        HelpTopic::McpList => MCP_LIST_HELP.to_owned(),
        HelpTopic::McpInspect => MCP_INSPECT_HELP.to_owned(),
    }
}

const ROOT_HELP: &str = concat!(
    "VibeCheck CLI ",
    env!("CARGO_PKG_VERSION"),
    r#" — 面向 Agent 的只读诊断工具

用法:
  vibecheck-cli <命令> [选项]
  vibecheck-cli --help | -h
  vibecheck-cli --version | -V

命令:
  scan      运行完整只读诊断并输出脱敏报告（默认 JSON，或 Markdown）
  agents    列出已支持的 Agent/客户端位置元数据（不读配置内容、不启动 CLI）
  skills    只读扫描用户级 Skills 并输出清点清单
  mcp       查看已知 MCP 配置位置或静态分析指定配置文件
              vibecheck-cli mcp list [--home <dir>] [--pretty]
              vibecheck-cli mcp inspect <path> [--pretty]

全局选项:
  -h, --help     显示帮助；也可放在子命令后查看该命令帮助（如 scan --help）
  -V, --version  显示版本：vibecheck-cli <version>

输出约定:
  - 成功时 stdout 只输出数据，stderr 为空；无颜色控制码，不等待交互输入。
  - JSON 命令使用统一信封:
    {"schema_version":"1.1","tool":"vibecheck-cli","version":"<version>","command":"<命令>","data":...}
    scan --format json 的 data 是共享 ReportGenerator 生成的脱敏报告对象；
    scan --format markdown 时 stdout 直接输出报告 Markdown 原文（不套信封）。
  - 所有输出经统一 Redactor 脱敏；不写设置/历史/任何用户配置，不执行 MCP 配置中的命令，不访问网络。
  - 诊断发现环境问题（failed/warning/not_found 等）仍属于成功，退出码 0，结论见报告。

退出码:
  0  成功（即使诊断发现问题或静态报告状态为 failed）
  1  运行失败（如 --mcp-config 指定文件无法读取、报告生成或输出失败）
  2  命令行参数错误（未知命令/选项、缺值、重复或矛盾选项、非法 --home）

提示:
  - scan 会启动本机固定工具版本的只读探测（如 git --version），可能耗时数秒。
  - --home <dir> 仅用于隔离/测试：使用该绝对目录解析位置且不读取其他路径环境变量。
  - MCP 静态分析不执行命令、不握手，不输出原始 args/env 值。

使用 `vibecheck-cli <命令> --help` 查看各命令的选项与输出说明。
"#
);

const SCAN_HELP: &str = r#"用法: vibecheck-cli scan [选项]

运行完整只读诊断：系统基础 5 项、开发环境 12 项、Coding 工具 6 项、
可选扩展 Agent 5 项（cursor/copilot/qwen/kimi/droid）及 MCP 静态检查 1 项，共 29 项；
由共享 ReportGenerator 生成与 GUI 同源的脱敏 Full 报告。不写入历史、设置或任何用户文件。

选项:
  --format <json|markdown>  输出格式（默认 json）
  --pretty                  JSON 输出使用缩进美化（对 markdown 无影响）
  --mcp-config <path>       显式指定一个 MCP 配置文件并先做静态分析，再纳入本次报告；
                            缺省时 MCP 项为 skipped，不会自动发现或读取用户配置
  -h, --help                显示本帮助

输出:
  json      统一 JSON 信封（command="scan"），data 为 ReportGenerator 的完整报告对象：
            {product, version, generated_at, scope, included_categories, snapshot,
             health{score, coverage_percent, counts, ...}, results[29], issues[],
             mcp_report?, privacy{redacted:true, ...}}
  markdown  直接输出 ReportGenerator 的 Markdown 报告原文（# VibeCheck Diagnostic Report）

说明:
  - 检查会启动本机固定工具版本探测（例如 git --version），可能耗时数秒；
    绝不会执行 MCP 配置里的 command 或 args，也不做协议握手。
  - 指定配置存在语法/结构问题时仍成功（exit 0），MCP 结果与报告中的状态为 failed；
    文件不存在、无权限、超过大小上限、非 UTF-8 或读取失败则 exit 1。

退出码: 0 成功（含诊断发现问题）；1 运行失败；2 参数错误。
"#;

const AGENTS_HELP: &str = r#"用法: vibecheck-cli agents [选项]

解析并列出已支持的 Agent/客户端目录元数据：id、name、role、cli_command、
is_existing_builtin、config_dir/exists、skills_dirs、mcp_locations（label/path/format/exists）、notes。
只做存在性检查：不启动任何 CLI、不读取配置文件内容、不创建目录、不写文件；输出经统一脱敏。

选项:
  --home <dir>  使用该绝对路径作为 home 且不读取其他路径环境变量（用于隔离/测试）
  --pretty      JSON 缩进美化
  -h, --help    显示本帮助

输出: JSON 信封 command="agents"，data={home, agents:[...]}，agents 按注册表稳定顺序排列。
退出码: 0 成功；2 参数错误。
"#;

const SKILLS_HELP: &str = r#"用法: vibecheck-cli skills [选项]

只读扫描已支持的 Agent 专属 skills 根与共享 <home>/.agents/skills 的直接子目录 SKILL.md 元数据，
输出去重后的 Task-17 inventory。不递归用户项目、不读取脚本内容、不执行、不写文件；输出经统一脱敏。

选项:
  --home <dir>       使用该绝对路径作为 home 且不读取其他路径环境变量（用于隔离/测试）
  --include-invalid  同时列出 status=invalid 的记录（默认只列出 valid 与 warning）
  --pretty           JSON 缩进美化
  -h, --help         显示本帮助

输出: JSON 信封 command="skills"，data 为 inventory 对象并附加:
  schema_version, generated_at, home, roots_scanned, shared_roots,
  skills[{name, description, directory_path, skill_file_path, root, source_kind,
          agent_ids[], status, warnings[]}], issues[], summary{total, valid, warning, invalid},
  include_invalid, total_scanned, excluded_invalid。
说明: summary 统计实际返回的 skills 列表；默认排除的 invalid 数量见 excluded_invalid。
      空目录或不存在的目录正常成功并返回空列表；同名不同路径分别列出，同一物理目录去重并合并 agent_ids。

退出码: 0 成功；2 参数错误。
"#;

const MCP_HELP: &str = r#"用法: vibecheck-cli mcp <子命令> [选项]

子命令:
  list [--home <dir>] [--pretty]   列出已知用户级 MCP 配置位置元数据（去重后的 path/format/exists/agent_id/label/sources）
  inspect <path> [--pretty]        对一个显式指定的 MCP 配置文件做只读静态分析

说明:
  - 两者都是静态只读：不执行配置中的 command/args，不启动服务器，不握手，不写文件，不访问网络。
  - list 只检查文件存在性，不读取配置文件内容；inspect 自动识别标准 JSON/JSONC、Codex/Grok TOML、OpenCode、ZCode、Crush、Cline、Zed、LiveAgent、oi、fx、OpenClaw，并拒绝自动解析 YAML/patch 等专有形状。
  - 输出经统一脱敏，不包含原始 args、env 值、headers 或 URL 凭据。

查看各子命令的完整选项与退出码:
  vibecheck-cli mcp list --help
  vibecheck-cli mcp inspect --help
退出码: 0 成功；1 运行失败（inspect 文件无法读取）；2 参数错误。
"#;

const MCP_LIST_HELP: &str = r#"用法: vibecheck-cli mcp list [选项]

列出由 Task-17/18 生态注册表解析、按路径去重后的已知用户级 MCP 配置位置。
仅做文件存在性检查（metadata），不打开任何配置、不读取内容、不写文件、不启动进程。

选项:
  --home <dir>  使用该绝对路径作为 home 且不读取其他路径环境变量（用于隔离/测试）
  --pretty      JSON 缩进美化
  -h, --help    显示本帮助

输出: JSON 信封 command="mcp list"，data={home, locations:[{path, format, exists, agent_id, label, sources:[{agent_id,label}]}]}
退出码: 0 成功；2 参数错误。
"#;

const MCP_INSPECT_HELP: &str = r#"用法: vibecheck-cli mcp inspect <path> [选项]

对一个显式指定的 MCP 配置文件做只读静态分析（自动识别标准 JSON/JSONC、Codex/Grok TOML、OpenCode、ZCode、Crush、Cline、Zed、LiveAgent、oi、fx、OpenClaw 等适配器；YAML/patch 等专有形状明确不自动解析）。
绝不执行配置中的命令或参数，不启动服务器，不握手，不写文件；不输出原始 args、env 值或 headers。

选项:
  --pretty    JSON 缩进美化
  -h, --help  显示本帮助

输出: JSON 信封 command="mcp inspect"，data 为脱敏后的 McpDiagnosticReport:
  {config_path, analyzed_at, status: passed|warning|failed|unknown, summary, explanation,
   file_checks[], servers[{name, command, argument_count, environment_variable_names[],
   environment_references[{name,defined}], resolved_command_path, working_directory,
   status, summary, checks[]}], static_notice, faq[]}
说明: 语法/结构错误或不支持的格式属于成功的静态分析结论：report.status=failed 且退出码 0。
      文件不存在、无权限、超过大小上限、非 UTF-8 或读取失败则退出码 1。

退出码: 0 成功（含报告状态 failed/warning）；1 运行失败；2 参数错误。
"#;
