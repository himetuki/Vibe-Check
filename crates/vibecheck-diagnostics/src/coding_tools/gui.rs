//! Optional built-in AI coding GUI checkers and their read-only locator.
//!
//! GUI discovery is deliberately separated from CLI verification. It only
//! inspects a short, fixed list of user/machine install paths derived from
//! host environment variables and exact App Paths registry entries. No process
//! is started, no shortcut is launched or recursively searched, and no disk or
//! project directory is enumerated.

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use vibecheck_core::{
    CancellationToken, DiagnosticCategory, DiagnosticChecker, DiagnosticGroup, DiagnosticIssue,
    DiagnosticResult, DiagnosticStatus, FaqEntry, IssueSeverity,
};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_ROUTINE_FLAGS, RRF_RT_REG_EXPAND_SZ,
    RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
};

use super::catalog::{CodingGuiTool, GuiSpec};
use crate::environment::{HostEnvironment, SystemHostEnvironment};

const APP_PATHS_PREFIX: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths";
const MAX_APP_PATH_VALUE_BYTES: usize = 32 * 1024;
const STRING_FLAGS: REG_ROUTINE_FLAGS =
    RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_SUBKEY_WOW6464KEY;
const REGISTRY_SOURCE: &str = "registry_app_paths";
const FAILURE_ADVICE: &str = "请稍后重新检查；若问题持续，请关闭并重新打开 VibeCheck，并检查安全软件是否拦截了检查过程。这是检查工具自身的问题，不代表对应软件没有安装；VibeCheck 不会自动修复系统。";

/// Metadata-only result of inspecting one candidate GUI path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuiPathState {
    File,
    Directory,
    Other,
    Missing,
    Inaccessible,
}

/// Structured failure while reading a read-only GUI location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuiProbeError {
    /// `RegGetValueW` returned a Win32 error other than "value/key missing".
    Registry(u32),
    /// The registered value was empty, invalid UTF-16, or not a usable path.
    InvalidRegistryValue,
    /// The registered value exceeded the bounded safety limit.
    ValueTooLarge,
}

impl fmt::Display for GuiProbeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Registry(code) => {
                write!(formatter, "只读注册表查询失败（Windows 错误码 {code}）")
            }
            Self::InvalidRegistryValue => {
                formatter.write_str("注册表 App Paths 值为空、类型不符或不是有效的可执行路径")
            }
            Self::ValueTooLarge => formatter.write_str("注册表 App Paths 值超过安全大小上限"),
        }
    }
}

impl std::error::Error for GuiProbeError {}

/// Injectable read-only probe used by optional GUI checks.
///
/// Production code uses [`SystemGuiLocationProbe`]. Tests inject a map-backed
/// probe so registry errors, inaccessible files, and bounded candidate lists
/// can be exercised without touching the real registry or filesystem.
pub trait GuiLocationProbe: Send + Sync {
    /// Reads an exact `App Paths\<executable>` default value from the current
    /// user and machine registry views. A missing key or value is `Ok(None)`.
    fn app_path(&self, executable: &str) -> Result<Option<PathBuf>, GuiProbeError>;

    /// Reports metadata for one candidate path without opening or launching it.
    fn inspect_path(&self, path: &Path) -> GuiPathState;
}

/// Windows implementation of [`GuiLocationProbe`].
///
/// Registry access uses `RegGetValueW` with only string types and the 64-bit
/// view. It never writes, creates, or enumerates keys. File access only calls
/// `fs::metadata`, so no executable is started and no directory is traversed.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemGuiLocationProbe;

impl GuiLocationProbe for SystemGuiLocationProbe {
    fn app_path(&self, executable: &str) -> Result<Option<PathBuf>, GuiProbeError> {
        read_app_path(executable)
    }

    fn inspect_path(&self, path: &Path) -> GuiPathState {
        match fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => GuiPathState::File,
            Ok(metadata) if metadata.is_dir() => GuiPathState::Directory,
            Ok(_) => GuiPathState::Other,
            Err(error) if error.kind() == io::ErrorKind::NotFound => GuiPathState::Missing,
            Err(_) => GuiPathState::Inaccessible,
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn valid_executable_name(executable: &str) -> bool {
    !executable.is_empty()
        && executable.len() <= 128
        && !executable.contains(['\\', '/', '\0'])
        && !executable.chars().any(char::is_control)
}

/// Reads the default value of an App Paths key. The caller supplies a
/// null-terminated UTF-16 subkey.
fn read_default_string(root: HKEY, subkey: &[u16]) -> Result<Option<String>, GuiProbeError> {
    let mut value_type = 0u32;
    let mut byte_count = 0u32;
    // A null value-name pointer selects the key's unnamed default value.
    let status = unsafe {
        RegGetValueW(
            root,
            subkey.as_ptr(),
            std::ptr::null(),
            STRING_FLAGS,
            &mut value_type,
            std::ptr::null_mut(),
            &mut byte_count,
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS {
        return Err(GuiProbeError::Registry(status));
    }
    if byte_count as usize > MAX_APP_PATH_VALUE_BYTES {
        return Err(GuiProbeError::ValueTooLarge);
    }
    if byte_count == 0 {
        return Ok(Some(String::new()));
    }
    if byte_count % 2 != 0 {
        return Err(GuiProbeError::InvalidRegistryValue);
    }

    let capacity = (byte_count as usize).div_ceil(2).max(1) + 1;
    let mut buffer = vec![0u16; capacity];
    let mut written = (buffer.len() * std::mem::size_of::<u16>()) as u32;
    let mut actual_type = 0u32;
    let status = unsafe {
        RegGetValueW(
            root,
            subkey.as_ptr(),
            std::ptr::null(),
            STRING_FLAGS,
            &mut actual_type,
            buffer.as_mut_ptr().cast(),
            &mut written,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(GuiProbeError::Registry(status));
    }
    let bytes_written = written as usize;
    if bytes_written > buffer.len() * std::mem::size_of::<u16>()
        || bytes_written % 2 != 0
        || bytes_written > MAX_APP_PATH_VALUE_BYTES
    {
        return Err(GuiProbeError::InvalidRegistryValue);
    }
    let units = &buffer[..bytes_written / std::mem::size_of::<u16>()];
    let end = units
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(units.len());
    String::from_utf16(&units[..end])
        .map(Some)
        .map_err(|_| GuiProbeError::InvalidRegistryValue)
}

fn read_app_path(executable: &str) -> Result<Option<PathBuf>, GuiProbeError> {
    if !valid_executable_name(executable) {
        return Ok(None);
    }
    let subkey = wide(&format!("{APP_PATHS_PREFIX}\\{executable}"));
    let mut first_error: Option<GuiProbeError> = None;
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        match read_default_string(root, &subkey) {
            Ok(Some(text)) => {
                let trimmed = text.trim();
                let unquoted = trimmed
                    .strip_prefix('"')
                    .and_then(|rest| rest.strip_suffix('"'))
                    .unwrap_or(trimmed)
                    .trim();
                if unquoted.is_empty() || unquoted.contains('\0') {
                    if first_error.is_none() {
                        first_error = Some(GuiProbeError::InvalidRegistryValue);
                    }
                    continue;
                }
                return Ok(Some(PathBuf::from(unquoted)));
            }
            Ok(None) => {}
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(None),
    }
}

/// Injectable checker for one optional built-in AI coding GUI.
pub struct GuiToolChecker {
    tool: CodingGuiTool,
    host: Arc<dyn HostEnvironment>,
    probe: Arc<dyn GuiLocationProbe>,
}

impl GuiToolChecker {
    /// Creates a checker backed by the real host environment and read-only
    /// Windows probe. Construction itself does not touch the host.
    pub fn new(tool: CodingGuiTool) -> Self {
        Self::with_system_dependencies(tool)
    }

    /// Creates a checker backed by the real host dependencies.
    pub fn with_system_dependencies(tool: CodingGuiTool) -> Self {
        Self::with_dependencies(
            tool,
            Arc::new(SystemHostEnvironment),
            Arc::new(SystemGuiLocationProbe),
        )
    }

    /// Creates a checker with injected environment and location probe.
    pub fn with_dependencies(
        tool: CodingGuiTool,
        host: Arc<dyn HostEnvironment>,
        probe: Arc<dyn GuiLocationProbe>,
    ) -> Self {
        Self { tool, host, probe }
    }

    /// Convenience constructor for the Trae GUI checker.
    pub fn trae() -> Self {
        Self::new(CodingGuiTool::Trae)
    }

    /// Convenience constructor for the ZCode GUI checker.
    pub fn zcode() -> Self {
        Self::new(CodingGuiTool::ZCode)
    }

    /// Returns which optional GUI this checker inspects.
    pub fn tool(&self) -> CodingGuiTool {
        self.tool
    }

    fn check_inner(&self, cancel: &CancellationToken) -> DiagnosticResult {
        let spec = self.tool.spec();
        let result = base_result(self.tool);
        if cancel.is_cancelled() {
            return finish_cancelled(
                spec,
                result,
                None,
                "检查在开始前已取消，未读取任何 GUI 安装位置。",
            );
        }

        let outcome = catch_unwind(AssertUnwindSafe(|| {
            locate_gui(self.tool, self.host.as_ref(), self.probe.as_ref(), cancel)
        }));
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(_) => {
                if cancel.is_cancelled() {
                    return finish_cancelled(
                        spec,
                        result,
                        None,
                        "检查在读取 GUI 候选位置时被取消，探针异常结果已丢弃。",
                    );
                }
                return finish_failed(spec, result);
            }
        };

        match outcome {
            LocateOutcome::Cancelled => {
                finish_cancelled(spec, result, None, "检查在进行中被取消，没有形成有效结论。")
            }
            LocateOutcome::Found {
                path,
                source,
                stats,
            } => finish_found(spec, result, path, source, stats),
            LocateOutcome::NotFound { stats } => finish_skipped(spec, result, stats),
            LocateOutcome::Uncertain { uncertainty, stats } => {
                finish_unknown(spec, result, uncertainty, stats)
            }
        }
    }
}

impl DiagnosticChecker for GuiToolChecker {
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

fn base_result(tool: CodingGuiTool) -> DiagnosticResult {
    let spec = tool.spec();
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
    result.metadata.insert("kind".to_owned(), "gui".to_owned());
    result
        .metadata
        .insert("cli_verified".to_owned(), "false".to_owned());
    result
}

fn non_empty_variable(host: &dyn HostEnvironment, name: &str) -> Option<OsString> {
    host.variable(name)
        .filter(|value| !value.is_empty() && !value.to_string_lossy().trim().is_empty())
}

#[derive(Clone, Copy, Debug, Default)]
struct GuiStats {
    checked: usize,
    registry_lookups: usize,
}

enum UnknownCause {
    NotAFile,
    Inaccessible,
    StaleAppPath,
    RegistryError(GuiProbeError),
}

impl UnknownCause {
    fn as_str(&self) -> &'static str {
        match self {
            Self::NotAFile => "not_a_file",
            Self::Inaccessible => "inaccessible",
            Self::StaleAppPath => "stale_app_path",
            Self::RegistryError(_) => "registry_probe_error",
        }
    }

    fn reason(&self) -> String {
        match self {
            Self::NotAFile => "候选路径存在，但不是普通文件".to_owned(),
            Self::Inaccessible => "无法读取候选路径的文件信息（可能没有访问权限）".to_owned(),
            Self::StaleAppPath => {
                "注册表 App Paths 记录的路径当前不存在，无法确认是残留记录还是临时不可用".to_owned()
            }
            Self::RegistryError(error) => {
                format!("无法读取 App Paths 注册表位置：{error}")
            }
        }
    }
}

struct GuiUncertainty {
    path: Option<PathBuf>,
    source: &'static str,
    cause: UnknownCause,
}

enum LocateOutcome {
    Found {
        path: PathBuf,
        source: &'static str,
        stats: GuiStats,
    },
    NotFound {
        stats: GuiStats,
    },
    Uncertain {
        uncertainty: GuiUncertainty,
        stats: GuiStats,
    },
    Cancelled,
}

fn record_uncertainty(
    slot: &mut Option<GuiUncertainty>,
    path: Option<PathBuf>,
    source: &'static str,
    cause: UnknownCause,
) {
    if slot.is_none() {
        *slot = Some(GuiUncertainty {
            path,
            source,
            cause,
        });
    }
}

/// Searches only the bounded, ordered fixed locations and exact App Paths
/// names for one tool. A confirmed file wins over earlier uncertain candidates;
/// with no confirmed file, the first uncertainty is reported as `Unknown`.
fn locate_gui(
    tool: CodingGuiTool,
    host: &dyn HostEnvironment,
    probe: &dyn GuiLocationProbe,
    cancel: &CancellationToken,
) -> LocateOutcome {
    let spec = tool.spec();
    let mut stats = GuiStats::default();
    let mut uncertainty: Option<GuiUncertainty> = None;

    for location in spec.fixed_locations {
        if cancel.is_cancelled() {
            return LocateOutcome::Cancelled;
        }
        let Some(root) = non_empty_variable(host, location.variable) else {
            continue;
        };
        if cancel.is_cancelled() {
            return LocateOutcome::Cancelled;
        }
        let mut path = PathBuf::from(root);
        for segment in location.parts {
            path.push(segment);
        }
        stats.checked += 1;
        let state = probe.inspect_path(&path);
        if cancel.is_cancelled() {
            return LocateOutcome::Cancelled;
        }
        match state {
            GuiPathState::File => {
                return LocateOutcome::Found {
                    path,
                    source: location.source,
                    stats,
                };
            }
            GuiPathState::Missing => {}
            GuiPathState::Directory | GuiPathState::Other => record_uncertainty(
                &mut uncertainty,
                Some(path),
                location.source,
                UnknownCause::NotAFile,
            ),
            GuiPathState::Inaccessible => record_uncertainty(
                &mut uncertainty,
                Some(path),
                location.source,
                UnknownCause::Inaccessible,
            ),
        }
    }

    for &executable in spec.app_path_executables {
        if cancel.is_cancelled() {
            return LocateOutcome::Cancelled;
        }
        let registered = probe.app_path(executable);
        stats.registry_lookups += 1;
        if cancel.is_cancelled() {
            return LocateOutcome::Cancelled;
        }
        match registered {
            Ok(Some(path)) => {
                stats.checked += 1;
                let state = probe.inspect_path(&path);
                if cancel.is_cancelled() {
                    return LocateOutcome::Cancelled;
                }
                match state {
                    GuiPathState::File => {
                        return LocateOutcome::Found {
                            path,
                            source: REGISTRY_SOURCE,
                            stats,
                        };
                    }
                    GuiPathState::Missing => record_uncertainty(
                        &mut uncertainty,
                        Some(path),
                        REGISTRY_SOURCE,
                        UnknownCause::StaleAppPath,
                    ),
                    GuiPathState::Directory | GuiPathState::Other => record_uncertainty(
                        &mut uncertainty,
                        Some(path),
                        REGISTRY_SOURCE,
                        UnknownCause::NotAFile,
                    ),
                    GuiPathState::Inaccessible => record_uncertainty(
                        &mut uncertainty,
                        Some(path),
                        REGISTRY_SOURCE,
                        UnknownCause::Inaccessible,
                    ),
                }
            }
            Ok(None) => {}
            Err(error) => record_uncertainty(
                &mut uncertainty,
                None,
                REGISTRY_SOURCE,
                UnknownCause::RegistryError(error),
            ),
        }
    }

    if let Some(uncertainty) = uncertainty {
        return LocateOutcome::Uncertain { uncertainty, stats };
    }
    LocateOutcome::NotFound { stats }
}

fn source_label(source: &str) -> &str {
    match source {
        "local_app_data_programs" => "用户级安装目录（%LOCALAPPDATA%\\Programs）",
        "local_app_data" => "用户本地应用数据目录（%LOCALAPPDATA%）",
        "program_files" => "系统安装目录（%ProgramFiles%）",
        "program_files_x86" => "系统安装目录（%ProgramFiles(x86)%）",
        REGISTRY_SOURCE => "只读注册表 App Paths",
        other => other,
    }
}

fn make_issue(
    spec: &GuiSpec,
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

fn stat_lines(stats: GuiStats) -> String {
    format!(
        "已检查候选路径 {} 个，查询 App Paths 注册表项 {} 次；仅查询文件元数据与固定注册表项，未递归枚举目录。",
        stats.checked, stats.registry_lookups
    )
}

fn insert_stats(result: &mut DiagnosticResult, stats: GuiStats) {
    result
        .metadata
        .insert("checked_locations".to_owned(), stats.checked.to_string());
    result.metadata.insert(
        "registry_lookups".to_owned(),
        stats.registry_lookups.to_string(),
    );
}

fn finish_found(
    spec: &GuiSpec,
    mut result: DiagnosticResult,
    path: PathBuf,
    source: &'static str,
    stats: GuiStats,
) -> DiagnosticResult {
    result.status = DiagnosticStatus::Passed;
    result.detected_version = None;
    result.executable_path = Some(path.to_string_lossy().into_owned());
    result.summary = format!(
        "{}：已发现 GUI（未验证 CLI）。仅确认固定安装位置存在程序文件，没有启动程序或检查命令行。",
        spec.name
    );
    result.issues.clear();
    result
        .metadata
        .insert("source".to_owned(), source.to_owned());
    result
        .metadata
        .insert("verified_scope".to_owned(), "file_exists".to_owned());
    result
        .metadata
        .insert("cli_verified".to_owned(), "false".to_owned());
    insert_stats(&mut result, stats);
    result.details = Some(format!(
        "发现的 GUI 程序文件：{}\n位置来源：{}\n验证范围：仅确认该路径是普通文件；没有启动程序，没有查询或显示版本。\n未做的事：没有查找、运行或验证 {} 的命令行入口，也没有验证任何其它 CLI 是否可用。\n{}\n这是可选检查，权重为 0，不影响评分。",
        path.to_string_lossy(),
        source_label(source),
        spec.name,
        stat_lines(stats)
    ));
    result
}

fn finish_skipped(
    spec: &GuiSpec,
    mut result: DiagnosticResult,
    stats: GuiStats,
) -> DiagnosticResult {
    result.status = DiagnosticStatus::Skipped;
    result.detected_version = None;
    result.executable_path = None;
    result
        .metadata
        .insert("failure_kind".to_owned(), "optional_not_found".to_owned());
    result
        .metadata
        .insert("cli_verified".to_owned(), "false".to_owned());
    insert_stats(&mut result, stats);
    result.summary = format!("未发现 {} GUI（可选检查已跳过，不影响评分）。", spec.name);
    result.issues = vec![make_issue(
        spec,
        "optional_not_found",
        format!("未发现可选 GUI {}", spec.name),
        format!(
            "在固定的用户/系统安装目录和 App Paths 注册表项中都没有确认 {} 的 GUI 程序文件；该项为可选检查，权重为 0，不影响评分。未发现不代表系统存在故障，也没有据此判断任何 CLI 是否可用。",
            spec.name
        ),
        IssueSeverity::Info,
        spec.install_advice,
    )];
    result.details = Some(format!(
        "{}\n已检查位置仅包括固定的用户/系统安装目录和精确的 App Paths 项；未扫描全盘、开始菜单或用户项目目录。\n未做的事：没有启动 GUI，没有运行或验证任何 CLI。\n这是可选检查，权重为 0，不影响评分。",
        stat_lines(stats)
    ));
    result
}

fn finish_unknown(
    spec: &GuiSpec,
    mut result: DiagnosticResult,
    uncertainty: GuiUncertainty,
    stats: GuiStats,
) -> DiagnosticResult {
    let reason = uncertainty.cause.reason();
    result.status = DiagnosticStatus::Unknown;
    result.detected_version = None;
    result.executable_path = uncertainty
        .path
        .as_ref()
        .map(|path| path.to_string_lossy().into_owned());
    result.metadata.insert(
        "failure_kind".to_owned(),
        uncertainty.cause.as_str().to_owned(),
    );
    result
        .metadata
        .insert("source".to_owned(), uncertainty.source.to_owned());
    if let UnknownCause::RegistryError(error) = &uncertainty.cause {
        result
            .metadata
            .insert("probe_error".to_owned(), error.to_string());
    }
    result
        .metadata
        .insert("cli_verified".to_owned(), "false".to_owned());
    insert_stats(&mut result, stats);
    result.summary = format!(
        "{} GUI 无法确认：{}（这是可选检查，不影响评分）。",
        spec.name, reason
    );
    result.issues = vec![make_issue(
        spec,
        uncertainty.cause.as_str(),
        format!("可选 GUI {} 无法确认", spec.name),
        format!(
            "无法确认 {} 的 GUI 安装状态：{}。该项为可选检查，权重为 0，不影响评分；无法确认不等于未安装，也不代表相关 CLI 可用或不可用。",
            spec.name, reason
        ),
        IssueSeverity::Low,
        spec.verify_advice,
    )];
    let mut lines = Vec::new();
    if let Some(path) = &uncertainty.path {
        lines.push(format!("候选 GUI 程序路径：{}", path.to_string_lossy()));
    }
    lines.push(format!("位置来源：{}", source_label(uncertainty.source)));
    lines.push(format!("无法确认的原因：{reason}。"));
    lines.push(stat_lines(stats));
    lines.push("未做的事：没有启动 GUI，没有运行或验证任何 CLI。".to_owned());
    lines.push(
        "这是可选检查，权重为 0，不影响评分；无法确认不等于未安装，也不代表任何 CLI 的状态。"
            .to_owned(),
    );
    result.details = Some(lines.join("\n"));
    result
}

fn finish_failed(spec: &GuiSpec, mut result: DiagnosticResult) -> DiagnosticResult {
    result.status = DiagnosticStatus::Failed;
    result.detected_version = None;
    result.executable_path = None;
    result
        .metadata
        .insert("failure_kind".to_owned(), "gui_probe_panic".to_owned());
    result
        .metadata
        .insert("cli_verified".to_owned(), "false".to_owned());
    result.summary = format!(
        "{} GUI 检测失败：只读定位探针内部异常。这是检查过程异常，不代表软件未安装。",
        spec.name
    );
    result.issues = vec![make_issue(
        spec,
        "gui_probe_panic",
        format!("{} GUI 检测过程异常", spec.name),
        format!(
            "检查 {} 的 GUI 位置时，只读定位探针发生内部异常（panic），未能继续检测。这是 VibeCheck 检测过程的问题，不代表该软件未安装；这是可选检查，权重为 0，不影响评分。",
            spec.name
        ),
        IssueSeverity::Medium,
        FAILURE_ADVICE,
    )];
    result.details = Some(
        "异常类型：GUI 只读定位探针内部异常（panic）。\n未形成有效结论，未启动任何 GUI 或 CLI 进程。\n这是可选检查，权重为 0，不影响评分；检测过程未读取或保存任何 CLI 输出。".to_owned(),
    );
    result
}

fn finish_cancelled(
    spec: &GuiSpec,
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
    result
        .metadata
        .insert("cli_verified".to_owned(), "false".to_owned());
    result.summary = format!("{} GUI 检查已取消，未完成验证。", spec.name);
    result.issues = vec![make_issue(
        spec,
        "cancelled",
        "检查已取消".to_owned(),
        format!(
            "{} 的 GUI 检查在完成前被取消，没有生成有效结论。",
            spec.name
        ),
        IssueSeverity::Info,
        "可稍后重新检查该项。",
    )];
    result.details = Some(format!(
        "{reason}\n未启动任何 GUI 或 CLI 进程；这是可选检查，权重为 0，不影响评分。"
    ));
    result
}
