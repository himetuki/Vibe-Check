//! Serializable, privacy-safe models for static MCP configuration checks.
//!
//! These models intentionally have no field for MCP argument values or
//! environment-variable values. Only the command text itself, the argument
//! count, environment-variable names, and variable-reference names with a
//! defined flag may cross from the parser into reports and snapshots.

use serde::{Deserialize, Serialize};

use crate::model::FaqEntry;

/// Contractual identifier of the aggregate MCP diagnostic checker.
pub const MCP_CONFIG_CHECKER_ID: &str = "mcp.config";
/// Human-readable checker name used by the orchestrator.
pub const MCP_CONFIG_CHECKER_NAME: &str = "MCP 配置静态检查";
/// Fixed category weight for the MCP checker.
pub const MCP_CONFIG_WEIGHT: f64 = 25.0;
/// Mandatory wording carried by summaries and explanations of every MCP check.
pub const MCP_STATIC_BOUNDARY_ZH: &str =
    "仅静态检查，不代表进程可运行，也不代表已完成 MCP 协议握手。";
/// Official protocol documentation opened only on an explicit user action.
pub const MCP_OFFICIAL_URL: &str = "https://modelcontextprotocol.io/";
/// Description of how VibeCheck obtains an MCP result.
pub const MCP_STATIC_CHECK_METHOD_ZH: &str = "MCP JSON 只读解析、命令文件系统解析、工作目录可访问性检查与环境变量存在性静态检查（不执行命令、不握手）";

/// Outcome of one static MCP check (file-level, server-level, or aggregate).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpCheckOutcome {
    Passed,
    Warning,
    Failed,
    Unknown,
}

impl McpCheckOutcome {
    /// Short simplified-Chinese label suitable for badges and text reports.
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Passed => "静态检查通过",
            Self::Warning => "警告",
            Self::Failed => "失败",
            Self::Unknown => "未验证",
        }
    }
}

/// Stable kind of a static MCP check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpCheckKind {
    JsonSyntax,
    RootStructure,
    ServerCollection,
    ServerStructure,
    CommandField,
    CommandResolution,
    WorkingDirectory,
    EnvironmentReferences,
    /// Minimal read-only TOML parsing for Codex `config.toml`.
    TomlSyntax,
    /// Format adapter support, shape validation, or unsupported format.
    FormatSupport,
    /// Remote MCP transport outside local command diagnostics.
    RemoteTransport,
}

impl McpCheckKind {
    /// Stable machine-readable suffix used in diagnostic issue codes.
    pub const fn code(self) -> &'static str {
        match self {
            Self::JsonSyntax => "json_syntax",
            Self::RootStructure => "root_structure",
            Self::ServerCollection => "server_collection",
            Self::ServerStructure => "server_structure",
            Self::CommandField => "command_field",
            Self::CommandResolution => "command_resolution",
            Self::WorkingDirectory => "working_directory",
            Self::EnvironmentReferences => "environment_references",
            Self::TomlSyntax => "toml_syntax",
            Self::FormatSupport => "format_support",
            Self::RemoteTransport => "remote_transport",
        }
    }
}

/// One explainable static check with an optional recommendation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct McpCheck {
    pub kind: McpCheckKind,
    pub title: String,
    pub outcome: McpCheckOutcome,
    pub explanation: String,
    pub recommendation: Option<String>,
}

impl McpCheck {
    /// Creates a check result without a recommendation.
    pub fn new(
        kind: McpCheckKind,
        title: impl Into<String>,
        outcome: McpCheckOutcome,
        explanation: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            title: title.into(),
            outcome,
            explanation: explanation.into(),
            recommendation: None,
        }
    }

    /// Adds an actionable recommendation to this check.
    pub fn with_recommendation(mut self, recommendation: impl Into<String>) -> Self {
        self.recommendation = Some(recommendation.into());
        self
    }
}

/// A variable reference observed in memory. The value is never retained.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct McpEnvReference {
    pub name: String,
    pub defined: bool,
}

/// Privacy-safe static report for one configured MCP server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct McpServerReport {
    pub name: String,
    /// Configured command text when the field is a non-empty string.
    pub command: Option<String>,
    /// Number of entries in the `args` array; raw argument values are never stored.
    pub argument_count: usize,
    /// Keys of the `env` object only; values are never stored.
    pub environment_variable_names: Vec<String>,
    /// `${VAR}` / `%VAR%` references found in memory, with existence only.
    pub environment_references: Vec<McpEnvReference>,
    /// Existing file returned by the injected read-only resolver, if any.
    pub resolved_command_path: Option<String>,
    /// Configured `cwd` text for display; `None` when absent, null, or invalid type.
    pub working_directory: Option<String>,
    pub status: McpCheckOutcome,
    pub summary: String,
    pub checks: Vec<McpCheck>,
}

/// Complete privacy-safe report for one analyzed MCP JSON file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct McpDiagnosticReport {
    pub config_path: String,
    /// RFC 3339 UTC timestamp assigned when analysis finished.
    pub analyzed_at: String,
    pub status: McpCheckOutcome,
    pub summary: String,
    pub explanation: String,
    pub file_checks: Vec<McpCheck>,
    pub servers: Vec<McpServerReport>,
    pub static_notice: String,
    pub faq: Vec<FaqEntry>,
}

/// Official static-only FAQ shared by reports and aggregate diagnostic results.
pub fn mcp_static_faq() -> Vec<FaqEntry> {
    vec![
        FaqEntry {
            question: "为什么“静态检查通过”不等于已建立 MCP 协议会话？".to_owned(),
            answer: "VibeCheck 1.0 只读取并验证配置文件、命令可解析性、工作目录和环境变量引用。它不会执行配置中的 command 或 args，不会启动 MCP 进程，也不会发送 initialize 请求或完成 MCP 协议握手；静态通过只表示未发现特定的静态配置问题。".to_owned(),
        },
        FaqEntry {
            question: "VibeCheck 会显示或保存 env 的值吗？".to_owned(),
            answer: "不会。报告、快照、错误和界面模型只保留 env 的变量名；分析时仅在内存中扫描 ${VAR} 与 %VAR% 引用名并检查变量是否存在，不读取、保存或导出变量值。参数也只统计数量，不保存原文。".to_owned(),
        },
        FaqEntry {
            question: "找到启动命令就表示服务器能够运行吗？".to_owned(),
            answer: "不代表。命令解析只确认文件系统上存在可解析的文件，不启动进程，也不验证权限、依赖、版本、参数含义、工作目录语义、网络或协议兼容性。实际能否运行及完成 MCP 握手需要在后续受控能力中另行验证。".to_owned(),
        },
    ]
}

impl Default for McpDiagnosticReport {
    fn default() -> Self {
        Self {
            config_path: String::new(),
            analyzed_at: String::new(),
            status: McpCheckOutcome::Unknown,
            summary: MCP_STATIC_BOUNDARY_ZH.to_owned(),
            explanation: MCP_STATIC_BOUNDARY_ZH.to_owned(),
            file_checks: Vec::new(),
            servers: Vec::new(),
            static_notice: MCP_STATIC_BOUNDARY_ZH.to_owned(),
            faq: mcp_static_faq(),
        }
    }
}
