//! Read-only, bounded Skills inventory.
//!
//! The scan looks only at each resolved Agent skills root and the shared
//! `<home>/.agents/skills` root, only at direct child directories, and only at
//! each such directory's `SKILL.md`. It never descends into a skill's scripts
//! or resources, never executes code, never follows project references, and
//! never writes to disk. Descriptions are data, not instructions.
//!
//! Frontmatter parsing deliberately implements a small YAML subset without a
//! third-party dependency. Output contains only parsed metadata/paths/status
//! and fixed safe reasons; file bodies and unrelated files are not emitted.
//! Description is still untrusted user-authored text: callers that expose the
//! inventory outside the engine should apply the platform's shared redactor.

mod frontmatter;
mod scanner;

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::ecosystem::EcosystemContext;

/// Maximum number of direct entries examined under one skills root.
pub const MAX_SKILL_DIRECTORIES_PER_ROOT: usize = 500;

/// Maximum accepted `SKILL.md` size: 256 KiB.
pub const MAX_SKILL_FILE_BYTES: usize = 256 * 1024;

/// Minimal recommended description length (Unicode scalar values after
/// collapsing whitespace). Shorter non-empty descriptions are a Warning, not
/// Invalid.
pub const MIN_SKILL_DESCRIPTION_CHARS: usize = 20;

/// Version of the inventory JSON shape (independent of the app package
/// version, which Task-22 synchronizes).
pub const SKILL_INVENTORY_SCHEMA_VERSION: &str = "1.1";

/// Stable skill status. Ordering is also the inventory sort order:
/// Valid, then Warning, then Invalid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillStatus {
    /// All mandatory fields are valid and there are no warnings.
    Valid,
    /// Usable but has a non-fatal metadata or naming concern.
    Warning,
    /// Missing/invalid mandatory metadata, unreadable, non-UTF-8, or too large.
    Invalid,
}

impl SkillStatus {
    /// Stable lower-case identifier used for JSON and CLI output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Valid => "valid",
            Self::Warning => "warning",
            Self::Invalid => "invalid",
        }
    }
}

/// Where a physical skill directory was discovered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillSourceKind {
    /// Shared `<home>/.agents/skills`.
    Shared,
    /// A dedicated Agent skills root.
    Agent,
}

impl SkillSourceKind {
    /// Stable lower-case identifier used for JSON and CLI output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::Agent => "agent",
        }
    }
}

/// One de-duplicated physical skill directory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillRecord {
    /// Declared frontmatter name. For an invalid record whose name could not
    /// be used, this is the directory's leaf name as a display fallback.
    pub name: String,
    /// Parsed description (trimmed); empty when unavailable.
    pub description: String,
    /// Canonical directory path when available, otherwise a normalized
    /// candidate path. This is the physical identity used for de-duplication.
    pub directory_path: String,
    /// Path to the direct `SKILL.md` candidate.
    pub skill_file_path: String,
    /// Root through which this physical directory was first discovered.
    pub root: String,
    /// Shared or Agent source; a directory reachable as both is `Shared`.
    pub source_kind: SkillSourceKind,
    /// Sorted, unique Agent ids that see this physical directory.
    pub agent_ids: Vec<String>,
    /// Final status after metadata validation and cross-path duplicate checks.
    pub status: SkillStatus,
    /// Deterministic, user-readable warnings/error reasons. No file body is
    /// ever included here.
    pub warnings: Vec<String>,
}

/// Root-level read-only scan issue (missing roots are not issues).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SkillScanIssue {
    /// Root whose enumeration/environment encountered the problem.
    pub root: String,
    /// Fixed safe reason; does not echo file content.
    pub message: String,
}

/// Counts for display/integration, computed after de-duplication.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillInventorySummary {
    /// Total unique physical skills.
    pub total: usize,
    /// Count with [`SkillStatus::Valid`].
    pub valid: usize,
    /// Count with [`SkillStatus::Warning`].
    pub warning: usize,
    /// Count with [`SkillStatus::Invalid`].
    pub invalid: usize,
}

/// Complete read-only skills scan result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillInventory {
    /// Inventory schema version (`1.1`).
    pub schema_version: String,
    /// UTC RFC3339 scan completion timestamp.
    pub generated_at: String,
    /// Normalized context home, or an empty string when unavailable.
    pub home: String,
    /// Number of distinct normalized candidate roots examined (including
    /// missing roots; shared and Agent entries at the same lexical root are
    /// merged).
    pub roots_scanned: usize,
    /// Normalized shared-root candidates (listed even if absent).
    pub shared_roots: Vec<String>,
    /// Deterministically sorted unique skills.
    pub skills: Vec<SkillRecord>,
    /// Deterministic root-level warnings/errors.
    pub issues: Vec<SkillScanIssue>,
    /// Final status counts.
    pub summary: SkillInventorySummary,
}

/// Scans all registered Agent roots and the shared root using the real
/// filesystem, read-only metadata/bounded reads, and current UTC time.
///
/// Missing roots are normal. Permission and other filesystem failures become
/// issues or Invalid records rather than panics. The function starts no
/// process and performs no network access.
pub fn scan_skills(ctx: &EcosystemContext) -> SkillInventory {
    let mut inventory = scanner::scan(ctx);
    inventory.schema_version = SKILL_INVENTORY_SCHEMA_VERSION.to_owned();
    inventory.generated_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    inventory.summary = summarize(&inventory.skills);
    inventory
}

fn summarize(skills: &[SkillRecord]) -> SkillInventorySummary {
    let mut summary = SkillInventorySummary {
        total: skills.len(),
        ..SkillInventorySummary::default()
    };
    for skill in skills {
        match skill.status {
            SkillStatus::Valid => summary.valid += 1,
            SkillStatus::Warning => summary.warning += 1,
            SkillStatus::Invalid => summary.invalid += 1,
        }
    }
    summary
}
