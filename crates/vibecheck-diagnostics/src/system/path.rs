//! Read-only PATH configuration inspection without retaining raw PATH text.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use vibecheck_core::{
    CancellationToken, DiagnosticChecker, DiagnosticIssue, DiagnosticResult, DiagnosticStatus,
    IssueSeverity,
};

use crate::process::{PathEnvironment, RegistryPathError, SystemExecutableResolver};
use crate::system::common::{cancelled_result, faq, issue, new_result};

pub const ID: &str = "system.path";
pub const NAME: &str = "系统 PATH 配置";
pub const WEIGHT: f64 = 3.0;

const MAX_EXAMPLES: usize = 4;

/// Result of a local directory metadata check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalPathState {
    Directory,
    NotDirectory,
    Missing,
    Unreadable,
}

/// Injectable read-only PATH environment and local metadata source.
pub trait PathProbe: Send + Sync {
    fn read_environment(&self) -> PathEnvironment;
    fn probe_local_path(&self, path: &Path) -> LocalPathState;
}

/// Production probe: Task-01 environment capture plus local metadata only.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemPathProbe;

impl PathProbe for SystemPathProbe {
    fn read_environment(&self) -> PathEnvironment {
        PathEnvironment::from_process()
    }

    fn probe_local_path(&self, path: &Path) -> LocalPathState {
        match fs::metadata(path) {
            Ok(metadata) if metadata.is_dir() => LocalPathState::Directory,
            Ok(_) => LocalPathState::NotDirectory,
            Err(error) if error.kind() == io::ErrorKind::NotFound => LocalPathState::Missing,
            Err(_) => LocalPathState::Unreadable,
        }
    }
}

/// Checks process, user, and system PATH without ever modifying it.
pub struct SystemPathChecker {
    probe: Arc<dyn PathProbe>,
}

impl SystemPathChecker {
    pub fn new() -> Self {
        Self {
            probe: Arc::new(SystemPathProbe),
        }
    }

    pub fn with_probe<P: PathProbe + 'static>(probe: P) -> Self {
        Self::from_shared_probe(Arc::new(probe))
    }

    pub fn from_shared_probe(probe: Arc<dyn PathProbe>) -> Self {
        Self { probe }
    }

    fn base_result() -> DiagnosticResult {
        let mut result = new_result(ID, NAME, WEIGHT);
        result.check_method =
            "只读捕获进程 PATH、用户级与系统级 PATH（注册表 Path 单值），按与 Task-01 解析器一致的大小写不敏感与词法规范化统计空项、格式异常、未解析变量、不存在目录、非目录、不可读与重复项；仅对本地目录调用 metadata()，不访问 UNC/SMB 路径，不修改 PATH。"
                .to_owned();
        result.explanation = "PATH 是 Windows 查找命令行工具的目录清单。失效目录、重复项或写错的变量引用会让工具“装了却找不到”。用户级与系统级 PATH 会正常合并进当前进程，因此进程 PATH 继承同目录不算重复；重复只在同一来源内部以及用户级与系统级之间统计。为保护隐私，本项不保存或展示原始 PATH、目录清单或环境变量值，只给出分类计数和序号化示例。"
            .to_owned();
        result.official_url = Some(
            "https://learn.microsoft.com/windows/win32/procthread/environment-variables".to_owned(),
        );
        result.faq = vec![
            faq(
                "为什么进程 PATH 里有用户级和系统级目录，却没有报重复？",
                "Windows 启动进程时会把系统级与用户级 PATH 合并为进程 PATH，这是正常继承。VibeCheck 不会把进程 PATH 与注册表来源的正常重叠算作重复；只有同一来源内部，或用户级与系统级之间配置了相同目录，才会计入重复项。",
            ),
            faq(
                "为什么不显示具体是哪个目录有问题？",
                "PATH 可能包含用户名、公司内网路径或环境变量值，属于敏感信息。结果只保留各问题类别的数量和类似“用户 PATH 第 2 项”的序号化示例；排查时可在 Windows 环境变量界面按序号自行核对。",
            ),
            faq(
                "为什么网络路径没有被验证？",
                "访问 UNC 路径（例如 \\\\服务器\\共享）可能触发 SMB 网络请求并造成卡顿或泄露访问意图。VibeCheck 只对本地路径读取 metadata，网络或设备路径会被跳过并计数说明，绝不主动发起网络探测。",
            ),
            faq(
                "VibeCheck 会帮我修改或修复 PATH 吗？",
                "不会。本项只读用户级、系统级和当前进程 PATH，从不写回环境变量或注册表；修复需要在 Windows 环境变量界面中由你自行完成。",
            ),
        ];
        result
    }
}

impl Default for SystemPathChecker {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagnosticChecker for SystemPathChecker {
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
        let environment = self.probe.read_environment();
        if cancel.is_cancelled() {
            return cancelled_result(result);
        }
        let Some(inspection) = inspect_paths(&environment, self.probe.as_ref(), cancel) else {
            return cancelled_result(result);
        };
        result.status = inspection.status;
        result.summary = inspection.summary;
        result.details = Some(inspection.details);
        result.issues = inspection.issues;
        result.metadata = inspection.metadata;
        result
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Process,
    User,
    System,
}

impl Scope {
    fn label(self) -> &'static str {
        match self {
            Self::Process => "进程 PATH",
            Self::User => "用户 PATH",
            Self::System => "系统 PATH",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntryKind {
    Checkable,
    Empty,
    Malformed,
    Unresolved,
    Network,
}

struct ParsedEntry {
    ordinal: usize,
    kind: EntryKind,
    key: Option<String>,
}

#[derive(Default)]
struct PathCounts {
    empty_entries: usize,
    malformed_entries: usize,
    unresolved_variable_entries: usize,
    duplicate_entries: usize,
    missing_directories: usize,
    non_directory_entries: usize,
    unreadable_entries: usize,
    network_entries_skipped: usize,
    checked_directories: usize,
    valid_directories: usize,
}

struct PathInspectionBuilder {
    counts: PathCounts,
    examples: Vec<String>,
    issues: Vec<DiagnosticIssue>,
    metadata: BTreeMap<String, String>,
    first_occurrence: HashMap<String, (Scope, usize)>,
    checkable_keys: HashSet<String>,
    read_error_sources: usize,
}

impl PathInspectionBuilder {
    fn add_example(&mut self, example: String) {
        if self.examples.len() < MAX_EXAMPLES {
            self.examples.push(example);
        }
    }

    fn record_entries(&mut self, entries: &[ParsedEntry], scope: Scope) -> HashSet<String> {
        let mut seen_in_scope = HashSet::new();
        let mut all_keys = HashSet::new();
        for entry in entries {
            match entry.kind {
                EntryKind::Empty => {
                    self.counts.empty_entries += 1;
                    self.add_example(format!("{} 第 {} 项为空项", scope.label(), entry.ordinal));
                }
                EntryKind::Malformed => {
                    self.counts.malformed_entries += 1;
                    self.add_example(format!("{} 第 {} 项格式异常", scope.label(), entry.ordinal));
                }
                EntryKind::Unresolved => {
                    self.counts.unresolved_variable_entries += 1;
                    self.add_example(format!(
                        "{} 第 {} 项含未解析变量",
                        scope.label(),
                        entry.ordinal
                    ));
                }
                EntryKind::Network => {
                    self.counts.network_entries_skipped += 1;
                    self.add_example(format!(
                        "{} 第 {} 项为网络/设备路径（未访问）",
                        scope.label(),
                        entry.ordinal
                    ));
                }
                EntryKind::Checkable => {}
            }

            if matches!(
                entry.kind,
                EntryKind::Checkable | EntryKind::Unresolved | EntryKind::Network
            ) && let Some(key) = &entry.key
            {
                if !seen_in_scope.insert(key.clone()) {
                    self.counts.duplicate_entries += 1;
                    self.add_example(format!(
                        "{} 第 {} 项与前面的目录重复",
                        scope.label(),
                        entry.ordinal
                    ));
                }
                all_keys.insert(key.clone());
                if entry.kind == EntryKind::Checkable {
                    self.checkable_keys.insert(key.clone());
                    self.first_occurrence
                        .entry(key.clone())
                        .or_insert((scope, entry.ordinal));
                }
            }
        }
        all_keys
    }

    fn add_registry_error(&mut self, scope: Scope, error: &RegistryPathError) {
        self.read_error_sources += 1;
        let (prefix, label, code) = match scope {
            Scope::User => ("user", "用户级 PATH", "path.user_read_failed"),
            Scope::System => ("system", "系统级 PATH", "path.system_read_failed"),
            Scope::Process => ("process", "进程 PATH", "path.process_read_failed"),
        };
        let (kind, message) = match error {
            RegistryPathError::Win32(code) => {
                self.metadata
                    .insert(format!("{prefix}_windows_error_code"), code.to_string());
                (
                    "windows_api",
                    format!("读取{label}失败（Windows 注册表错误码 {code}）。"),
                )
            }
            RegistryPathError::InvalidValueType(value_type) => {
                self.metadata.insert(
                    format!("{prefix}_registry_value_type"),
                    value_type.to_string(),
                );
                (
                    "invalid_value_type",
                    format!("读取{label}失败：注册表值类型不受支持（类型 {value_type}）。"),
                )
            }
            RegistryPathError::InvalidUtf16 => (
                "invalid_utf16",
                format!("读取{label}失败：注册表值不是有效的 UTF-16 文本。"),
            ),
            RegistryPathError::TooLarge => (
                "too_large",
                format!("读取{label}失败：注册表值超过安全大小上限。"),
            ),
        };
        self.metadata
            .insert(format!("{prefix}_read_error_type"), kind.to_owned());
        self.issues.push(issue(
            code,
            "PATH 来源读取失败",
            message,
            IssueSeverity::Medium,
            Some("请检查注册表访问权限及 Path 值类型后重试；本次仍会检查其他成功读取的来源，VibeCheck 不会修改 PATH。"),
        ));
    }

    fn add_classification_issues(&mut self) {
        if self.counts.empty_entries > 0 {
            self.issues.push(issue(
                "path.empty_entries",
                "PATH 含空目录项",
                format!(
                    "PATH 中发现 {} 个空项（连续分号或首尾分号会产生空项），这些项不指向有效的工具目录。",
                    self.counts.empty_entries
                ),
                IssueSeverity::Low,
                Some("建议在环境变量编辑器中删除多余的分号；VibeCheck 不会自动修改 PATH。"),
            ));
        }
        if self.counts.malformed_entries > 0 {
            self.issues.push(issue(
                "path.malformed_entries",
                "PATH 含格式异常的目录项",
                format!(
                    "发现 {} 个格式异常的目录项（如引号不配对或包含控制字符），这些项不会被当作有效目录检查。",
                    self.counts.malformed_entries
                ),
                IssueSeverity::Medium,
                Some("请检查并修正环境变量中的引号和不可见控制字符；VibeCheck 不会自动修改 PATH。"),
            ));
        }
        if self.counts.unresolved_variable_entries > 0 {
            self.issues.push(issue(
                "path.unresolved_variables",
                "PATH 含未解析的环境变量",
                format!(
                    "发现 {} 个仍包含未展开变量引用的目录项（可能变量未定义、拼写不一致或超过展开轮次），这些项未做目录探测。",
                    self.counts.unresolved_variable_entries
                ),
                IssueSeverity::Medium,
                Some("请核对用户级与系统级环境变量的名称、拼写和作用域；VibeCheck 不会修改环境变量。"),
            ));
        }
        if self.counts.missing_directories > 0 {
            self.issues.push(issue(
                "path.missing_directories",
                "PATH 指向不存在的目录",
                format!(
                    "发现 {} 个不存在的本地目录；Windows 不会从这些目录中解析到可执行文件。网络路径未做探测，不计入此项。",
                    self.counts.missing_directories
                ),
                IssueSeverity::Medium,
                Some("建议删除失效目录或在原位置恢复对应工具；VibeCheck 不会自动修改 PATH。"),
            ));
        }
        if self.counts.non_directory_entries > 0 {
            self.issues.push(issue(
                "path.non_directory_entries",
                "PATH 指向非目录项",
                format!(
                    "发现 {} 个路径存在但不是目录；Windows 只能从目录中解析命令。",
                    self.counts.non_directory_entries
                ),
                IssueSeverity::Medium,
                Some("请从 PATH 中移除指向文件的项，或改为其所在目录；VibeCheck 不会修改 PATH。"),
            ));
        }
        if self.counts.unreadable_entries > 0 {
            self.issues.push(issue(
                "path.unreadable_entries",
                "部分 PATH 目录无法读取",
                format!(
                    "发现 {} 个本地目录无法读取元数据（可能权限不足、设备不可用或路径格式无效），无法确认这些目录是否可用。",
                    self.counts.unreadable_entries
                ),
                IssueSeverity::Medium,
                Some("请检查目录访问权限或磁盘状态；VibeCheck 不会修改权限或磁盘。"),
            ));
        }
        if self.counts.duplicate_entries > 0 {
            self.issues.push(issue(
                "path.duplicate_entries",
                "PATH 含重复目录",
                format!(
                    "发现 {} 个冗余重复项（按大小写不敏感、去除结尾分隔符后比较）。进程 PATH 与用户/系统 PATH 的正常继承重叠不计为重复；同一来源内部重复，以及用户级与系统级之间重复，会计入此项。",
                    self.counts.duplicate_entries
                ),
                IssueSeverity::Low,
                Some("建议只保留一份目录配置，避免同一来源或用户级与系统级之间重复；无需清理进程正常继承产生的重叠。"),
            ));
        }
        if self.counts.network_entries_skipped > 0 {
            self.issues.push(issue(
                "path.network_paths_skipped",
                "PATH 含未探测的网络或设备路径",
                format!(
                    "发现 {} 个网络、设备或扩展前缀路径；为避免 SMB 或其他网络访问，本项未对这些路径做存在性探测，因此不能确认它们是否可用。",
                    self.counts.network_entries_skipped
                ),
                IssueSeverity::Low,
                Some("如无需从网络位置解析命令，建议改用本地工具目录；VibeCheck 不会发起网络探测。"),
            ));
        }
    }
}

struct PathInspection {
    status: DiagnosticStatus,
    summary: String,
    details: String,
    issues: Vec<DiagnosticIssue>,
    metadata: BTreeMap<String, String>,
}

fn inspect_paths(
    environment: &PathEnvironment,
    probe: &dyn PathProbe,
    cancel: &CancellationToken,
) -> Option<PathInspection> {
    let canonical_dirs =
        SystemExecutableResolver::from_inputs(environment.clone()).effective_path_directories();
    if cancel.is_cancelled() {
        return None;
    }

    let process_entries = parse_scope(environment.process_path.as_deref(), environment);
    let user_entries = match &environment.user_path {
        Ok(raw) => parse_scope(raw.as_deref(), environment),
        Err(_) => Vec::new(),
    };
    let system_entries = match &environment.system_path {
        Ok(raw) => parse_scope(raw.as_deref(), environment),
        Err(_) => Vec::new(),
    };

    let process_state = if environment.process_path.is_none() {
        "missing"
    } else if has_nonempty_entry(&process_entries) {
        "present"
    } else {
        "empty"
    };
    let user_state = match &environment.user_path {
        Err(_) => "read_error",
        Ok(raw) if raw.is_none() => "missing",
        Ok(_) if has_nonempty_entry(&user_entries) => "present",
        Ok(_) => "empty",
    };
    let system_state = match &environment.system_path {
        Err(_) => "read_error",
        Ok(raw) if raw.is_none() => "missing",
        Ok(_) if has_nonempty_entry(&system_entries) => "present",
        Ok(_) => "empty",
    };

    let mut builder = PathInspectionBuilder {
        counts: PathCounts::default(),
        examples: Vec::new(),
        issues: Vec::new(),
        metadata: BTreeMap::new(),
        first_occurrence: HashMap::new(),
        checkable_keys: HashSet::new(),
        read_error_sources: 0,
    };
    builder
        .metadata
        .insert("source_process".to_owned(), process_state.to_owned());
    builder
        .metadata
        .insert("source_user".to_owned(), user_state.to_owned());
    builder
        .metadata
        .insert("source_system".to_owned(), system_state.to_owned());

    match process_state {
        "missing" => builder.issues.push(issue(
            "path.process_missing",
            "当前进程没有 PATH",
            "当前进程环境中不存在 PATH 变量，依赖 PATH 的命令解析可能全部失效。",
            IssueSeverity::High,
            Some("请检查启动环境是否清空了 PATH，并在 Windows 中重新启动 VibeCheck；VibeCheck 不会修改 PATH。"),
        )),
        "empty" => builder.issues.push(issue(
            "path.process_empty",
            "当前进程 PATH 为空",
            "当前进程的 PATH 变量为空或只包含空项，依赖 PATH 的命令可能无法解析。",
            IssueSeverity::High,
            Some("请检查系统与用户级 PATH 配置，并在修正后重新启动 VibeCheck；VibeCheck 不会修改 PATH。"),
        )),
        _ => {}
    }
    if let Err(error) = &environment.user_path {
        builder.add_registry_error(Scope::User, error);
    }
    match &environment.system_path {
        Err(error) => builder.add_registry_error(Scope::System, error),
        Ok(_) if system_state != "present" => builder.issues.push(issue(
            "path.system_empty",
            "系统 PATH 缺失或为空",
            "系统级 PATH 未提供任何可检查的目录项，命令行工具与系统命令可能无法正常解析。",
            IssueSeverity::Medium,
            Some("请检查系统环境变量中的 Path 值是否被误删或清空；VibeCheck 不会修改 PATH。"),
        )),
        Ok(_) => {}
    }

    let _ = builder.record_entries(&process_entries, Scope::Process);
    let user_keys = builder.record_entries(&user_entries, Scope::User);
    let _ = builder.record_entries(&system_entries, Scope::System);

    // User and system entries normally both appear in the inherited process
    // PATH. Only persistent cross-scope duplicates count, once per shared key.
    let mut cross_counted = HashSet::new();
    for entry in &system_entries {
        if matches!(
            entry.kind,
            EntryKind::Checkable | EntryKind::Unresolved | EntryKind::Network
        ) && let Some(key) = &entry.key
            && user_keys.contains(key)
            && cross_counted.insert(key.clone())
        {
            builder.counts.duplicate_entries += 1;
            builder.add_example(format!(
                "{} 第 {} 项与用户级 PATH 重复",
                Scope::System.label(),
                entry.ordinal
            ));
        }
    }

    for directory in &canonical_dirs {
        if cancel.is_cancelled() {
            return None;
        }
        let key = dedupe_path_key(directory);
        if !builder.checkable_keys.contains(&key) {
            continue;
        }
        let Some((scope, ordinal)) = builder.first_occurrence.get(&key).copied() else {
            continue;
        };
        builder.counts.checked_directories += 1;
        let state = probe.probe_local_path(directory);
        if cancel.is_cancelled() {
            return None;
        }
        match state {
            LocalPathState::Directory => builder.counts.valid_directories += 1,
            LocalPathState::Missing => {
                builder.counts.missing_directories += 1;
                builder.add_example(format!("{} 第 {} 项目录不存在", scope.label(), ordinal));
            }
            LocalPathState::NotDirectory => {
                builder.counts.non_directory_entries += 1;
                builder.add_example(format!("{} 第 {} 项存在但不是目录", scope.label(), ordinal));
            }
            LocalPathState::Unreadable => {
                builder.counts.unreadable_entries += 1;
                builder.add_example(format!(
                    "{} 第 {} 项无法读取目录信息",
                    scope.label(),
                    ordinal
                ));
            }
        }
    }

    let nonempty_count = process_entries
        .iter()
        .chain(user_entries.iter())
        .chain(system_entries.iter())
        .filter(|entry| entry.kind != EntryKind::Empty)
        .count();
    let no_usable_entries = nonempty_count == 0;
    if no_usable_entries {
        builder.issues.push(issue(
            "path.no_usable_entries",
            "PATH 为空或无法读取",
            "进程、用户级与系统级 PATH 均未提供可检查的非空路径项，依赖 PATH 的命令可能无法解析。",
            IssueSeverity::High,
            Some("请在系统环境变量中检查 PATH 是否被清空或无法读取；VibeCheck 只读检查，不会自动修改 PATH。"),
        ));
    }
    builder.add_classification_issues();

    let counts = &builder.counts;
    for (key, value) in [
        ("empty_entries", counts.empty_entries),
        ("malformed_entries", counts.malformed_entries),
        (
            "unresolved_variable_entries",
            counts.unresolved_variable_entries,
        ),
        ("duplicate_entries", counts.duplicate_entries),
        ("missing_directories", counts.missing_directories),
        ("non_directory_entries", counts.non_directory_entries),
        ("unreadable_entries", counts.unreadable_entries),
        ("network_entries_skipped", counts.network_entries_skipped),
        ("checked_directories", counts.checked_directories),
        ("valid_directories", counts.valid_directories),
        ("read_error_sources", builder.read_error_sources),
    ] {
        builder.metadata.insert(key.to_owned(), value.to_string());
    }

    let status = if no_usable_entries {
        DiagnosticStatus::Failed
    } else if !builder.issues.is_empty() {
        DiagnosticStatus::Warning
    } else {
        DiagnosticStatus::Passed
    };

    let summary = if status == DiagnosticStatus::Failed {
        "PATH 检查失败：未发现可检查的非空路径项，无法确认命令搜索路径是否正常。".to_owned()
    } else if status == DiagnosticStatus::Warning {
        let mut parts = Vec::new();
        if builder.counts.empty_entries > 0 {
            parts.push(format!("空项 {}", builder.counts.empty_entries));
        }
        if builder.counts.malformed_entries > 0 {
            parts.push(format!("格式异常 {}", builder.counts.malformed_entries));
        }
        if builder.counts.unresolved_variable_entries > 0 {
            parts.push(format!(
                "未解析变量 {}",
                builder.counts.unresolved_variable_entries
            ));
        }
        if builder.counts.missing_directories > 0 {
            parts.push(format!("不存在目录 {}", builder.counts.missing_directories));
        }
        if builder.counts.non_directory_entries > 0 {
            parts.push(format!("非目录项 {}", builder.counts.non_directory_entries));
        }
        if builder.counts.unreadable_entries > 0 {
            parts.push(format!(
                "无法读取目录 {}",
                builder.counts.unreadable_entries
            ));
        }
        if builder.counts.duplicate_entries > 0 {
            parts.push(format!("重复项 {}", builder.counts.duplicate_entries));
        }
        if builder.counts.network_entries_skipped > 0 {
            parts.push(format!(
                "未探测网络/设备路径 {}",
                builder.counts.network_entries_skipped
            ));
        }
        if builder.read_error_sources > 0 {
            parts.push(format!("来源读取失败 {}", builder.read_error_sources));
        }
        if process_state == "missing" {
            parts.push("当前进程 PATH 缺失".to_owned());
        } else if process_state == "empty" {
            parts.push("当前进程 PATH 为空".to_owned());
        }
        if system_state != "present" && system_state != "read_error" {
            parts.push("系统 PATH 缺失或为空".to_owned());
        }
        let counts_text = if parts.is_empty() {
            "存在需要关注的配置问题".to_owned()
        } else {
            parts.join("、")
        };
        let mut text = format!("发现 PATH 配置问题：{counts_text}。");
        if !builder.examples.is_empty() {
            let shown: Vec<&str> = builder
                .examples
                .iter()
                .take(2)
                .map(String::as_str)
                .collect();
            text.push_str(&format!(
                "示例（仅范围、序号与问题类型，不含路径原文）：{}。",
                shown.join("；")
            ));
        }
        text
    } else {
        format!(
            "PATH 检查通过：检查了 {} 个本地目录，未发现明显问题。",
            builder.counts.checked_directories
        )
    };

    let examples_text = if builder.examples.is_empty() {
        "无".to_owned()
    } else {
        builder.examples.join("；")
    };
    let details = format!(
        "检查范围：进程 PATH、用户 PATH、系统 PATH（只读）。\n本地目录探测：{checked} 个（有效目录 {valid} 个；不存在 {missing}；非目录 {non_dir}；无法读取 {unreadable}）。\n分类计数：空项 {empty}；格式异常 {malformed}；未解析变量 {unresolved}；重复项 {duplicate}；未探测网络/设备路径 {network}。\nPATH 来源读取失败：{read_error} 个。\n有限示例（仅范围、序号与问题类型，不包含路径原文）：{examples}。\n限制说明：未解析变量、格式异常与网络/设备路径不会触发本地目录探测；网络路径不会发起 SMB 或其他网络访问；不展示原始 PATH 或环境变量值。",
        checked = builder.counts.checked_directories,
        valid = builder.counts.valid_directories,
        missing = builder.counts.missing_directories,
        non_dir = builder.counts.non_directory_entries,
        unreadable = builder.counts.unreadable_entries,
        empty = builder.counts.empty_entries,
        malformed = builder.counts.malformed_entries,
        unresolved = builder.counts.unresolved_variable_entries,
        duplicate = builder.counts.duplicate_entries,
        network = builder.counts.network_entries_skipped,
        read_error = builder.read_error_sources,
        examples = examples_text,
    );

    Some(PathInspection {
        status,
        summary,
        details,
        issues: builder.issues,
        metadata: builder.metadata,
    })
}

fn has_nonempty_entry(entries: &[ParsedEntry]) -> bool {
    entries.iter().any(|entry| entry.kind != EntryKind::Empty)
}

fn parse_scope(raw: Option<&str>, environment: &PathEnvironment) -> Vec<ParsedEntry> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    let expanded = expand_variables(raw, &environment.variables);
    if expanded.trim().is_empty() {
        return Vec::new();
    }
    let mut entries = Vec::new();
    for (index, segment) in expanded.split(';').enumerate() {
        let ordinal = index + 1;
        let trimmed = segment.trim();
        if trimmed.is_empty() {
            entries.push(ParsedEntry {
                ordinal,
                kind: EntryKind::Empty,
                key: None,
            });
            continue;
        }
        let cleaned = trimmed.trim_matches('"').trim();
        if cleaned.is_empty() {
            entries.push(ParsedEntry {
                ordinal,
                kind: EntryKind::Empty,
                key: None,
            });
            continue;
        }
        if has_malformed_syntax(trimmed) {
            entries.push(ParsedEntry {
                ordinal,
                kind: EntryKind::Malformed,
                key: None,
            });
            continue;
        }
        let kind = if cleaned.contains('%') {
            EntryKind::Unresolved
        } else if is_network_like(cleaned) {
            EntryKind::Network
        } else {
            EntryKind::Checkable
        };
        let normalized = normalize_entry(cleaned, environment.current_dir.as_deref());
        let key = Some(dedupe_path_key(&normalized));
        entries.push(ParsedEntry { ordinal, kind, key });
    }
    entries
}

fn has_malformed_syntax(trimmed: &str) -> bool {
    if trimmed.chars().any(char::is_control) {
        return true;
    }
    let quote_count = trimmed
        .chars()
        .filter(|character| *character == '"')
        .count();
    if quote_count == 0 {
        return false;
    }
    !(quote_count == 2 && trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
}

fn is_network_like(cleaned: &str) -> bool {
    // Conservative: skip every UNC/device path (including \\?\UNC and \\?\C:)
    // before any metadata call. No network or device I/O is attempted.
    cleaned.starts_with(r"\\") || cleaned.starts_with("//")
}

fn normalize_entry(cleaned: &str, current_dir: Option<&Path>) -> PathBuf {
    let candidate = PathBuf::from(cleaned);
    let absolute = if candidate.is_absolute() || candidate.has_root() || has_drive_prefix(cleaned) {
        candidate
    } else if let Some(current_dir) = current_dir {
        current_dir.join(candidate)
    } else {
        candidate
    };
    normalize_lexical(&absolute)
}

fn has_drive_prefix(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    let mut has_root = false;
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => {
                normalized.push(Component::RootDir.as_os_str());
                has_root = true;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(
                    normalized.components().next_back(),
                    Some(Component::Normal(_))
                ) {
                    normalized.pop();
                } else if !has_root {
                    normalized.push("..");
                }
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    if normalized.as_os_str().is_empty() {
        normalized.push(".");
    }
    normalized
}

fn dedupe_path_key(path: &Path) -> String {
    let original = path.to_string_lossy().replace('/', "\\").to_lowercase();
    let mut key = original.clone();
    while key.len() > 3 && key.ends_with('\\') {
        key.pop();
    }
    if key.is_empty() { original } else { key }
}

fn expand_variables(input: &str, variables: &BTreeMap<String, String>) -> String {
    const MAX_EXPANSION_ROUNDS: usize = 8;
    let mut current = input.to_owned();
    for _ in 0..MAX_EXPANSION_ROUNDS {
        let next = expand_variables_once(&current, variables);
        if next == current {
            break;
        }
        current = next;
    }
    current
}

fn expand_variables_once(input: &str, variables: &BTreeMap<String, String>) -> String {
    let mut output = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut index = 0usize;
    let mut copied_until = 0usize;
    while index < bytes.len() {
        if bytes[index] != b'%' {
            index += 1;
            continue;
        }
        let Some(relative_end) = input[index + 1..].find('%') else {
            break;
        };
        let end = index + 1 + relative_end;
        let name = &input[index + 1..end];
        if !name.is_empty() {
            let lookup = variables
                .iter()
                .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
                .map(|(_, value)| value);
            if let Some(value) = lookup {
                output.push_str(&input[copied_until..index]);
                output.push_str(value);
                index = end + 1;
                copied_until = index;
                continue;
            }
        }
        index = end + 1;
    }
    output.push_str(&input[copied_until..]);
    output
}
