//! GPU-independent state and background worker controller for the Coding
//! Tools page.
//!
//! Built-in results are read from the shared diagnostic snapshot produced by
//! [`DiagnosticController`](super::DiagnosticController); this module never
//! runs a built-in checker itself. Custom tool definitions are persisted
//! through the Task-07 store, and a custom probe only starts after the user
//! confirms one specific definition. Opening, cancelling or dismissing the
//! confirmation layer never reaches the process runner.

use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use async_channel::{Receiver, Sender};
use chrono::{DateTime, Local};
use vibecheck_core::{
    CancellationToken, ConfirmedCustomToolProbe, CustomToolDefinition, CustomToolField,
    CustomToolProbePlan, CustomToolValidationError, DiagnosticCategory, DiagnosticIssue,
    DiagnosticResult, DiagnosticSnapshot, DiagnosticStatus, IssueSeverity,
};
use vibecheck_diagnostics::{
    CodingCliTool, CodingGuiTool, CustomToolProbeService, ExtendedCodingAgent,
    tokenize_version_arguments,
};
use vibecheck_infrastructure::{CustomToolStoreError, JsonCustomToolStore};

/// Presentation kind of one coding tool. CLI and GUI results are never mixed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    Cli,
    Gui,
}

impl ToolKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Cli => "CLI",
            Self::Gui => "GUI",
        }
    }
}

/// Semantic tone consumed by the GPUI badge components. Kept UI-framework
/// independent so the mapping can be unit tested without a GPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusTone {
    Neutral,
    Accent,
    Warning,
    Danger,
    Info,
}

/// User-visible state of one tool card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolStatus {
    Waiting,
    Discovered,
    NeedsAttention,
    Unverifiable,
    GuiUnconfirmed,
    NotFound,
    OptionalMissing,
    CheckFailed,
    Skipped,
    PendingConfirmation,
    Checking,
    Cancelled,
}

impl ToolStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "等待检查",
            Self::Discovered => "已发现",
            Self::NeedsAttention => "已发现（需注意）",
            Self::Unverifiable => "已安装但无法验证",
            Self::GuiUnconfirmed => "无法确认",
            Self::NotFound => "未发现",
            Self::OptionalMissing => "未发现（可选）",
            Self::CheckFailed => "检查失败",
            Self::Skipped => "已跳过",
            Self::PendingConfirmation => "待确认",
            Self::Checking => "检查中",
            Self::Cancelled => "已取消",
        }
    }

    pub fn tone(self) -> StatusTone {
        match self {
            Self::Waiting
            | Self::NotFound
            | Self::OptionalMissing
            | Self::Skipped
            | Self::PendingConfirmation => StatusTone::Neutral,
            Self::Discovered => StatusTone::Accent,
            Self::NeedsAttention | Self::Cancelled => StatusTone::Warning,
            Self::Unverifiable | Self::GuiUnconfirmed | Self::Checking => StatusTone::Info,
            Self::CheckFailed => StatusTone::Danger,
        }
    }
}

/// Static facts about one built-in checker, sourced from the Task-06 catalog.
#[derive(Clone, Debug, PartialEq)]
pub struct BuiltinToolSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: ToolKind,
    pub required: bool,
    pub weight: f64,
    pub command: Option<&'static str>,
}

/// Built-in tools in stable display order: four required CLIs, then two
/// optional GUIs. Names, identifiers, commands and weights come from the
/// Task-06 catalog rather than being duplicated here.
pub fn builtin_tool_specs() -> Vec<BuiltinToolSpec> {
    let mut specs = Vec::with_capacity(6);
    for tool in CodingCliTool::ALL {
        specs.push(BuiltinToolSpec {
            id: tool.id(),
            name: tool.name(),
            kind: ToolKind::Cli,
            required: true,
            weight: tool.weight(),
            command: Some(tool.command()),
        });
    }
    for tool in CodingGuiTool::ALL {
        specs.push(BuiltinToolSpec {
            id: tool.id(),
            name: tool.name(),
            kind: ToolKind::Gui,
            required: false,
            weight: 0.0,
            command: None,
        });
    }
    specs
}

pub fn builtin_waiting_summary(spec: &BuiltinToolSpec) -> String {
    match spec.kind {
        ToolKind::Cli => format!(
            "尚未检查：将解析 `{}` 命令并执行固定只读参数 `--version`；当前没有版本或路径结论。",
            spec.command.unwrap_or("")
        ),
        ToolKind::Gui => format!(
            "尚未检查：只读查找 {} 的有限安装位置；不启动程序，也不证明任何 CLI 可用。",
            spec.name
        ),
    }
}

pub fn builtin_definition(spec: &BuiltinToolSpec) -> String {
    match spec.kind {
        ToolKind::Cli => format!(
            "命令 `{}`，固定只读参数 `--version`（经 PATH 解析后独立传递，不进入交互模式）。",
            spec.command.unwrap_or("")
        ),
        ToolKind::Gui => format!(
            "{} 桌面程序：只读检查有限的常见安装目录与 App Paths 登记；不启动 GUI，不检查任何 CLI。",
            spec.name
        ),
    }
}

pub fn builtin_static_check_method(spec: &BuiltinToolSpec) -> &'static str {
    match spec.kind {
        ToolKind::Cli => {
            "静态解析 PATH 中的命令入口后，通过安全进程运行器执行唯一固定参数 `--version`；超时 8 秒，只识别并保存版本号，不保存原始输出。"
        }
        ToolKind::Gui => {
            "仅对有限候选路径查询文件元数据，并只读查询指定的 App Paths 注册表项；不启动程序、不查询版本、不递归扫描目录。"
        }
    }
}

pub fn builtin_static_explanation(spec: &BuiltinToolSpec) -> &'static str {
    match spec.kind {
        ToolKind::Cli => {
            "这是必需的命令行工具检查。找到入口但版本命令超时、非零退出或无法识别时，只会报告“已安装但无法验证”，不会误报为未发现；不会验证账号、模型配置或网络。"
        }
        ToolKind::Gui => {
            "这是可选 GUI 检查，不计入核心评分。它只确认某个桌面程序文件是否存在；发现桌面应用不代表对应命令行工具已安装或可用。"
        }
    }
}

/// Maps a Task-06 built-in result to the card's visible state. GUI Unknown
/// means the installation could not be confirmed, not that an installed CLI
/// failed version verification.
pub fn builtin_status(kind: ToolKind, status: DiagnosticStatus) -> ToolStatus {
    match status {
        DiagnosticStatus::Passed => ToolStatus::Discovered,
        DiagnosticStatus::Warning => ToolStatus::NeedsAttention,
        DiagnosticStatus::Unknown => match kind {
            ToolKind::Cli => ToolStatus::Unverifiable,
            ToolKind::Gui => ToolStatus::GuiUnconfirmed,
        },
        DiagnosticStatus::NotFound => ToolStatus::NotFound,
        DiagnosticStatus::Failed => ToolStatus::CheckFailed,
        DiagnosticStatus::Skipped => match kind {
            ToolKind::Gui => ToolStatus::NotFound,
            ToolKind::Cli => ToolStatus::Skipped,
        },
    }
}

/// Maps a confirmed custom probe result to a visible state. A cancelled
/// probe arrives as `Skipped` with cancellation metadata and is shown as
/// cancelled instead of "not checked".
pub fn custom_result_status(result: &DiagnosticResult) -> ToolStatus {
    let cancelled = result
        .metadata
        .get("cancelled")
        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
        || result
            .metadata
            .get("failure_kind")
            .is_some_and(|value| value == "cancelled");
    if cancelled || result.status == DiagnosticStatus::Skipped {
        return if cancelled {
            ToolStatus::Cancelled
        } else {
            ToolStatus::Skipped
        };
    }
    builtin_status(ToolKind::Cli, result.status)
}

fn is_custom_result(result: &DiagnosticResult) -> bool {
    result
        .metadata
        .get("custom")
        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
}

/// View model of one built-in tool card, derived only from the static catalog
/// and the current shared snapshot. Waiting cards carry no fake version, path
/// or check timestamp.
#[derive(Clone, Debug, PartialEq)]
pub struct BuiltinToolView {
    pub id: String,
    pub name: String,
    pub kind: ToolKind,
    pub required: bool,
    pub weight: f64,
    pub command: Option<String>,
    pub status: ToolStatus,
    pub summary: String,
    pub version: Option<String>,
    pub path: Option<String>,
    pub checked_at: Option<String>,
    pub definition: String,
    pub check_method: String,
    pub explanation: String,
    pub details: Option<String>,
    pub issues: Vec<DiagnosticIssue>,
    pub result: Option<DiagnosticResult>,
}

/// Builds exactly one view per built-in tool, in catalog order. Results with
/// another category, custom results, unknown identifiers and legacy
/// duplicates never produce extra or replacement cards.
pub fn builtin_tool_views(snapshot: Option<&DiagnosticSnapshot>) -> Vec<BuiltinToolView> {
    let results = snapshot
        .map(|snapshot| snapshot.results.as_slice())
        .unwrap_or(&[]);
    builtin_tool_specs()
        .into_iter()
        .map(|spec| {
            // Prefer the last matching result, mirroring "latest wins" for a
            // legacy duplicate snapshot, while never showing two cards.
            let result = results
                .iter()
                .rev()
                .find(|result| {
                    result.id == spec.id
                        && result.category == DiagnosticCategory::CodingTools
                        && !is_custom_result(result)
                })
                .cloned();
            let mut view = BuiltinToolView {
                id: spec.id.to_owned(),
                name: spec.name.to_owned(),
                kind: spec.kind,
                required: spec.required,
                weight: spec.weight,
                command: spec.command.map(str::to_owned),
                status: ToolStatus::Waiting,
                summary: builtin_waiting_summary(&spec),
                version: None,
                path: None,
                checked_at: None,
                definition: builtin_definition(&spec),
                check_method: builtin_static_check_method(&spec).to_owned(),
                explanation: builtin_static_explanation(&spec).to_owned(),
                details: None,
                issues: Vec::new(),
                result: None,
            };
            if let Some(result) = result {
                view.status = builtin_status(spec.kind, result.status);
                view.summary = result.summary.clone();
                view.version = match result.status {
                    DiagnosticStatus::Passed | DiagnosticStatus::Warning => result
                        .detected_version
                        .clone()
                        .filter(|value| !value.trim().is_empty()),
                    _ => None,
                };
                view.path = result
                    .executable_path
                    .clone()
                    .filter(|value| !value.trim().is_empty());
                view.checked_at = Some(result.checked_at.clone());
                if !result.check_method.trim().is_empty() {
                    view.check_method = result.check_method.clone();
                }
                if !result.explanation.trim().is_empty() {
                    view.explanation = result.explanation.clone();
                }
                view.details = result
                    .details
                    .clone()
                    .filter(|value| !value.trim().is_empty());
                view.issues = result.issues.clone();
                view.result = Some(result);
            }
            view
        })
        .collect()
}

/// Extended optional Agent CLI specs in stable registration order:
/// Cursor, GitHub Copilot CLI, Qwen Code, Kimi Code, Factory Droid.
/// They are never mixed into the six core `builtin_tool_specs`.
pub fn extended_agent_tool_specs() -> Vec<BuiltinToolSpec> {
    ExtendedCodingAgent::ALL
        .iter()
        .map(|&agent| BuiltinToolSpec {
            id: agent.id(),
            name: agent.name(),
            kind: ToolKind::Cli,
            required: false,
            weight: agent.weight(),
            command: Some(agent.command()),
        })
        .collect()
}

fn is_cancelled_optional_result(result: &DiagnosticResult) -> bool {
    result
        .metadata
        .get("cancelled")
        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
        || result
            .metadata
            .get("failure_kind")
            .is_some_and(|value| value == "cancelled")
}

/// Maps an optional extended Agent CLI result. `Skipped` caused by the
/// optional-not-found path is shown as "未发现（可选）", never as a required
/// failure; a cancelled check stays distinct from a missing CLI.
pub fn extended_agent_status(result: &DiagnosticResult) -> ToolStatus {
    if is_cancelled_optional_result(result) {
        return ToolStatus::Cancelled;
    }
    match result.status {
        DiagnosticStatus::Passed => ToolStatus::Discovered,
        DiagnosticStatus::Warning => ToolStatus::NeedsAttention,
        DiagnosticStatus::Unknown => ToolStatus::Unverifiable,
        DiagnosticStatus::NotFound => ToolStatus::OptionalMissing,
        DiagnosticStatus::Failed => ToolStatus::CheckFailed,
        DiagnosticStatus::Skipped => {
            if result
                .metadata
                .get("failure_kind")
                .is_some_and(|value| value == "optional_not_found")
            {
                ToolStatus::OptionalMissing
            } else {
                ToolStatus::Skipped
            }
        }
    }
}

fn extended_waiting_summary(spec: &BuiltinToolSpec) -> String {
    format!(
        "尚未检查：将解析可选命令 `{}` 并执行固定只读参数 `--version`；权重为 0，不计入核心评分。当前没有版本或路径结论。",
        spec.command.unwrap_or("")
    )
}

fn extended_agent_static_explanation() -> &'static str {
    "这是扩展可选 Agent CLI 检查，权重为 0，不计入核心评分或覆盖率。只检查 CLI 入口与版本，不验证编辑器/GUI、账号、模型配置或网络；缺失、失败或无法验证都不影响健康度。"
}

/// Builds exactly one view per extended optional Agent CLI in stable order
/// from the shared diagnostic snapshot. Waiting/missing cards never invent a
/// version, path or check timestamp.
pub fn extended_agent_tool_views(snapshot: Option<&DiagnosticSnapshot>) -> Vec<BuiltinToolView> {
    let results = snapshot
        .map(|snapshot| snapshot.results.as_slice())
        .unwrap_or(&[]);
    extended_agent_tool_specs()
        .into_iter()
        .map(|spec| {
            let result = results
                .iter()
                .rev()
                .find(|result| {
                    result.id == spec.id
                        && result.category == DiagnosticCategory::CodingTools
                        && !is_custom_result(result)
                })
                .cloned();
            let command = spec.command.map(str::to_owned);
            let mut view = BuiltinToolView {
                id: spec.id.to_owned(),
                name: spec.name.to_owned(),
                kind: spec.kind,
                required: false,
                weight: 0.0,
                command: command.clone(),
                status: ToolStatus::Waiting,
                summary: extended_waiting_summary(&spec),
                version: None,
                path: None,
                checked_at: None,
                definition: format!(
                    "命令 `{}`，可选扩展 Agent CLI，固定只读参数 `--version`（经 PATH 解析后独立传递；权重 0，不计入核心评分）。",
                    command.as_deref().unwrap_or("")
                ),
                check_method: builtin_static_check_method(&spec).to_owned(),
                explanation: extended_agent_static_explanation().to_owned(),
                details: None,
                issues: Vec::new(),
                result: None,
            };
            if let Some(result) = result {
                view.status = extended_agent_status(&result);
                view.summary = result.summary.clone();
                view.version = match result.status {
                    DiagnosticStatus::Passed | DiagnosticStatus::Warning => result
                        .detected_version
                        .clone()
                        .filter(|value| !value.trim().is_empty()),
                    _ => None,
                };
                view.path = result
                    .executable_path
                    .clone()
                    .filter(|value| !value.trim().is_empty());
                view.checked_at = Some(result.checked_at.clone());
                if !result.check_method.trim().is_empty() {
                    view.check_method = result.check_method.clone();
                }
                if !result.explanation.trim().is_empty() {
                    view.explanation = result.explanation.clone();
                }
                view.details = result
                    .details
                    .clone()
                    .filter(|value| !value.trim().is_empty());
                view.issues = result.issues.clone();
                view.result = Some(result);
            }
            view
        })
        .collect()
}

/// Human-readable local timestamp for an RFC 3339 value. Falls back to the
/// original text instead of hiding an unparsable value.
pub fn display_checked_at(raw: &str) -> String {
    DateTime::parse_from_rfc3339(raw)
        .map(|parsed| {
            parsed
                .with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|_| raw.to_owned())
}

/// Character-safe truncation for summary rows. Never splits a UTF-8 scalar.
pub fn safe_truncate(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    let visible = max_chars.saturating_sub(1).max(1);
    let mut shortened: String = text.chars().take(visible).collect();
    shortened.push('…');
    shortened
}

/// Inserts zero-width break opportunities into long technical strings (paths,
/// command lines) for display only. Removing U+200B yields the original text.
pub fn breakable_display(text: &str) -> String {
    let mut output = String::with_capacity(text.len() + text.len() / 8);
    let mut since_break = 0usize;
    for character in text.chars() {
        output.push(character);
        since_break += 1;
        if matches!(
            character,
            '\\' | '/' | '_' | '-' | '.' | ':' | '=' | ',' | ';' | '&' | '|'
        ) || since_break >= 24
        {
            output.push('\u{200b}');
            since_break = 0;
        }
    }
    output
}

/// Pure editing state for the "add custom tool" form.
#[derive(Clone, Debug, Default)]
pub struct AddToolFormState {
    pub open: bool,
    pub name: String,
    pub command: String,
    pub version_arguments: String,
    pub name_error: Option<String>,
    pub command_error: Option<String>,
    pub arguments_error: Option<String>,
    pub form_error: Option<String>,
}

impl AddToolFormState {
    fn clear_errors(&mut self) {
        self.name_error = None;
        self.command_error = None;
        self.arguments_error = None;
        self.form_error = None;
    }

    fn reset(&mut self) {
        self.name.clear();
        self.command.clear();
        self.version_arguments.clear();
        self.clear_errors();
    }

    fn close(&mut self) {
        self.open = false;
        self.reset();
    }

    fn set_name(&mut self, value: String) {
        self.name = value;
        self.name_error = None;
        self.form_error = None;
    }

    fn set_command(&mut self, value: String) {
        self.command = value;
        self.command_error = None;
        self.form_error = None;
    }

    fn set_arguments(&mut self, value: String) {
        self.version_arguments = value;
        self.arguments_error = None;
        self.form_error = None;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddToolField {
    Name,
    Command,
    VersionArguments,
}

impl AddToolField {
    fn order(self) -> u8 {
        match self {
            Self::Name => 0,
            Self::Command => 1,
            Self::VersionArguments => 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddToolOutcome {
    Saved {
        definition_id: String,
        name: String,
    },
    Invalid {
        first_invalid: AddToolField,
    },
    StoreError {
        first_invalid: Option<AddToolField>,
        message: String,
    },
}

fn apply_validation_error(
    form: &mut AddToolFormState,
    error: CustomToolValidationError,
) -> AddToolField {
    let field = match &error {
        CustomToolValidationError::EmptyField { field }
        | CustomToolValidationError::TooLong { field, .. }
        | CustomToolValidationError::ForbiddenCharacter { field, .. } => Some(*field),
        CustomToolValidationError::InvalidId | CustomToolValidationError::InvalidCreatedAt => None,
    };
    let message = error.to_string();
    match field {
        Some(CustomToolField::Name) => {
            form.name_error = Some(message);
            AddToolField::Name
        }
        Some(CustomToolField::Command) => {
            form.command_error = Some(message);
            AddToolField::Command
        }
        Some(CustomToolField::VersionArguments) => {
            form.arguments_error = Some(message);
            AddToolField::VersionArguments
        }
        None => {
            form.form_error = Some(message);
            AddToolField::Name
        }
    }
}

fn earlier_field(current: Option<AddToolField>, candidate: AddToolField) -> AddToolField {
    match current {
        Some(existing) if existing.order() <= candidate.order() => existing,
        _ => candidate,
    }
}

/// Session state of one persisted custom tool. Definitions are persisted;
/// probe results live only in this session and start as `Pending`.
#[derive(Clone, Debug, PartialEq)]
pub enum CustomToolRunState {
    Pending,
    Checking,
    Completed(DiagnosticResult),
    Error { message: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct CustomToolEntry {
    pub definition: CustomToolDefinition,
    pub state: CustomToolRunState,
}

impl CustomToolEntry {
    pub fn pending(definition: CustomToolDefinition) -> Self {
        Self {
            definition,
            state: CustomToolRunState::Pending,
        }
    }

    pub fn status(&self) -> ToolStatus {
        match &self.state {
            CustomToolRunState::Pending => ToolStatus::PendingConfirmation,
            CustomToolRunState::Checking => ToolStatus::Checking,
            CustomToolRunState::Completed(result) => custom_result_status(result),
            CustomToolRunState::Error { .. } => ToolStatus::CheckFailed,
        }
    }

    pub fn status_label(&self) -> &'static str {
        self.status().label()
    }

    pub fn summary(&self) -> String {
        match &self.state {
            CustomToolRunState::Pending => {
                "尚未检查。添加或重启只读取本机定义，不会执行；点击“检查”后先显示确认层，只有明确确认才会在本机启动版本检查。"
                    .to_owned()
            }
            CustomToolRunState::Checking => {
                "正在后台执行已确认的版本检查；可在页面上方取消本次检查。".to_owned()
            }
            CustomToolRunState::Completed(result) => {
                if result.summary.trim().is_empty() {
                    format!("检查完成：{}", self.status_label())
                } else {
                    result.summary.clone()
                }
            }
            CustomToolRunState::Error { message } => message.clone(),
        }
    }

    pub fn version(&self) -> Option<String> {
        match &self.state {
            CustomToolRunState::Completed(result)
                if matches!(
                    result.status,
                    DiagnosticStatus::Passed | DiagnosticStatus::Warning
                ) =>
            {
                result
                    .detected_version
                    .clone()
                    .filter(|value| !value.trim().is_empty())
            }
            _ => None,
        }
    }

    pub fn path(&self) -> Option<String> {
        match &self.state {
            CustomToolRunState::Completed(result) => result
                .executable_path
                .clone()
                .filter(|value| !value.trim().is_empty()),
            _ => None,
        }
    }

    pub fn result(&self) -> Option<&DiagnosticResult> {
        match &self.state {
            CustomToolRunState::Completed(result) => Some(result),
            _ => None,
        }
    }

    pub fn issues(&self) -> &[DiagnosticIssue] {
        self.result()
            .map(|result| result.issues.as_slice())
            .unwrap_or(&[])
    }

    pub fn details(&self) -> Option<&str> {
        self.result()
            .and_then(|result| result.details.as_deref())
            .filter(|value| !value.trim().is_empty())
    }

    pub fn error_message(&self) -> Option<&str> {
        match &self.state {
            CustomToolRunState::Error { message } => Some(message),
            _ => None,
        }
    }

    pub fn checked_at(&self) -> Option<&str> {
        self.result().map(|result| result.checked_at.as_str())
    }
}

/// Everything the confirmation layer displays. Built from a fresh static plan
/// when the user clicks "检查"; holding this value never grants permission to
/// launch a process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomToolConfirmation {
    pub definition: CustomToolDefinition,
    pub plan: CustomToolProbePlan,
    pub timeout_ms: u64,
}

/// Pure UI-facing state of the Coding Tools page. Only the UI thread mutates
/// this value.
#[derive(Clone, Debug, Default)]
pub struct ToolsState {
    expanded: BTreeSet<String>,
    form: AddToolFormState,
    custom: Vec<CustomToolEntry>,
    confirmation: Option<CustomToolConfirmation>,
    load_error: Option<String>,
    saved_notice: Option<String>,
    custom_cancel_requested: bool,
}

impl ToolsState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads persisted definitions from disk without resolving or executing
    /// any command. Missing files are an empty first run; corrupt or
    /// unreadable files are reported and never rewritten here.
    pub fn load_custom_tools(&mut self, store: &JsonCustomToolStore) -> bool {
        match store.load() {
            Ok(definitions) => {
                self.custom = definitions
                    .into_iter()
                    .map(CustomToolEntry::pending)
                    .collect();
                self.load_error = None;
                self.custom_cancel_requested = false;
                true
            }
            Err(error) => {
                self.load_error = Some(format!(
                    "无法读取已保存的自定义工具：{error} 原文件保持不变；可检查权限或修复文件后重试加载。"
                ));
                true
            }
        }
    }

    pub fn custom_entries(&self) -> &[CustomToolEntry] {
        &self.custom
    }

    pub fn custom_entry(&self, definition_id: &str) -> Option<&CustomToolEntry> {
        self.custom
            .iter()
            .find(|entry| entry.definition.id == definition_id)
    }

    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    pub fn saved_notice(&self) -> Option<&str> {
        self.saved_notice.as_deref()
    }

    pub fn form(&self) -> &AddToolFormState {
        &self.form
    }

    pub fn form_open(&mut self) {
        self.form.open = true;
        self.form.form_error = None;
        self.saved_notice = None;
    }

    pub fn form_close(&mut self) {
        self.form.close();
        self.saved_notice = None;
    }

    pub fn form_name_changed(&mut self, value: String) {
        self.form.set_name(value);
    }

    pub fn form_command_changed(&mut self, value: String) {
        self.form.set_command(value);
    }

    pub fn form_arguments_changed(&mut self, value: String) {
        self.form.set_arguments(value);
    }

    /// Validates the form, persists the definition through the Task-07 store
    /// and appends it to the list as "待确认". This method never resolves or
    /// executes the command. On failure the form keeps the user's input.
    pub fn submit_add_form(&mut self, store: &JsonCustomToolStore) -> AddToolOutcome {
        self.saved_notice = None;
        self.form.clear_errors();
        let mut first_invalid: Option<AddToolField> = None;

        // Validate each field independently so one submit can show every
        // problem at once instead of stopping at the first invalid field.
        // These placeholder checks are pure and never touch the store.
        const PLACEHOLDER_NAME: &str = "vibecheck-validation-placeholder";
        const PLACEHOLDER_COMMAND: &str = "vibecheck-validation-placeholder.exe";
        if let Err(error) =
            CustomToolDefinition::new(self.form.name.clone(), PLACEHOLDER_COMMAND, "--version")
        {
            let field = apply_validation_error(&mut self.form, error);
            first_invalid = Some(earlier_field(first_invalid, field));
        }
        if let Err(error) =
            CustomToolDefinition::new(PLACEHOLDER_NAME, self.form.command.clone(), "--version")
        {
            let field = apply_validation_error(&mut self.form, error);
            first_invalid = Some(earlier_field(first_invalid, field));
        }
        if let Err(error) = CustomToolDefinition::new(
            PLACEHOLDER_NAME,
            PLACEHOLDER_COMMAND,
            self.form.version_arguments.clone(),
        ) {
            let field = apply_validation_error(&mut self.form, error);
            first_invalid = Some(earlier_field(first_invalid, field));
        }
        if let Err(error) = tokenize_version_arguments(&self.form.version_arguments) {
            self.form.arguments_error = Some(format!(
                "版本参数无法解析：{error} 多个参数用空格分隔；含空格的参数请使用成对的双引号。"
            ));
            first_invalid = Some(earlier_field(first_invalid, AddToolField::VersionArguments));
        }
        if let Some(first_invalid) = first_invalid {
            return AddToolOutcome::Invalid { first_invalid };
        }

        match store.add(
            self.form.name.clone(),
            self.form.command.clone(),
            self.form.version_arguments.clone(),
        ) {
            Ok(definition) => {
                let definition_id = definition.id.clone();
                let name = definition.name.clone();
                self.custom.push(CustomToolEntry::pending(definition));
                self.form.open = false;
                self.form.reset();
                self.saved_notice = Some(format!(
                    "已保存「{name}」到本机配置文件。尚未检查；点击“检查”并明确确认后才会运行。"
                ));
                AddToolOutcome::Saved {
                    definition_id,
                    name,
                }
            }
            Err(CustomToolStoreError::InvalidDefinition { error, .. }) => {
                let field = apply_validation_error(&mut self.form, error);
                AddToolOutcome::Invalid {
                    first_invalid: field,
                }
            }
            Err(error) => {
                let message = format!(
                    "保存失败：{error} 请检查数据目录权限或磁盘空间后重试；本次未修改已保存的自定义工具列表。"
                );
                self.form.form_error = Some(message.clone());
                AddToolOutcome::StoreError {
                    first_invalid: None,
                    message,
                }
            }
        }
    }

    pub fn toggle_details(&mut self, key: &str) -> bool {
        if self.expanded.contains(key) {
            self.expanded.remove(key);
            false
        } else {
            self.expanded.insert(key.to_owned());
            true
        }
    }

    pub fn is_details_open(&self, key: &str) -> bool {
        self.expanded.contains(key)
    }

    pub fn open_confirmation(&mut self, confirmation: CustomToolConfirmation) -> bool {
        if self.confirmation.is_some() {
            return false;
        }
        self.saved_notice = None;
        self.confirmation = Some(confirmation);
        true
    }

    pub fn confirmation(&self) -> Option<&CustomToolConfirmation> {
        self.confirmation.as_ref()
    }

    /// Dismissing the layer always discards it; no capability is cached.
    pub fn cancel_confirmation(&mut self) -> Option<CustomToolConfirmation> {
        self.confirmation.take()
    }

    /// Removes the layer when the user explicitly confirms it. The caller
    /// immediately creates a fresh one-shot capability for the worker.
    pub fn take_confirmation(&mut self) -> Option<CustomToolConfirmation> {
        self.confirmation.take()
    }

    pub fn begin_custom_check(&mut self, definition_id: &str) -> bool {
        let Some(entry) = self
            .custom
            .iter_mut()
            .find(|entry| entry.definition.id == definition_id)
        else {
            return false;
        };
        if matches!(entry.state, CustomToolRunState::Checking) {
            return false;
        }
        entry.state = CustomToolRunState::Checking;
        self.saved_notice = None;
        self.custom_cancel_requested = false;
        true
    }

    pub fn fail_custom_check(&mut self, definition_id: &str, message: String) -> bool {
        let Some(entry) = self
            .custom
            .iter_mut()
            .find(|entry| entry.definition.id == definition_id)
        else {
            return false;
        };
        entry.state = CustomToolRunState::Error { message };
        self.saved_notice = None;
        self.custom_cancel_requested = false;
        true
    }

    /// Applies one background probe event. Events for a removed or unknown
    /// definition are ignored. Returns whether anything changed.
    pub fn apply_custom_event(&mut self, event: &CustomProbeEvent) -> bool {
        match event {
            CustomProbeEvent::Completed {
                definition_id,
                result,
                ..
            } => {
                let Some(entry) = self
                    .custom
                    .iter_mut()
                    .find(|entry| entry.definition.id == *definition_id)
                else {
                    return false;
                };
                entry.state = CustomToolRunState::Completed(result.clone());
                self.custom_cancel_requested = false;
                true
            }
            CustomProbeEvent::Failed {
                definition_id,
                message,
                ..
            } => {
                let Some(entry) = self
                    .custom
                    .iter_mut()
                    .find(|entry| entry.definition.id == *definition_id)
                else {
                    return false;
                };
                entry.state = CustomToolRunState::Error {
                    message: message.clone(),
                };
                self.custom_cancel_requested = false;
                true
            }
        }
    }

    pub fn mark_custom_cancel_requested(&mut self) -> bool {
        if self.is_custom_busy() && !self.custom_cancel_requested {
            self.custom_cancel_requested = true;
            return true;
        }
        false
    }

    pub fn custom_cancel_requested(&self) -> bool {
        self.custom_cancel_requested
    }

    pub fn custom_checking_entry(&self) -> Option<&CustomToolEntry> {
        self.custom
            .iter()
            .find(|entry| matches!(entry.state, CustomToolRunState::Checking))
    }

    pub fn is_custom_busy(&self) -> bool {
        self.custom_checking_entry().is_some()
    }
}

/// Confirms a definition and builds the read-only static plan shown in the
/// confirmation layer. It performs no process execution.
pub fn build_confirmation(
    backend: &dyn CustomProbeBackend,
    definition: &CustomToolDefinition,
) -> Result<CustomToolConfirmation, CustomToolValidationError> {
    let confirmed = backend.confirm(definition)?;
    let plan = backend.plan(&confirmed);
    Ok(CustomToolConfirmation {
        definition: definition.clone(),
        plan,
        timeout_ms: backend.timeout_ms(),
    })
}

/// Injectable seam over the Task-07 confirmed probe service. Production uses
/// [`CustomToolProbeService`]; tests substitute counting fakes.
pub trait CustomProbeBackend: Send + Sync + 'static {
    fn confirm(
        &self,
        definition: &CustomToolDefinition,
    ) -> Result<ConfirmedCustomToolProbe, CustomToolValidationError>;
    fn plan(&self, confirmed: &ConfirmedCustomToolProbe) -> CustomToolProbePlan;
    fn probe_confirmed(
        &self,
        confirmed: &ConfirmedCustomToolProbe,
        cancel: &CancellationToken,
    ) -> DiagnosticResult;
    fn timeout_ms(&self) -> u64;
}

impl CustomProbeBackend for CustomToolProbeService {
    fn confirm(
        &self,
        definition: &CustomToolDefinition,
    ) -> Result<ConfirmedCustomToolProbe, CustomToolValidationError> {
        CustomToolProbeService::confirm(self, definition)
    }

    fn plan(&self, confirmed: &ConfirmedCustomToolProbe) -> CustomToolProbePlan {
        CustomToolProbeService::plan(self, confirmed)
    }

    fn probe_confirmed(
        &self,
        confirmed: &ConfirmedCustomToolProbe,
        cancel: &CancellationToken,
    ) -> DiagnosticResult {
        CustomToolProbeService::probe_confirmed(self, confirmed, cancel)
    }

    fn timeout_ms(&self) -> u64 {
        CustomToolProbeService::timeout_ms(self)
    }
}

/// Terminal events sent from the custom probe worker to the UI thread.
#[derive(Clone, Debug, PartialEq)]
pub enum CustomProbeEvent {
    Completed {
        run_id: u64,
        definition_id: String,
        result: DiagnosticResult,
    },
    Failed {
        run_id: u64,
        definition_id: String,
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomProbeStart {
    pub run_id: u64,
    pub definition_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CustomProbeStartError {
    AlreadyRunning,
    SpawnFailed(String),
}

impl std::fmt::Display for CustomProbeStartError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyRunning => {
                formatter.write_str("已有自定义工具检查正在进行，请等待完成或取消后再试。")
            }
            Self::SpawnFailed(error) => write!(
                formatter,
                "无法启动自定义工具后台检查：{error}。请稍后重新确认后再试。"
            ),
        }
    }
}

impl std::error::Error for CustomProbeStartError {}

struct ActiveCustomProbe {
    run_id: u64,
    definition_id: String,
    cancel: CancellationToken,
}

struct CustomProbeLifecycle {
    next_run_id: u64,
    active: Option<ActiveCustomProbe>,
}

struct CustomProbeShared {
    backend: Arc<dyn CustomProbeBackend>,
    sender: Sender<CustomProbeEvent>,
    lifecycle: Mutex<CustomProbeLifecycle>,
}

/// Cloneable worker controller for confirmed custom probes. It accepts an
/// opaque one-shot capability and moves it to a named background thread; the
/// UI thread never waits for the process. At most one custom probe runs at a
/// time, and every probe requires a freshly created capability.
#[derive(Clone)]
pub struct CustomProbeController {
    shared: Arc<CustomProbeShared>,
}

impl CustomProbeController {
    pub fn new(backend: Arc<dyn CustomProbeBackend>) -> (Self, Receiver<CustomProbeEvent>) {
        let (sender, receiver) = async_channel::unbounded();
        let controller = Self {
            shared: Arc::new(CustomProbeShared {
                backend,
                sender,
                lifecycle: Mutex::new(CustomProbeLifecycle {
                    next_run_id: 1,
                    active: None,
                }),
            }),
        };
        (controller, receiver)
    }

    pub fn is_busy(&self) -> bool {
        lock_unpoisoned(&self.shared.lifecycle).active.is_some()
    }

    pub fn active_definition_id(&self) -> Option<String> {
        lock_unpoisoned(&self.shared.lifecycle)
            .active
            .as_ref()
            .map(|active| active.definition_id.clone())
    }

    /// Starts one explicitly confirmed probe on a worker thread. The
    /// capability was created by the caller from the user's confirm click.
    pub fn start(
        &self,
        confirmation: ConfirmedCustomToolProbe,
    ) -> Result<CustomProbeStart, CustomProbeStartError> {
        let definition_id = confirmation.definition().id.clone();
        let (run_id, cancel) = {
            let mut lifecycle = lock_unpoisoned(&self.shared.lifecycle);
            if lifecycle.active.is_some() {
                return Err(CustomProbeStartError::AlreadyRunning);
            }
            let run_id = lifecycle.next_run_id;
            lifecycle.next_run_id = lifecycle.next_run_id.wrapping_add(1).max(1);
            let cancel = CancellationToken::new();
            lifecycle.active = Some(ActiveCustomProbe {
                run_id,
                definition_id: definition_id.clone(),
                cancel: cancel.clone(),
            });
            (run_id, cancel)
        };
        let shared = Arc::clone(&self.shared);
        let worker_definition_id = definition_id.clone();
        let spawn_result = thread::Builder::new()
            .name(format!("vibecheck-custom-probe-{run_id}"))
            .spawn(move || {
                run_custom_probe_worker(shared, run_id, worker_definition_id, confirmation, cancel)
            });
        match spawn_result {
            Ok(_handle) => Ok(CustomProbeStart {
                run_id,
                definition_id,
            }),
            Err(error) => {
                let mut lifecycle = lock_unpoisoned(&self.shared.lifecycle);
                if lifecycle
                    .active
                    .as_ref()
                    .is_some_and(|active| active.run_id == run_id)
                {
                    lifecycle.active = None;
                }
                Err(CustomProbeStartError::SpawnFailed(error.to_string()))
            }
        }
    }

    /// Requests cooperative cancellation of the active custom probe. Returns
    /// false when nothing is active.
    pub fn cancel_active(&self) -> bool {
        let lifecycle = lock_unpoisoned(&self.shared.lifecycle);
        if let Some(active) = &lifecycle.active {
            active.cancel.cancel();
            true
        } else {
            false
        }
    }
}

fn run_custom_probe_worker(
    shared: Arc<CustomProbeShared>,
    run_id: u64,
    definition_id: String,
    confirmation: ConfirmedCustomToolProbe,
    cancel: CancellationToken,
) {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        shared.backend.probe_confirmed(&confirmation, &cancel)
    }));
    {
        let mut lifecycle = lock_unpoisoned(&shared.lifecycle);
        if lifecycle
            .active
            .as_ref()
            .is_some_and(|active| active.run_id == run_id)
        {
            lifecycle.active = None;
        }
    }
    let event = match outcome {
        Ok(result) => CustomProbeEvent::Completed {
            run_id,
            definition_id,
            result,
        },
        Err(_) => CustomProbeEvent::Failed {
            run_id,
            definition_id,
            message:
                "自定义工具检查过程发生内部异常，本次已停止且未保存任何结论。请稍后重新确认后再试。"
                    .to_owned(),
        },
    };
    let _ = shared.sender.try_send(event);
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Severity label helper shared with the UI.
pub fn issue_severity_label(severity: IssueSeverity) -> &'static str {
    match severity {
        IssueSeverity::Info => "提示",
        IssueSeverity::Low => "低",
        IssueSeverity::Medium => "中",
        IssueSeverity::High => "高",
        IssueSeverity::Critical => "严重",
    }
}
