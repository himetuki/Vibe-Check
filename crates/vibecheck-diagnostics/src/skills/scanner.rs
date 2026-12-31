//! Bounded filesystem scanning and de-duplication for the skills inventory.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use super::frontmatter::parse_frontmatter;
use super::{
    MAX_SKILL_DIRECTORIES_PER_ROOT, MAX_SKILL_FILE_BYTES, MIN_SKILL_DESCRIPTION_CHARS,
    SkillInventory, SkillInventorySummary, SkillRecord, SkillScanIssue, SkillSourceKind,
    SkillStatus,
};
use crate::ecosystem::{
    EcosystemContext, SHARED_SKILLS_READERS, display_path, normalize_path, path_key,
    resolve_agent_locations, shared_skills_dir,
};

const WARNING_NAME_MISSING: &str = "缺少必填字段 name。";
const WARNING_NAME_INVALID: &str =
    "name 必须为 1–64 位小写字母/数字；连字符只能单个出现，且不能在首尾。";
const WARNING_DESCRIPTION_MISSING: &str = "缺少必填字段 description。";
const WARNING_DIRECTORY_MISMATCH: &str = "目录名与技能 name 不一致。";
const WARNING_DUPLICATE_NAME: &str = "存在同名但不同路径的技能。";

pub(super) struct DirectoryListing {
    pub(super) names: Vec<OsString>,
    pub(super) errors: Vec<io::ErrorKind>,
    pub(super) truncated: bool,
}

pub(super) enum BoundedRead {
    Bytes(Vec<u8>),
    TooLarge,
}

/// Narrow filesystem seam so permission errors and canonicalization failures
/// can be tested without consulting real user directories.
pub(super) trait SkillFileSystem {
    fn is_directory(&self, path: &Path) -> io::Result<bool>;
    fn read_directory(&self, path: &Path, max_names: usize) -> io::Result<DirectoryListing>;
    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf>;
    fn read_bounded(&self, path: &Path, max_bytes: usize) -> io::Result<BoundedRead>;
    fn entry_exists(&self, path: &Path) -> bool;
}

struct SystemFileSystem;

impl SkillFileSystem for SystemFileSystem {
    fn is_directory(&self, path: &Path) -> io::Result<bool> {
        fs::metadata(path).map(|metadata| metadata.is_dir())
    }

    fn read_directory(&self, path: &Path, max_names: usize) -> io::Result<DirectoryListing> {
        let entries = fs::read_dir(path)?;
        // Keep the lexicographically smallest names while streaming, so a huge
        // directory never causes an unbounded allocation and the selected
        // subset is deterministic rather than filesystem-order dependent.
        let mut names = BTreeSet::new();
        let mut errors = Vec::new();
        let mut total_names = 0_usize;
        for entry in entries {
            match entry {
                Ok(entry) => {
                    total_names = total_names.saturating_add(1);
                    let name = entry.file_name();
                    if names.len() < max_names {
                        names.insert(name);
                    } else if max_names > 0 && names.last().is_some_and(|last| name < *last) {
                        names.insert(name);
                        names.pop_last();
                    }
                }
                Err(error) => errors.push(error.kind()),
            }
        }
        Ok(DirectoryListing {
            names: names.into_iter().collect(),
            errors,
            truncated: total_names > max_names,
        })
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        fs::canonicalize(path)
    }

    fn read_bounded(&self, path: &Path, max_bytes: usize) -> io::Result<BoundedRead> {
        let file = File::open(path)?;
        let mut bytes = Vec::new();
        file.take(max_bytes.saturating_add(1) as u64)
            .read_to_end(&mut bytes)?;
        if bytes.len() > max_bytes {
            Ok(BoundedRead::TooLarge)
        } else {
            Ok(BoundedRead::Bytes(bytes))
        }
    }

    fn entry_exists(&self, path: &Path) -> bool {
        fs::symlink_metadata(path).is_ok()
    }
}

struct RootTask {
    path: PathBuf,
    root: String,
    is_shared: bool,
    owners: BTreeSet<String>,
}

pub(super) fn scan(ctx: &EcosystemContext) -> SkillInventory {
    scan_with_file_system(ctx, &SystemFileSystem)
}

fn scan_with_file_system<F: SkillFileSystem>(
    ctx: &EcosystemContext,
    filesystem: &F,
) -> SkillInventory {
    let (tasks, shared_roots) = collect_root_tasks(ctx);
    let home = if ctx.home.as_os_str().is_empty() || !ctx.home.is_absolute() {
        String::new()
    } else {
        display_path(&normalize_path(&ctx.home))
    };

    let mut skills: Vec<SkillRecord> = Vec::new();
    let mut issues: Vec<SkillScanIssue> = Vec::new();
    let mut seen_directories: HashMap<String, Option<usize>> = HashMap::new();

    for task in &tasks {
        scan_root(
            filesystem,
            task,
            &mut skills,
            &mut issues,
            &mut seen_directories,
        );
    }

    issues.sort();
    issues.dedup();
    apply_duplicate_name_warnings(&mut skills);
    for skill in &mut skills {
        skill.warnings.sort();
        skill.warnings.dedup();
    }
    skills.sort_by(compare_records);

    SkillInventory {
        schema_version: String::new(),
        generated_at: String::new(),
        home,
        roots_scanned: tasks.len(),
        shared_roots,
        skills,
        issues,
        summary: SkillInventorySummary::default(),
    }
}

fn collect_root_tasks(ctx: &EcosystemContext) -> (Vec<RootTask>, Vec<String>) {
    let mut tasks: Vec<RootTask> = Vec::new();
    let mut indexes: HashMap<String, usize> = HashMap::new();
    let agents = resolve_agent_locations(ctx);
    let mut extra_readers: HashMap<String, Vec<String>> = HashMap::new();
    for reader in &agents {
        for target in &reader.skills_also {
            extra_readers
                .entry(target.clone())
                .or_default()
                .push(reader.id.clone());
        }
    }

    for agent in agents {
        let mut owners_for_agent = vec![agent.id.clone()];
        if let Some(readers) = extra_readers.get(&agent.id) {
            owners_for_agent.extend(readers.iter().cloned());
        }
        for directory in agent.skills_dirs {
            let path = normalize_path(Path::new(&directory));
            let key = path_key(&path);
            if let Some(index) = indexes.get(&key).copied() {
                tasks[index].owners.extend(owners_for_agent.iter().cloned());
            } else {
                let owners: BTreeSet<String> = owners_for_agent.iter().cloned().collect();
                indexes.insert(key, tasks.len());
                tasks.push(RootTask {
                    root: display_path(&path),
                    path,
                    is_shared: false,
                    owners,
                });
            }
        }
    }

    let mut shared_roots = Vec::new();
    if let Some(shared) = shared_skills_dir(ctx) {
        let shared_root = display_path(&shared);
        shared_roots.push(shared_root.clone());
        let key = path_key(&shared);
        let readers: BTreeSet<String> = SHARED_SKILLS_READERS
            .iter()
            .map(|reader| (*reader).to_owned())
            .collect();
        if let Some(index) = indexes.get(&key).copied() {
            tasks[index].is_shared = true;
            tasks[index].owners.extend(readers);
        } else {
            indexes.insert(key, tasks.len());
            tasks.push(RootTask {
                path: shared,
                root: shared_root,
                is_shared: true,
                owners: readers,
            });
        }
    }
    (tasks, shared_roots)
}

fn scan_root<F: SkillFileSystem>(
    filesystem: &F,
    task: &RootTask,
    skills: &mut Vec<SkillRecord>,
    issues: &mut Vec<SkillScanIssue>,
    seen_directories: &mut HashMap<String, Option<usize>>,
) {
    let listing = match filesystem.read_directory(&task.path, MAX_SKILL_DIRECTORIES_PER_ROOT) {
        Ok(listing) => listing,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => {
            issues.push(SkillScanIssue {
                root: task.root.clone(),
                message: root_read_error_message(error.kind()).to_owned(),
            });
            return;
        }
    };

    for error in listing.errors {
        issues.push(SkillScanIssue {
            root: task.root.clone(),
            message: format!(
                "枚举技能根时有部分子项读取失败（{}），已跳过。",
                io_error_label(error)
            ),
        });
    }

    let mut names = listing.names;
    names.sort();
    let mut truncated = listing.truncated;
    if names.len() > MAX_SKILL_DIRECTORIES_PER_ROOT {
        names.truncate(MAX_SKILL_DIRECTORIES_PER_ROOT);
        truncated = true;
    }
    if truncated {
        issues.push(SkillScanIssue {
            root: task.root.clone(),
            message: format!(
                "技能根的直接子项超过上限（最多 {MAX_SKILL_DIRECTORIES_PER_ROOT} 个），仅检查排序后的前 {MAX_SKILL_DIRECTORIES_PER_ROOT} 项。"
            ),
        });
    }

    for name in names {
        let observed = task.path.join(&name);
        match filesystem.is_directory(&observed) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                issues.push(SkillScanIssue {
                    root: task.root.clone(),
                    message: format!(
                        "检查技能根直接子目录时发生文件系统错误（{}），已跳过。",
                        io_error_label(error.kind())
                    ),
                });
                continue;
            }
        }

        let physical_dir = match filesystem.canonicalize(&observed) {
            Ok(path) => friendly_canonical(&path),
            Err(_) => normalize_path(&observed),
        };
        let key = path_key(&physical_dir);
        match seen_directories.get(&key).copied() {
            Some(Some(index)) => {
                merge_attribution(&mut skills[index], task);
                continue;
            }
            Some(None) => continue,
            None => {}
        }

        let directory_name = physical_dir
            .file_name()
            .unwrap_or(name.as_os_str())
            .to_string_lossy()
            .into_owned();
        match inspect_skill(filesystem, task, &physical_dir, &directory_name) {
            Some(record) => {
                let index = skills.len();
                skills.push(record);
                seen_directories.insert(key, Some(index));
            }
            None => {
                seen_directories.insert(key, None);
            }
        }
    }
}

fn inspect_skill<F: SkillFileSystem>(
    filesystem: &F,
    task: &RootTask,
    physical_dir: &Path,
    directory_name: &str,
) -> Option<SkillRecord> {
    let skill_file = physical_dir.join("SKILL.md");
    let (name, description, status, warnings) =
        match filesystem.read_bounded(&skill_file, MAX_SKILL_FILE_BYTES) {
            Ok(BoundedRead::Bytes(bytes)) => {
                let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
                match std::str::from_utf8(bytes) {
                    Ok(text) => evaluate_metadata(text, directory_name),
                    Err(_) => invalid_metadata(
                        directory_name,
                        "SKILL.md 不是有效的 UTF-8 文本。".to_owned(),
                    ),
                }
            }
            Ok(BoundedRead::TooLarge) => invalid_metadata(
                directory_name,
                format!("SKILL.md 超过 {MAX_SKILL_FILE_BYTES} 字节上限。"),
            ),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if filesystem.entry_exists(&skill_file) {
                    invalid_metadata(
                        directory_name,
                        "无法读取 SKILL.md：目标不存在或链接已失效。".to_owned(),
                    )
                } else {
                    return None;
                }
            }
            Err(error) => invalid_metadata(
                directory_name,
                format!("无法读取 SKILL.md：{}。", io_error_label(error.kind())),
            ),
        };

    Some(SkillRecord {
        name,
        description,
        directory_path: display_path(physical_dir),
        skill_file_path: display_path(&skill_file),
        root: task.root.clone(),
        source_kind: if task.is_shared {
            SkillSourceKind::Shared
        } else {
            SkillSourceKind::Agent
        },
        agent_ids: task.owners.iter().cloned().collect(),
        status,
        warnings,
    })
}

fn evaluate_metadata(
    text: &str,
    directory_name: &str,
) -> (String, String, SkillStatus, Vec<String>) {
    let frontmatter = match parse_frontmatter(text) {
        Ok(frontmatter) => frontmatter,
        Err(error) => return invalid_metadata(directory_name, error.message().to_owned()),
    };

    let raw_name = frontmatter.name.unwrap_or_default().trim().to_owned();
    let description = frontmatter
        .description
        .unwrap_or_default()
        .trim()
        .to_owned();
    let name = if raw_name.is_empty() {
        directory_name.to_owned()
    } else {
        raw_name.clone()
    };

    let mut status = SkillStatus::Valid;
    let mut warnings = Vec::new();

    if raw_name.is_empty() {
        status = SkillStatus::Invalid;
        warnings.push(WARNING_NAME_MISSING.to_owned());
    } else if !is_valid_skill_name(&raw_name) {
        status = SkillStatus::Invalid;
        warnings.push(WARNING_NAME_INVALID.to_owned());
    }

    if description.is_empty() {
        status = SkillStatus::Invalid;
        warnings.push(WARNING_DESCRIPTION_MISSING.to_owned());
    } else if normalized_description_chars(&description) < MIN_SKILL_DESCRIPTION_CHARS {
        promote_to_warning(&mut status);
        warnings.push(format!(
            "description 过短（建议至少 {MIN_SKILL_DESCRIPTION_CHARS} 个字符）。"
        ));
    }

    if !raw_name.is_empty() && is_valid_skill_name(&raw_name) && raw_name != directory_name {
        promote_to_warning(&mut status);
        warnings.push(WARNING_DIRECTORY_MISMATCH.to_owned());
    }

    (name, description, status, warnings)
}

fn invalid_metadata(
    directory_name: &str,
    reason: String,
) -> (String, String, SkillStatus, Vec<String>) {
    (
        directory_name.to_owned(),
        String::new(),
        SkillStatus::Invalid,
        vec![reason],
    )
}

fn promote_to_warning(status: &mut SkillStatus) {
    if *status == SkillStatus::Valid {
        *status = SkillStatus::Warning;
    }
}

fn normalized_description_chars(description: &str) -> usize {
    description
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .count()
}

/// Agent Skills name convention: 1–64 ASCII lowercase letters/digits/hyphens,
/// no leading/trailing hyphen, and no consecutive hyphens.
pub(crate) fn is_valid_skill_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    if bytes.first() == Some(&b'-') || bytes.last() == Some(&b'-') {
        return false;
    }
    let mut previous_hyphen = false;
    for byte in bytes {
        match byte {
            b'a'..=b'z' | b'0'..=b'9' => previous_hyphen = false,
            b'-' if !previous_hyphen => previous_hyphen = true,
            _ => return false,
        }
    }
    true
}

fn merge_attribution(record: &mut SkillRecord, task: &RootTask) {
    record.agent_ids.extend(task.owners.iter().cloned());
    record.agent_ids.sort();
    record.agent_ids.dedup();
    if task.is_shared && record.source_kind != SkillSourceKind::Shared {
        record.source_kind = SkillSourceKind::Shared;
        record.root.clone_from(&task.root);
    }
}

fn apply_duplicate_name_warnings(skills: &mut [SkillRecord]) {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for skill in skills
        .iter()
        .filter(|skill| skill.status != SkillStatus::Invalid)
    {
        *counts.entry(skill.name.clone()).or_default() += 1;
    }
    for skill in skills {
        if skill.status != SkillStatus::Invalid && counts.get(&skill.name).copied().unwrap_or(0) > 1
        {
            skill.warnings.push(WARNING_DUPLICATE_NAME.to_owned());
            promote_to_warning(&mut skill.status);
        }
    }
}

fn compare_records(left: &SkillRecord, right: &SkillRecord) -> std::cmp::Ordering {
    left.status
        .cmp(&right.status)
        .then_with(|| left.name.cmp(&right.name))
        .then_with(|| left.directory_path.cmp(&right.directory_path))
        .then_with(|| left.agent_ids.cmp(&right.agent_ids))
        .then_with(|| left.root.cmp(&right.root))
}

fn root_read_error_message(kind: io::ErrorKind) -> &'static str {
    match kind {
        io::ErrorKind::PermissionDenied => "无法读取技能根：没有读取权限，已跳过。",
        io::ErrorKind::NotADirectory => "技能根不是目录，已跳过。",
        _ => "无法读取技能根：文件系统错误，已跳过。",
    }
}

fn io_error_label(kind: io::ErrorKind) -> &'static str {
    match kind {
        io::ErrorKind::PermissionDenied => "没有读取权限",
        io::ErrorKind::NotFound => "不存在",
        io::ErrorKind::NotADirectory => "路径不是目录",
        io::ErrorKind::InvalidData => "数据无效",
        io::ErrorKind::AlreadyExists => "目标已存在",
        _ => "文件系统错误",
    }
}

#[cfg(windows)]
fn friendly_canonical(path: &Path) -> PathBuf {
    let display = path.to_string_lossy();
    if let Some(rest) = display.strip_prefix(r"\\?\UNC\") {
        return normalize_path(Path::new(&format!(r"\\{rest}")));
    }
    if let Some(rest) = display.strip_prefix(r"\\?\")
        && rest.as_bytes().get(1) == Some(&b':')
    {
        return normalize_path(Path::new(rest));
    }
    normalize_path(path)
}

#[cfg(not(windows))]
fn friendly_canonical(path: &Path) -> PathBuf {
    normalize_path(path)
}
