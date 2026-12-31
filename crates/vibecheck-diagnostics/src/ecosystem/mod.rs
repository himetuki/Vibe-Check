//! Read-only Agent ecosystem directory.
//!
//! This module records path facts independently in Rust; it does not embed,
//! compile, or call Magpie. Locations were checked against the read-only
//! excerpts from `yetone/magpie` at commit
//! `f91b11f2e79e5bcdcdc5dd07ee9a51fcc35163b6`:
//!
//! - `internal/library/targets.go`: fixed per-Agent skills/MCP targets,
//!   `readsShared`, `SkillsAlso`, and version-conditioned `SharedToo`;
//! - `internal/agent/*.go`: actual constructors deciding `a.Dir`/`a.Path`
//!   from home, Windows AppData and path-variable overrides;
//! - `internal/appdir/*.go`: Codex/Claude/ZCode/Hermes/MiniMax roots and
//!   Windows home rules;
//! - `internal/library/mcp.go`: per-format MCP file shapes.
//!
//! The 1.2 expansion covers the fixed local user-level targets in the pinned
//! reference. It intentionally does not follow WSL distros, plugin-supplied
//! agents, dynamic `omp#profile`/`hermes#profile`/`claude#folder` instances,
//! or the macOS-only isolated Claude Desktop twin.
//!
//! Resolution performs metadata-only existence checks. It never opens a
//! configuration file, reads credentials, creates a directory, enumerates
//! project directories, starts a process, or makes a network request.
//!
//! Deliberate conservative boundaries:
//! - environment path overrides must be non-empty and absolute; relative
//!   values are treated as unset (including OpenCode's override, where the
//!   reference would resolve a relative value against the process cwd);
//! - Kimi's old kimi-cli `.config/agents/skills` root is listed when it exists;
//!   cross-agent `skills_also` reads are attributed without repeating roots;
//! - DSH profiles/patch YAML are intentionally not enumerated because they can
//!   contain model or service credentials; DSH has no automatic MCP location;
//! - Claude Desktop and VS Code are extra MCP-client entries, not new Agent
//!   CLI detectors, and require an absolute `APPDATA` for their locations.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Upstream read-only reference commit for the path facts in this module.
pub const ECOSYSTEM_REFERENCE_COMMIT: &str = "f91b11f2e79e5bcdcdc5dd07ee9a51fcc35163b6";

/// Process path variables read by [`EcosystemContext::from_process`].
///
/// Only path-selection variables are retained; arbitrary environment values
/// (tokens, proxy credentials, etc.) are neither copied into the context nor
/// inspected by resolution.
pub const ECOSYSTEM_ENV_VARS: &[&str] = &[
    "ANTE_HOME",
    "APPDATA",
    "ASTRBOT_ROOT",
    "ATOMCODE_HOME",
    "BUB_HOME",
    "CLAUDE_CONFIG_DIR",
    "CLINE_DATA_DIR",
    "CLINE_DIR",
    "CLINE_MCP_SETTINGS_PATH",
    "CODEBUDDY_CONFIG_DIR",
    "CODEX_HOME",
    "COPILOT_HOME",
    "DEVECO_CONFIG_DIR",
    "DS_BOT_HOME",
    "DS_BOT_SHELL_DATA",
    "DSH_HOME",
    "FACTORY_HOME_OVERRIDE",
    "FEYNMAN_HOME",
    "GROK_APP_HOME",
    "GROK_HOME",
    "HANA_HOME",
    "HERMES_HOME",
    "HOME",
    "JCODE_HOME",
    "KIMI_CODE_HOME",
    "KIMI_SHARE_DIR",
    "KIGI_SHARE_DIR",
    "KYRN_AGENT_DIR",
    "KYRN_CODING_AGENT_DIR",
    "LIVEAGENT_HOME",
    "LOCALAPPDATA",
    "MAGPIE_ZED_CONFIG_DIR",
    "MAVIS_DATA_DIR",
    "MIMOCODE_HOME",
    "MINIMAX_DATA_DIR",
    "MU_AGENT_DIR",
    "MU_CODING_AGENT_DIR",
    "OMB_DATA_DIR",
    "OMO_CODING_AGENT_DIR",
    "OMP_PROFILE",
    "OPENCLAW_CONFIG_PATH",
    "OPENCLAW_HOME",
    "OPENCLAW_PROFILE",
    "OPENCLAW_STATE_DIR",
    "OPENCODE_CONFIG_DIR",
    "PAIMON_CONFIG_HOME",
    "PI_CODING_AGENT_DIR",
    "PI_CONFIG_DIR",
    "PI_DESKTOP_AGENTS_DIR",
    "PI_PROFILE",
    "PRIME_AGENT_CODING_AGENT_DIR",
    "QODERCN_CONFIG_DIR",
    "QODER_CONFIG_DIR",
    "QWEN_HOME",
    "REASONIX_HOME",
    "SENPI_CODING_AGENT_DIR",
    "STEPCODE_CONFIG_DIR",
    "STEP_CODING_AGENT_DIR",
    "USERPROFILE",
    "VIBE_HOME",
    "WORKBUDDY_CONFIG_DIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
];

/// Supported Agents that actually read the shared `<home>/.agents/skills`.
///
/// This is the intersection of the supported registry with Magpie's
/// `readsShared` list at the reference commit. Claude, Cursor, Copilot and
/// Qwen are deliberately absent: Claude only reads its own skills folder in
/// the reference, Cursor/Copilot have their own folders, and Qwen's shared
/// lookup depends on version/settings rather than being unconditional.
pub const SHARED_SKILLS_READERS: &[&str] = &[
    "codex",
    "gemini",
    "opencode",
    "deveco",
    "crush",
    "dsh",
    "dsh-desktop",
    "ds-bot",
    "commandcode",
    "devin",
    "droid",
    "cline",
    "grok",
    "kigi",
    "grok-app",
    "fx",
    "alma",
    "kimi",
    "omo",
    "zcode",
    "mu",
    "feynman",
    "oi",
    "prime-agent",
    "stepcode",
    "paimon",
    "goose",
    "cindy",
    "craft-agents",
    "tuanjie-cowork",
    "openbot",
    "dim",
    "bub",
    "zed",
];

/// Injectable home and path-variable context for ecosystem resolution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EcosystemContext {
    /// User's home folder. Prefer an absolute path for injected contexts.
    pub home: PathBuf,
    /// Path-related environment variables (not a dump of the whole process
    /// environment). Injected values may be relative to test the conservative
    /// "relative means unset" rule.
    pub variables: BTreeMap<String, String>,
}

impl EcosystemContext {
    /// Reads only the allow-listed path variables from the current process.
    ///
    /// Windows prefers `USERPROFILE` with `HOME` as a fallback; other systems
    /// prefer `HOME` with `USERPROFILE` as a fallback. Missing, relative, or
    /// non-Unicode values are ignored. Nothing on disk is read here.
    pub fn from_process() -> Self {
        let mut variables = BTreeMap::new();
        for name in ECOSYSTEM_ENV_VARS {
            if let Ok(value) = std::env::var(name)
                && !value.is_empty()
            {
                variables.insert((*name).to_owned(), value);
            }
        }
        let home = preferred_home(&variables).unwrap_or_default();
        Self { home, variables }
    }

    /// Builds an injected context with a chosen home and no environment
    /// overrides. Useful for `--home` isolation and deterministic tests.
    pub fn from_home(home: impl Into<PathBuf>) -> Self {
        Self::from_injected(home, BTreeMap::new())
    }

    /// Builds a fully injected context without consulting the real process
    /// environment or touching the filesystem.
    pub fn from_injected(home: impl Into<PathBuf>, variables: BTreeMap<String, String>) -> Self {
        Self {
            home: home.into(),
            variables,
        }
    }
}

/// The broad role of an ecosystem entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    /// An Agent whose CLI was already checked by the 1.0 built-in factory.
    ExistingCli,
    /// An existing 1.0 GUI-only check; this entry does not add a CLI check.
    ExistingGui,
    /// A new optional Agent CLI candidate for 1.1.
    ExtendedCli,
    /// A directory/skills-only ecosystem entry with no new CLI detector.
    SkillOnly,
    /// An additional user-level MCP client outside the Agent CLI list.
    ExternalClient,
}

impl AgentRole {
    /// Stable lower-case identifier used for JSON and CLI output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExistingCli => "existing_cli",
            Self::ExistingGui => "existing_gui",
            Self::ExtendedCli => "extended_cli",
            Self::SkillOnly => "skill_only",
            Self::ExternalClient => "external_client",
        }
    }
}

/// MCP configuration family understood by the location registry.
///
/// This is metadata only: Task-17 never parses an MCP file. JSON-family
/// entries can still differ in which top-level key they use; the parser
/// adapters decide that separately.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum McpConfigFormat {
    /// Standard JSON shape with `mcpServers` (or the explicitly supported
    /// `servers` equivalent). Includes Claude, Gemini, Cursor, Copilot, Qwen,
    /// Kimi, Droid, Claude Desktop and VS Code.
    #[serde(rename = "json_standard")]
    JsonStandard,
    /// Codex `config.toml`, with MCP servers under `[mcp_servers.<name>]`.
    #[serde(rename = "codex_toml")]
    CodexToml,
    /// OpenCode `opencode.json`, with an `mcp` object.
    #[serde(rename = "opencode_json")]
    OpenCodeJson,
    /// ZCode `cli/config.json`, with servers under `mcp.servers`.
    #[serde(rename = "zcode_json")]
    ZCodeJson,
    /// Crush `crush.json`, with servers directly under `mcp`.
    #[serde(rename = "crush_json")]
    CrushJson,
    /// Cline CLI `cline_mcp_settings.json`, whose transport may be nested.
    #[serde(rename = "cline_json")]
    ClineJson,
    /// Zed `settings.json`, with servers under `context_servers`.
    #[serde(rename = "zed_json")]
    ZedJson,
    /// LiveAgent `config.json.live-mcp.json`, whose `servers` is an array.
    #[serde(rename = "live_agent_json")]
    LiveAgentJson,
    /// oi `mcp.json`, with `servers` precedence and object env references.
    #[serde(rename = "oi_json")]
    OiJson,
    /// fx `mcp.json`, with dynamic `mcp`/`mcpServers` and array commands.
    #[serde(rename = "fx_json")]
    FxJson,
    /// OpenClaw `openclaw.json`, with servers under `mcp.servers`.
    #[serde(rename = "openclaw_json")]
    OpenClawJson,
    /// Grok-family `config.toml`, reusing the bounded `[mcp_servers.*]`
    /// reader with its own display label.
    #[serde(rename = "grok_toml")]
    GrokToml,
    /// Explicitly not supported by an automatic adapter.
    #[serde(rename = "unsupported")]
    Unsupported,
}

impl McpConfigFormat {
    /// Stable lower-case identifier used for JSON and CLI output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::JsonStandard => "json_standard",
            Self::CodexToml => "codex_toml",
            Self::OpenCodeJson => "opencode_json",
            Self::ZCodeJson => "zcode_json",
            Self::CrushJson => "crush_json",
            Self::ClineJson => "cline_json",
            Self::ZedJson => "zed_json",
            Self::LiveAgentJson => "live_agent_json",
            Self::OiJson => "oi_json",
            Self::FxJson => "fx_json",
            Self::OpenClawJson => "openclaw_json",
            Self::GrokToml => "grok_toml",
            Self::Unsupported => "unsupported",
        }
    }
}

impl fmt::Display for McpConfigFormat {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// One known user-level MCP candidate, with metadata-only existence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownMcpLocation {
    /// Registered Agent/client id that reads this file.
    pub agent_id: String,
    /// Human-readable source label.
    pub label: String,
    /// Normalized absolute candidate path. Missing candidates are still
    /// listed; only metadata was checked.
    pub path: String,
    /// Configuration family for a parser/discovery adapter.
    pub format: McpConfigFormat,
    /// Whether the candidate currently exists as a regular file. A directory
    /// or inaccessible/missing entry reports `false`; no content is read.
    pub exists: bool,
}

/// Resolved user-level locations and static metadata for one Agent/client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentLocations {
    /// Stable Agent/client id, e.g. `codex` or `claude-desktop`.
    pub id: String,
    /// Product display name.
    pub name: String,
    /// Broad role in the 1.1 ecosystem.
    pub role: AgentRole,
    /// Bare CLI command for an existing or planned Agent version detector.
    /// `None` for GUI-only, skills-only, and MCP-client entries.
    pub cli_command: Option<String>,
    /// Whether 1.0 already registered a built-in check for this Agent.
    pub is_existing_builtin: bool,
    /// Resolved user-level configuration root; still listed when absent.
    pub config_dir: Option<String>,
    /// Whether `config_dir` is an existing directory. Metadata only.
    pub config_dir_exists: bool,
    /// Dedicated user-level skills roots (the shared root is scanned
    /// separately and is not repeated in every Agent entry).
    pub skills_dirs: Vec<String>,
    /// Known user-level MCP candidates for this source.
    pub mcp_locations: Vec<KnownMcpLocation>,
    /// Other registered Agents whose dedicated skills roots this Agent also
    /// reads. These are attribution edges, not repeated roots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills_also: Vec<String>,
    /// Resolution caveats, conservative fallbacks, and scope notes.
    pub notes: Vec<String>,
}

struct AgentSpec {
    id: &'static str,
    name: &'static str,
    role: AgentRole,
    cli_command: Option<&'static str>,
    is_existing_builtin: bool,
    resolve: fn(&EcosystemContext, Option<&Path>) -> ResolvedPaths,
}

const AGENT_SPECS: &[AgentSpec] = &[
    AgentSpec {
        id: "codex",
        name: "Codex CLI",
        role: AgentRole::ExistingCli,
        cli_command: Some("codex"),
        is_existing_builtin: true,
        resolve: resolve_codex,
    },
    AgentSpec {
        id: "claude",
        name: "Claude Code",
        role: AgentRole::ExistingCli,
        cli_command: Some("claude"),
        is_existing_builtin: true,
        resolve: resolve_claude,
    },
    AgentSpec {
        id: "gemini",
        name: "Gemini CLI",
        role: AgentRole::ExistingCli,
        cli_command: Some("gemini"),
        is_existing_builtin: true,
        resolve: resolve_gemini,
    },
    AgentSpec {
        id: "opencode",
        name: "OpenCode",
        role: AgentRole::ExistingCli,
        cli_command: Some("opencode"),
        is_existing_builtin: true,
        resolve: resolve_opencode,
    },
    AgentSpec {
        id: "cursor",
        name: "Cursor",
        role: AgentRole::ExtendedCli,
        cli_command: Some("cursor-agent"),
        is_existing_builtin: false,
        resolve: resolve_cursor,
    },
    AgentSpec {
        id: "copilot",
        name: "GitHub Copilot CLI",
        role: AgentRole::ExtendedCli,
        cli_command: Some("copilot"),
        is_existing_builtin: false,
        resolve: resolve_copilot,
    },
    AgentSpec {
        id: "qwen",
        name: "Qwen Code",
        role: AgentRole::ExtendedCli,
        cli_command: Some("qwen"),
        is_existing_builtin: false,
        resolve: resolve_qwen,
    },
    AgentSpec {
        id: "kimi",
        name: "Kimi Code",
        role: AgentRole::ExtendedCli,
        cli_command: Some("kimi"),
        is_existing_builtin: false,
        resolve: resolve_kimi,
    },
    AgentSpec {
        id: "droid",
        name: "Factory Droid",
        role: AgentRole::ExtendedCli,
        cli_command: Some("droid"),
        is_existing_builtin: false,
        resolve: resolve_droid,
    },
    AgentSpec {
        id: "zcode",
        name: "ZCode",
        role: AgentRole::ExistingGui,
        cli_command: None,
        is_existing_builtin: true,
        resolve: resolve_zcode,
    },
    AgentSpec {
        id: "dsh",
        name: "DeepSeek Harness",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_dsh,
    },
    AgentSpec {
        id: "claude-desktop",
        name: "Claude Desktop",
        role: AgentRole::ExternalClient,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_claude_desktop,
    },
    AgentSpec {
        id: "vscode",
        name: "Visual Studio Code",
        role: AgentRole::ExternalClient,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_vscode,
    },
    AgentSpec {
        id: "cc-haha",
        name: "cc-haha",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_claude,
    },
    AgentSpec {
        id: "agy",
        name: "Antigravity CLI",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_antigravity,
    },
    AgentSpec {
        id: "antigravity",
        name: "Antigravity",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_antigravity,
    },
    AgentSpec {
        id: "deveco",
        name: "DevEco Code",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_deveco,
    },
    AgentSpec {
        id: "mimocode",
        name: "MiMo Code",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_mimocode,
    },
    AgentSpec {
        id: "pi",
        name: "Pi",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_pi,
    },
    AgentSpec {
        id: "dsh-desktop",
        name: "DSH Desktop",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_dsh_desktop,
    },
    AgentSpec {
        id: "ds-bot",
        name: "DS Bot",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_ds_bot,
    },
    AgentSpec {
        id: "omp",
        name: "omp",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_omp,
    },
    AgentSpec {
        id: "omo",
        name: "OmO",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_omo,
    },
    AgentSpec {
        id: "mu",
        name: "mu",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_mu,
    },
    AgentSpec {
        id: "feynman",
        name: "Feynman",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_feynman,
    },
    AgentSpec {
        id: "goose",
        name: "Goose",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_goose,
    },
    AgentSpec {
        id: "crush",
        name: "Crush",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_crush,
    },
    AgentSpec {
        id: "alma",
        name: "Alma",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_alma,
    },
    AgentSpec {
        id: "cindy",
        name: "Cindy",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_cindy,
    },
    AgentSpec {
        id: "craft-agents",
        name: "Craft Agents",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_shared_only,
    },
    AgentSpec {
        id: "tuanjie-cowork",
        name: "Tuanjie Cowork",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_shared_only,
    },
    AgentSpec {
        id: "openbot",
        name: "OpenBot",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_shared_only,
    },
    AgentSpec {
        id: "dim",
        name: "Dim",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_shared_only,
    },
    AgentSpec {
        id: "hermes",
        name: "Hermes Agent",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_hermes,
    },
    AgentSpec {
        id: "minimax-code",
        name: "MiniMax Code",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_minimax,
    },
    AgentSpec {
        id: "devin",
        name: "Devin",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_devin,
    },
    AgentSpec {
        id: "grok",
        name: "Grok Build",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_grok,
    },
    AgentSpec {
        id: "kigi",
        name: "Kigi",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_kigi,
    },
    AgentSpec {
        id: "grok-app",
        name: "Grok App",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_grok_app,
    },
    AgentSpec {
        id: "qoder",
        name: "Qoder",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_qoder,
    },
    AgentSpec {
        id: "qoder-cn",
        name: "Qoder CN",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_qoder_cn,
    },
    AgentSpec {
        id: "cline",
        name: "Cline",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_cline,
    },
    AgentSpec {
        id: "commandcode",
        name: "Command Code",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_commandcode,
    },
    AgentSpec {
        id: "workbuddy",
        name: "WorkBuddy",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_workbuddy,
    },
    AgentSpec {
        id: "workbuddy-ai",
        name: "WorkBuddy AI",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_workbuddy_ai,
    },
    AgentSpec {
        id: "codebuddy",
        name: "CodeBuddy",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_codebuddy,
    },
    AgentSpec {
        id: "hanako",
        name: "OpenHanako",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_hanako,
    },
    AgentSpec {
        id: "fx",
        name: "fx",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_fx,
    },
    AgentSpec {
        id: "prime-agent",
        name: "Prime Agent",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_prime_agent,
    },
    AgentSpec {
        id: "stepcode",
        name: "StepCode",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_stepcode,
    },
    AgentSpec {
        id: "jcode",
        name: "jcode",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_jcode,
    },
    AgentSpec {
        id: "vibe",
        name: "Mistral Vibe",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_vibe,
    },
    AgentSpec {
        id: "bub",
        name: "Bub",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_bub,
    },
    AgentSpec {
        id: "atomcode",
        name: "AtomCode",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_atomcode,
    },
    AgentSpec {
        id: "reasonix",
        name: "Reasonix Studio",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_reasonix,
    },
    AgentSpec {
        id: "paimon",
        name: "Paimon",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_paimon,
    },
    AgentSpec {
        id: "astrbot",
        name: "AstrBot",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_astrbot,
    },
    AgentSpec {
        id: "zed",
        name: "Zed",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_zed,
    },
    AgentSpec {
        id: "oi",
        name: "oi",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_oi,
    },
    AgentSpec {
        id: "kiro-cli",
        name: "Kiro CLI",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_kiro,
    },
    AgentSpec {
        id: "ante",
        name: "Ante",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_ante,
    },
    AgentSpec {
        id: "deeptutor",
        name: "DeepTutor",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_deeptutor,
    },
    AgentSpec {
        id: "juggler",
        name: "Juggler",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_juggler,
    },
    AgentSpec {
        id: "trae-cn",
        name: "TRAE CN",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_trae_cn,
    },
    AgentSpec {
        id: "liveagent",
        name: "LiveAgent",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_liveagent,
    },
    AgentSpec {
        id: "claude-science",
        name: "Claude Science",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_claude_science,
    },
    AgentSpec {
        id: "pi-desktop",
        name: "PI-Desktop",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_pi_desktop,
    },
    AgentSpec {
        id: "openclaw",
        name: "OpenClaw",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_openclaw,
    },
    AgentSpec {
        id: "openmausbot",
        name: "OpenMausBot",
        role: AgentRole::SkillOnly,
        cli_command: None,
        is_existing_builtin: false,
        resolve: resolve_openmausbot,
    },
];

struct ResolvedPaths {
    config_dir: Option<PathBuf>,
    skills_dirs: Vec<PathBuf>,
    mcp: Vec<(&'static str, PathBuf, McpConfigFormat)>,
    skills_also: Vec<String>,
    notes: Vec<String>,
}

impl ResolvedPaths {
    fn new() -> Self {
        Self {
            config_dir: None,
            skills_dirs: Vec::new(),
            mcp: Vec::new(),
            skills_also: Vec::new(),
            notes: Vec::new(),
        }
    }
}

/// Resolves all registered Agent/client locations in stable registry order.
///
/// This function performs only read-only metadata checks for directory and
/// MCP-file existence. MCP entries are intentionally source-scoped: if two
/// sources resolve to the same path, both entries remain visible (with their
/// own `agent_id` and `label`) so that discovery/adapters can merge or
/// deliberately display both sources without losing provenance.
pub fn resolve_agent_locations(ctx: &EcosystemContext) -> Vec<AgentLocations> {
    let home = context_home(ctx);
    AGENT_SPECS
        .iter()
        .map(|spec| resolve_one(spec, ctx, home.as_deref()))
        .collect()
}

/// Returns the normalized shared skills candidate when the context has a
/// valid absolute home. The path is returned even when it does not exist.
pub fn shared_skills_dir(ctx: &EcosystemContext) -> Option<PathBuf> {
    context_home(ctx).map(|home| normalize_path(&home.join(".agents").join("skills")))
}

/// Whether `agent_id` is a supported Agent that reads the shared skills root.
pub fn agent_reads_shared_skills(agent_id: &str) -> bool {
    SHARED_SKILLS_READERS.contains(&agent_id)
}

fn resolve_one(spec: &AgentSpec, ctx: &EcosystemContext, home: Option<&Path>) -> AgentLocations {
    let resolved = (spec.resolve)(ctx, home);

    let config_dir = resolved.config_dir.as_deref().map(display_path);
    let config_dir_exists = resolved
        .config_dir
        .as_deref()
        .is_some_and(|path| fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()));
    let skills_dirs = resolved
        .skills_dirs
        .into_iter()
        .map(|path| display_path(&path))
        .collect();
    let mcp_locations = resolved
        .mcp
        .into_iter()
        .map(|(label, path, format)| {
            let exists = fs::metadata(&path).is_ok_and(|metadata| metadata.is_file());
            KnownMcpLocation {
                agent_id: spec.id.to_owned(),
                label: label.to_owned(),
                path: display_path(&path),
                format,
                exists,
            }
        })
        .collect();

    let mut notes = resolved.notes;
    if home.is_none() {
        notes.push("上下文缺少有效的绝对 home；依赖主目录的候选未解析。".to_owned());
    }

    AgentLocations {
        id: spec.id.to_owned(),
        name: spec.name.to_owned(),
        role: spec.role,
        cli_command: spec.cli_command.map(str::to_owned),
        is_existing_builtin: spec.is_existing_builtin,
        config_dir,
        config_dir_exists,
        skills_dirs,
        mcp_locations,
        skills_also: resolved.skills_also,
        notes,
    }
}

fn resolve_codex(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "CODEX_HOME")
        .or_else(|| home.map(|home| normalize_path(&home.join(".codex"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Codex CLI 用户配置",
            normalize_path(&root.join("config.toml")),
            McpConfigFormat::CodexToml,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "CODEX_HOME 仅接受非空绝对路径，相对值按未设置处理；参考 readsShared 包含 codex。"
            .to_owned(),
    );
    resolved
}

fn resolve_claude(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let override_dir = absolute_variable(ctx, "CLAUDE_CONFIG_DIR");
    let root = override_dir
        .clone()
        .or_else(|| home.map(|home| normalize_path(&home.join(".claude"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.config_dir = Some(root.clone());
        if override_dir.is_some() {
            resolved.mcp.push((
                "Claude Code 用户配置",
                normalize_path(&root.join(".claude.json")),
                McpConfigFormat::JsonStandard,
            ));
        }
    }
    if override_dir.is_none()
        && let Some(home) = home
    {
        resolved.mcp.push((
            "Claude Code 用户配置",
            normalize_path(&home.join(".claude.json")),
            McpConfigFormat::JsonStandard,
        ));
    }
    resolved.notes.push(
        "设置有效的 CLAUDE_CONFIG_DIR 时 .claude.json 在该目录内，否则与 ~/.claude 并列在主目录；参考 readsShared 不含 claude。"
            .to_owned(),
    );
    resolved
}

fn resolve_gemini(_ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    if let Some(home) = home {
        let root = normalize_path(&home.join(".gemini"));
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Gemini CLI 用户设置",
            normalize_path(&root.join("settings.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    }
    resolved
        .notes
        .push("参考未定义 Gemini 配置根环境变量覆盖；参考 readsShared 包含 gemini。".to_owned());
    resolved
}

fn resolve_opencode(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "OPENCODE_CONFIG_DIR")
        .or_else(|| absolute_variable(ctx, "XDG_CONFIG_HOME").map(|dir| dir.join("opencode")))
        .or_else(|| home.map(|home| normalize_path(&home.join(".config").join("opencode"))));
    if let Some(root) = root {
        let root = normalize_path(&root);
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        let candidates = [
            root.join("opencode.jsonc"),
            root.join("opencode.json"),
            root.join("config.json"),
        ];
        let config_file = candidates
            .iter()
            .find(|path| fs::metadata(path).is_ok_and(|metadata| metadata.is_file()))
            .cloned()
            .unwrap_or_else(|| root.join("opencode.json"));
        resolved.mcp.push((
            "OpenCode 用户配置",
            normalize_path(&config_file),
            McpConfigFormat::OpenCodeJson,
        ));
        resolved.skills_also.push("claude".to_owned());
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "OPENCODE_CONFIG_DIR 覆盖整个配置目录，否则使用 XDG_CONFIG_HOME/opencode（Windows 参考同样回退 ~/.config/opencode）；相对覆盖值保守忽略。MCP 文件按 opencode.jsonc、opencode.json、config.json 首个存在的文件解析，否则默认 opencode.json。参考 readsShared 包含 opencode，并通过 skills_also 归因 Claude 的技能根。"
            .to_owned(),
    );
    resolved
}

fn resolve_cursor(_ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    if let Some(home) = home {
        let root = normalize_path(&home.join(".cursor"));
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Cursor 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "Cursor CLI（cursor-agent）与编辑器共用 ~/.cursor；参考未将 Cursor 列为 ~/.agents/skills 读取者。"
            .to_owned(),
    );
    resolved
}

fn resolve_copilot(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "COPILOT_HOME")
        .or_else(|| home.map(|home| normalize_path(&home.join(".copilot"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "GitHub Copilot CLI 用户 MCP 配置",
            normalize_path(&root.join("mcp-config.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "COPILOT_HOME 移动整个配置目录，相对值按未设置处理；参考未将 Copilot 列为 ~/.agents/skills 读取者。"
            .to_owned(),
    );
    resolved
}

fn resolve_qwen(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "QWEN_HOME")
        .or_else(|| home.map(|home| normalize_path(&home.join(".qwen"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Qwen Code 用户设置",
            normalize_path(&root.join("settings.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "QWEN_HOME 移动用户配置根；Qwen 的共享 skills 读取随版本/设置变化，参考 readsShared 不含 qwen，故不归属共享根。"
            .to_owned(),
    );
    resolved
}

fn resolve_kimi(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let new_default = home.map(|home| normalize_path(&home.join(".kimi-code")));
    let legacy_default = home.map(|home| normalize_path(&home.join(".kimi")));
    let (root, legacy) = if let Some(root) = absolute_variable(ctx, "KIMI_CODE_HOME") {
        (Some(root), false)
    } else if new_default
        .as_deref()
        .is_some_and(|path| fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()))
    {
        (new_default.clone(), false)
    } else if let Some(root) = absolute_variable(ctx, "KIMI_SHARE_DIR") {
        (Some(root), true)
    } else if legacy_default
        .as_deref()
        .is_some_and(|path| fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()))
    {
        (legacy_default.clone(), true)
    } else {
        (new_default, false)
    };

    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Kimi Code 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        if legacy {
            resolved.skills_dirs.clear();
            if let Some(home) = home {
                let legacy_skills =
                    normalize_path(&home.join(".config").join("agents").join("skills"));
                if fs::metadata(&legacy_skills).is_ok_and(|metadata| metadata.is_dir()) {
                    resolved.skills_dirs.push(legacy_skills);
                }
            }
        }
        resolved.config_dir = Some(root);
    }
    if legacy {
        resolved.notes.push(
            "按参考选择旧版 kimi-cli 根（KIMI_SHARE_DIR 或 ~/.kimi）；旧版优先读取已存在的 ~/.config/agents/skills，否则使用共享 ~/.agents/skills。跨 Agent 的直接归属由 skills_also 表达。"
                .to_owned(),
        );
    } else {
        resolved.notes.push(
            "按参考选择 Kimi Code 2.x 根（KIMI_CODE_HOME 或 ~/.kimi-code）；其自有 skills 与共享根 ~/.agents/skills 都读取。"
                .to_owned(),
        );
    }
    resolved.notes.push(
        "mcp.json 的 mcpServers 本地项为 command/args/env（JSON 标准形态）；远程 transport 字段的语义由后续适配器处理。"
            .to_owned(),
    );
    resolved
}

fn resolve_droid(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let base =
        absolute_variable(ctx, "FACTORY_HOME_OVERRIDE").or_else(|| home.map(Path::to_path_buf));
    if let Some(base) = base {
        let root = normalize_path(&base.join(".factory"));
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Factory Droid 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "FACTORY_HOME_OVERRIDE 在参考中先作为 home，再拼接 .factory；相对值按未设置处理。参考 readsShared 包含 droid。"
            .to_owned(),
    );
    resolved
}

fn resolve_zcode(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let zcode_home = zcode_home(ctx, home);
    if let Some(base) = zcode_home {
        let root = normalize_path(&base.join(".zcode"));
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "ZCode CLI 用户配置",
            normalize_path(&root.join("cli").join("config.json")),
            McpConfigFormat::ZCodeJson,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "ZCode 沿用 1.0 的 GUI 检测，本目录不新增 CLI 检测。Windows 上仅当 HOME 为非空绝对路径且上下文 home 与 USERPROFILE 相同才使用 HOME；参考指出数据存储路径设置不移动 skills、AGENTS.md 或 cli/config.json，MCP 文件结构为 mcp.servers。参考 readsShared 包含 zcode。"
            .to_owned(),
    );
    resolved
}

fn resolve_dsh(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "DSH_HOME")
        .or_else(|| home.map(|home| normalize_path(&home.join(".dsh"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "只清点 skills；不枚举或读取 profiles/patch YAML（可能含凭据），因此 MCP 位置列表为空。不新增版本检测，也不读取 DSH Desktop 的迁移状态文件。参考 readsShared 包含 dsh。"
            .to_owned(),
    );
    resolved
}

fn resolve_claude_desktop(ctx: &EcosystemContext, _home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    if let Some(app_data) = absolute_variable(ctx, "APPDATA") {
        let root = normalize_path(&app_data.join("Claude"));
        resolved.mcp.push((
            "Claude Desktop 用户 MCP 配置",
            normalize_path(&root.join("claude_desktop_config.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    } else {
        resolved
            .notes
            .push("未设置绝对 APPDATA；不猜测 Claude Desktop 的 MCP 路径。".to_owned());
    }
    resolved
        .notes
        .push("额外的既有用户级 MCP 客户端，不是新增 Agent CLI；仅列 MCP 位置元数据。".to_owned());
    resolved
}

fn resolve_vscode(ctx: &EcosystemContext, _home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    if let Some(app_data) = absolute_variable(ctx, "APPDATA") {
        let root = normalize_path(&app_data.join("Code").join("User"));
        resolved.mcp.push((
            "VS Code 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    } else {
        resolved
            .notes
            .push("未设置绝对 APPDATA；不猜测 VS Code 的 MCP 路径。".to_owned());
    }
    resolved
        .notes
        .push("额外的既有用户级 MCP 客户端，不是新增 Agent CLI；仅列 MCP 位置元数据。".to_owned());
    resolved
}

fn config_base(ctx: &EcosystemContext, home: Option<&Path>) -> Option<PathBuf> {
    absolute_variable(ctx, "XDG_CONFIG_HOME")
        .or_else(|| home.map(|home| normalize_path(&home.join(".config"))))
}

/// Resolves an explicitly home-relative override. A leading `~`/`~\` is
/// expanded against the injected home; other relative values are ignored.
fn home_variable(ctx: &EcosystemContext, home: Option<&Path>, name: &str) -> Option<PathBuf> {
    let raw = ctx.variables.get(name)?.trim();
    if raw.is_empty() {
        return None;
    }
    if raw == "~" {
        return home.map(Path::to_path_buf);
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return home.map(|home| normalize_path(&home.join(rest)));
    }
    absolute_value(raw)
}

fn first_existing_file(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates
        .iter()
        .find(|path| fs::metadata(path).is_ok_and(|metadata| metadata.is_file()))
        .or_else(|| candidates.first())
        .cloned()
}

fn push_open_config(
    resolved: &mut ResolvedPaths,
    root: PathBuf,
    label: &'static str,
    stem: &str,
    note: &'static str,
) {
    resolved
        .skills_dirs
        .push(normalize_path(&root.join("skills")));
    let candidates = [
        root.join([stem, ".jsonc"].concat()),
        root.join([stem, ".json"].concat()),
        root.join("config.json"),
    ];
    let chosen =
        first_existing_file(&candidates).unwrap_or_else(|| root.join([stem, ".json"].concat()));
    resolved.mcp.push((
        label,
        normalize_path(&chosen),
        McpConfigFormat::OpenCodeJson,
    ));
    resolved.config_dir = Some(root);
    resolved.notes.push(note.to_owned());
}

fn resolve_antigravity(_ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    if let Some(home) = home {
        let root = normalize_path(&home.join(".gemini").join("config"));
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Antigravity MCP 配置",
            normalize_path(&root.join("mcp_config.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "agy 与 Antigravity 共用 ~/.gemini/config/{skills,mcp_config.json}；仅较新版本还读取共享 ~/.agents/skills，版本未知时不作共享归属。"
            .to_owned(),
    );
    resolved
}

fn resolve_deveco(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "DEVECO_CONFIG_DIR")
        .or_else(|| config_base(ctx, home).map(|base| base.join("deveco")));
    if let Some(root) = root {
        resolved.skills_also.push("claude".to_owned());
        push_open_config(
            &mut resolved,
            normalize_path(&root),
            "DevEco Code MCP 配置",
            "deveco",
            "DevEco Code 沿用 OpenCode 配置形状并读取 Claude 的技能根；DEVECO_CONFIG_DIR 仅接受绝对路径，否则使用 XDG_CONFIG_HOME/deveco 或 ~/.config/deveco。",
        );
    }
    resolved
}

fn resolve_mimocode(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "MIMOCODE_HOME")
        .map(|root| root.join("config"))
        .or_else(|| config_base(ctx, home).map(|base| base.join("mimocode")));
    if let Some(root) = root {
        push_open_config(
            &mut resolved,
            normalize_path(&root),
            "MiMo Code MCP 配置",
            "mimocode",
            "MIMOCODE_HOME 指向数据根，配置位于其 config 子目录；否则使用 XDG_CONFIG_HOME/mimocode 或 ~/.config/mimocode。MiMo Code 不读取共享技能根。",
        );
    }
    resolved
}

fn resolve_pi(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = home_variable(ctx, home, "PI_CODING_AGENT_DIR")
        .or_else(|| home.map(|home| normalize_path(&home.join(".pi").join("agent"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Pi 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.mcp.push((
            "Pi MCP 扩展配置（旧版/扩展）",
            normalize_path(&root.join("mcp-adapter.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "PI_CODING_AGENT_DIR 覆盖 Agent 目录（支持 ~ 展开）；否则 ~/.pi/agent。内置 mcp.json 与扩展 mcp-adapter.json 作为只读候选列出；较新 Pi 版本额外读取共享技能根，版本未知时不作静态归属。"
            .to_owned(),
    );
    resolved
}

fn resolve_dsh_desktop(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "APPDATA")
        .or_else(|| home.map(|home| normalize_path(&home.join("AppData").join("Roaming"))))
        .map(|base| normalize_path(&base.join("dsh-desktop").join("harness")));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "DSH Desktop 使用 %APPDATA%/dsh-desktop/harness 作为数据目录；与 DSH 一样不枚举 profiles/patch YAML（可能含凭据），因此不猜测 MCP 文件。"
            .to_owned(),
    );
    resolved
}

fn resolve_ds_bot(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "DS_BOT_HOME")
        .or_else(|| home.map(|home| normalize_path(&home.join(".ds-bot"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "DS_BOT_HOME 优先，否则 ~/.ds-bot；参考还可能通过 DS Bot 的 locations.json 接管的动态数据目录，本目录不读取该状态文件，也不枚举 DSH patch YAML。"
            .to_owned(),
    );
    resolved
}

fn resolve_omp(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    if let Some(home) = home {
        let base = ctx
            .variables
            .get("PI_CONFIG_DIR")
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .map(|value| normalize_path(&home.join(value)))
            .unwrap_or_else(|| normalize_path(&home.join(".omp")));
        let profile = ["OMP_PROFILE", "PI_PROFILE"].iter().find_map(|name| {
            ctx.variables
                .get(*name)
                .map(|value| value.trim())
                .filter(|value| {
                    !value.is_empty()
                        && *value != "default"
                        && Path::new(value).components().count() == 1
                        && !matches!(*value, "." | "..")
                })
        });
        let root = if let Some(profile) = profile {
            normalize_path(&base.join("profiles").join(profile).join("agent"))
        } else {
            home_variable(ctx, Some(home), "PI_CODING_AGENT_DIR")
                .map(|path| normalize_path(&path))
                .unwrap_or_else(|| normalize_path(&base.join("agent")))
        };
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "omp 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "优先 PI_CONFIG_DIR 下的 profiles/<OMP_PROFILE 或 PI_PROFILE>/agent；未选非默认 profile 时使用 PI_CODING_AGENT_DIR 或 <base>/agent。omp 较新版本额外读取共享技能根，版本未知时不作静态归属。"
            .to_owned(),
    );
    resolved
}

fn resolve_omo(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "OMO_CODING_AGENT_DIR")
        .or_else(|| absolute_variable(ctx, "SENPI_CODING_AGENT_DIR"))
        .or_else(|| home.map(|home| normalize_path(&home.join(".omo").join("agent"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "OmO 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "OMO_CODING_AGENT_DIR 或 SENPI_CODING_AGENT_DIR（绝对路径）优先，否则 ~/.omo/agent；不跟随 PI_CODING_AGENT_DIR。"
            .to_owned(),
    );
    resolved
}

fn resolve_mu(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let explicit = [
        "MU_AGENT_DIR",
        "KYRN_AGENT_DIR",
        "MU_CODING_AGENT_DIR",
        "KYRN_CODING_AGENT_DIR",
    ]
    .iter()
    .find_map(|name| home_variable(ctx, home, name));
    let root = explicit.or_else(|| {
        home.map(|home| {
            if !home.join(".mu").exists() && home.join(".kyrn").exists() {
                normalize_path(&home.join(".kyrn").join("agent"))
            } else {
                normalize_path(&home.join(".mu").join("agent"))
            }
        })
    });
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "mu 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "显式覆盖顺序为 MU_AGENT_DIR、KYRN_AGENT_DIR、MU_CODING_AGENT_DIR、KYRN_CODING_AGENT_DIR；否则 ~/.mu/agent 优先于已存在的旧版 ~/.kyrn/agent。"
            .to_owned(),
    );
    resolved
}

fn resolve_feynman(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = home_variable(ctx, home, "FEYNMAN_HOME")
        .map(|base| normalize_path(&base.join(".feynman").join("agent")))
        .or_else(|| home.map(|home| normalize_path(&home.join(".feynman").join("agent"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Feynman 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "FEYNMAN_HOME 是 .feynman 的父目录，Agent 目录固定为 <FEYNMAN_HOME>/.feynman/agent；未设置时为 ~/.feynman/agent。"
            .to_owned(),
    );
    resolved
}

fn resolve_goose(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let fallback =
        config_base(ctx, home).map(|base| normalize_path(&base.join("goose").join("config.yaml")));
    let path = absolute_variable(ctx, "APPDATA")
        .map(|base| {
            normalize_path(
                &base
                    .join("Block")
                    .join("goose")
                    .join("config")
                    .join("config.yaml"),
            )
        })
        .or(fallback);
    if let Some(path) = path {
        resolved.config_dir = path.parent().map(Path::to_path_buf);
        resolved.mcp.push((
            "Goose 用户 MCP 配置（YAML，仅登记）",
            path,
            McpConfigFormat::Unsupported,
        ));
    }
    resolved.notes.push(
        "Goose 直接读取共享 ~/.agents/skills。Windows 上 APPDATA 非空时 MCP 配置位于 %APPDATA%/Block/goose/config/config.yaml，否则使用 XDG_CONFIG_HOME 或 ~/.config 下的 goose/config.yaml；YAML 未自动解析。"
            .to_owned(),
    );
    resolved
}

fn resolve_crush(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "LOCALAPPDATA")
        .map(|base| normalize_path(&base.join("crush")))
        .or_else(|| config_base(ctx, home).map(|base| normalize_path(&base.join("crush"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Crush 用户 MCP 配置",
            normalize_path(&root.join("crush.json")),
            McpConfigFormat::CrushJson,
        ));
        resolved.skills_also.push("claude".to_owned());
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "Windows 上 Crush 的 MCP/skills 位于 %LOCALAPPDATA%/crush（LOCALAPPDATA 缺失时回退 XDG_CONFIG_HOME 或 ~/.config 下的 crush）；它读取共享技能与 Claude 的技能根。"
            .to_owned(),
    );
    resolved
}

fn resolve_alma(_ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    if let Some(home) = home {
        let root = normalize_path(&home.join(".config").join("alma"));
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Alma 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.skills_also.push("claude".to_owned());
        resolved.skills_also.push("codex".to_owned());
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "Alma 的 MCP 与个人技能固定位于 ~/.config/alma；它还读取共享技能及 Claude/Codex 的技能根，跨读通过 skills_also 归因。"
            .to_owned(),
    );
    resolved
}

fn resolve_cindy(_ctx: &EcosystemContext, _home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    resolved.notes.push(
        "Cindy 直接读取共享 ~/.agents/skills；其自有 MCP 位于动态选定的 Cindy/CindyGlobal 数据目录下 codex-home/config.toml，本目录不猜测该动态目录。"
            .to_owned(),
    );
    resolved
}

fn resolve_shared_only(_ctx: &EcosystemContext, _home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    resolved.notes.push(
        "参考只为该 Agent 定义共享 ~/.agents/skills，没有独立的用户级目录或自动 MCP 文件；共享根由清点器单独扫描并归因。"
            .to_owned(),
    );
    resolved
}

fn resolve_hermes(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = home_variable(ctx, home, "HERMES_HOME")
        .map(|path| normalize_path(&path))
        .or_else(|| {
            absolute_variable(ctx, "LOCALAPPDATA")
                .map(|base| normalize_path(&base.join("hermes")))
                .or_else(|| {
                    home.map(|home| {
                        normalize_path(&home.join("AppData").join("Local").join("hermes"))
                    })
                })
        });
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Hermes Agent 用户 MCP 配置（YAML，仅登记）",
            normalize_path(&root.join("config.yaml")),
            McpConfigFormat::Unsupported,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "HERMES_HOME 优先，否则 %LOCALAPPDATA%/hermes；参考会跟随 active_profile 指向的实际 profile 目录，本目录不读取该状态文件。YAML MCP 仅登记位置，不自动解析。"
            .to_owned(),
    );
    resolved
}

fn resolve_minimax(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "MINIMAX_DATA_DIR")
        .or_else(|| absolute_variable(ctx, "MAVIS_DATA_DIR"))
        .or_else(|| home.map(|home| normalize_path(&home.join(".minimax"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "MiniMax Code 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "MINIMAX_DATA_DIR 或旧名 MAVIS_DATA_DIR 优先，否则 ~/.minimax；不读取桌面应用配置来推断迁移后的动态目录。"
            .to_owned(),
    );
    resolved
}

fn resolve_devin(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "APPDATA")
        .map(|base| normalize_path(&base.join("devin")))
        .or_else(|| config_base(ctx, home).map(|base| normalize_path(&base.join("devin"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Devin 用户 MCP 配置",
            normalize_path(&root.join("mcp_config.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "Windows 上 APPDATA 非空时使用 %APPDATA%/devin，否则使用 XDG_CONFIG_HOME/devin 或 ~/.config/devin。"
            .to_owned(),
    );
    resolved
}

fn resolve_grok(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = home_variable(ctx, home, "GROK_HOME")
        .or_else(|| home.map(|home| normalize_path(&home.join(".grok"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Grok Build 用户 MCP 配置",
            normalize_path(&root.join("config.toml")),
            McpConfigFormat::GrokToml,
        ));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "GROK_HOME 优先，否则 ~/.grok；MCP 配置为 config.toml 的 [mcp_servers.<name>] 表。"
            .to_owned(),
    );
    resolved
}

fn resolve_kigi(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = home_variable(ctx, home, "KIGI_SHARE_DIR")
        .or_else(|| home.map(|home| normalize_path(&home.join(".kigi"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Kigi 用户 MCP 配置",
            normalize_path(&root.join("config.toml")),
            McpConfigFormat::GrokToml,
        ));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "KIGI_SHARE_DIR 优先，否则 ~/.kigi；与 Grok Build 共用 [mcp_servers.<name>] 形状且读取共享技能根。"
            .to_owned(),
    );
    resolved
}

fn resolve_grok_app(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let data_root = home_variable(ctx, home, "GROK_APP_HOME").or_else(|| {
        let app_data = absolute_variable(ctx, "APPDATA")
            .or_else(|| home.map(|home| normalize_path(&home.join("AppData").join("Roaming"))))?;
        let candidates = [
            app_data.join("grokapp").join("grok-app").join("data"),
            app_data.join("grokapp").join("grok-app"),
            app_data.join("grok-app"),
        ];
        Some(
            candidates
                .iter()
                .find(|path| fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()))
                .cloned()
                .unwrap_or_else(|| candidates[0].clone()),
        )
    });
    if let Some(root) = data_root {
        let agent_home = normalize_path(&root.join("agent-home"));
        resolved
            .skills_dirs
            .push(normalize_path(&agent_home.join("skills")));
        resolved.mcp.push((
            "Grok App 用户 MCP 配置",
            normalize_path(&agent_home.join("config.toml")),
            McpConfigFormat::GrokToml,
        ));
        resolved.config_dir = Some(agent_home);
    }
    resolved.notes.push(
        "GROK_APP_HOME 优先；否则 Windows 上依次选用 APPDATA 下已存在的 grokapp/grok-app/data、grokapp/grok-app、grok-app，均不存在取第一项。Skills 与 MCP 在数据根下的 agent-home 中。"
            .to_owned(),
    );
    resolved
}

fn resolve_qoder_site(
    ctx: &EcosystemContext,
    home: Option<&Path>,
    env_name: &str,
    directory: &str,
    label: &'static str,
) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, env_name)
        .or_else(|| home.map(|home| normalize_path(&home.join(directory))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            label,
            normalize_path(&root.join("settings.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "配置根由专用环境变量覆盖，否则使用主目录下的独立目录；Qoder 与 Qoder CN 互不共享目录。"
            .to_owned(),
    );
    resolved
}

fn resolve_qoder(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    resolve_qoder_site(
        ctx,
        home,
        "QODER_CONFIG_DIR",
        ".qoder",
        "Qoder 用户 MCP 配置",
    )
}

fn resolve_qoder_cn(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    resolve_qoder_site(
        ctx,
        home,
        "QODERCN_CONFIG_DIR",
        ".qoder-cn",
        "Qoder CN 用户 MCP 配置",
    )
}

fn resolve_cline(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = home_variable(ctx, home, "CLINE_DIR")
        .map(|path| normalize_path(&path))
        .or_else(|| home.map(|home| normalize_path(&home.join(".cline"))));
    if let Some(root) = root {
        let data = home_variable(ctx, home, "CLINE_DATA_DIR")
            .map(|path| normalize_path(&path))
            .unwrap_or_else(|| normalize_path(&root.join("data")));
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        let mcp = absolute_variable(ctx, "CLINE_MCP_SETTINGS_PATH").unwrap_or_else(|| {
            normalize_path(&data.join("settings").join("cline_mcp_settings.json"))
        });
        resolved
            .mcp
            .push(("Cline CLI 用户 MCP 配置", mcp, McpConfigFormat::ClineJson));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "CLINE_DIR 或 ~/.cline 为 Agent 根，CLINE_DATA_DIR 或 <根>/data 为数据目录；CLINE_MCP_SETTINGS_PATH 显式覆盖 MCP 文件，否则为 <data>/settings/cline_mcp_settings.json。"
            .to_owned(),
    );
    resolved
}

fn resolve_commandcode(_ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    if let Some(home) = home {
        let root = normalize_path(&home.join(".commandcode"));
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Command Code 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "Command Code 的用户配置固定位于 ~/.commandcode，并读取共享 ~/.agents/skills。".to_owned(),
    );
    resolved
}

fn resolve_workbuddy(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = home_variable(ctx, home, "WORKBUDDY_CONFIG_DIR")
        .or_else(|| home.map(|home| normalize_path(&home.join(".workbuddy"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "WorkBuddy 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "WORKBUDDY_CONFIG_DIR 覆盖此目录，否则 ~/.workbuddy；WorkBuddy 自身还要求服务器通过应用内信任确认，VibeCheck 仅做静态检查。"
            .to_owned(),
    );
    resolved
}

fn resolve_workbuddy_ai(_ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    if let Some(home) = home {
        let root = normalize_path(&home.join(".workbuddy-ai"));
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "WorkBuddy AI 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    }
    resolved
        .notes
        .push("WorkBuddy AI 固定使用 ~/.workbuddy-ai，不跟随 WORKBUDDY_CONFIG_DIR。".to_owned());
    resolved
}

fn resolve_codebuddy(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let override_dir = home_variable(ctx, home, "CODEBUDDY_CONFIG_DIR");
    let root = override_dir
        .clone()
        .or_else(|| home.map(|home| normalize_path(&home.join(".codebuddy"))));
    if let Some(root) = root {
        let base = override_dir.unwrap_or_else(|| home.expect("root requires home").to_path_buf());
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        let candidates = [
            normalize_path(&root.join(".mcp.json")),
            normalize_path(&root.join("mcp.json")),
            normalize_path(&base.join(".codebuddy.json")),
        ];
        if let Some(chosen) = first_existing_file(&candidates) {
            resolved.mcp.push((
                "CodeBuddy 用户 MCP 配置",
                chosen,
                McpConfigFormat::JsonStandard,
            ));
        }
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "CODEBUDDY_CONFIG_DIR 或 ~/.codebuddy 为 Agent 根；MCP 依次取存在的 <根>/.mcp.json、<根>/mcp.json、<base>/.codebuddy.json，均不存在默认第一项。"
            .to_owned(),
    );
    resolved
}

fn resolve_hanako(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = home_variable(ctx, home, "HANA_HOME")
        .or_else(|| home.map(|home| normalize_path(&home.join(".hanako"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "HANA_HOME 或 ~/.hanako；参考未为 OpenHanako 定义用户级 MCP 文件，不把其它 Agent 的配置当作它的 MCP。"
            .to_owned(),
    );
    resolved
}

fn resolve_fx(_ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    if let Some(home) = home {
        let root = normalize_path(&home.join(".fx"));
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "fx 用户 MCP 配置（版本相关）",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::FxJson,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "fx 固定使用 ~/.fx 并读取共享技能；参考只在 fx 版本至少 0.0.15 时管理 mcp.json，版本未知时仍将现有文件列为只读候选。"
            .to_owned(),
    );
    resolved
}

fn resolve_prime_agent(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = home_variable(ctx, home, "PRIME_AGENT_CODING_AGENT_DIR")
        .or_else(|| home.map(|home| normalize_path(&home.join(".prime").join("agent"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "PRIME_AGENT_CODING_AGENT_DIR 或 ~/.prime/agent，并读取共享技能根；参考没有为 Prime Agent 定义 MCP 位置。"
            .to_owned(),
    );
    resolved
}

fn resolve_stepcode(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let agent_dir = absolute_variable(ctx, "STEP_CODING_AGENT_DIR").or_else(|| {
        let home = home?;
        let config_name = ctx
            .variables
            .get("STEPCODE_CONFIG_DIR")
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .unwrap_or(".stepcode");
        Some(normalize_path(&home.join(config_name).join("agent")))
    });
    if let Some(agent_dir) = agent_dir {
        let root = normalize_path(&agent_dir);
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "STEP_CODING_AGENT_DIR 的绝对路径直接作为 agent 目录；否则 <home>/<STEPCODE_CONFIG_DIR 或 .stepcode>/agent。参考未为 StepCode 定义自动 MCP 文件。"
            .to_owned(),
    );
    resolved
}

fn resolve_jcode(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = home_variable(ctx, home, "JCODE_HOME")
        .or_else(|| home.map(|home| normalize_path(&home.join(".jcode"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "JCODE_HOME 或 ~/.jcode；参考未为它定义自动 MCP 文件。设置 JCODE_HOME 后它改用 external 而不再读取 ~/.agents/skills，因此不作共享归属。"
            .to_owned(),
    );
    resolved
}

fn resolve_vibe(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = home_variable(ctx, home, "VIBE_HOME")
        .or_else(|| home.map(|home| normalize_path(&home.join(".vibe"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Mistral Vibe MCP 配置（TOML 数组，仅登记）",
            normalize_path(&root.join("config.toml")),
            McpConfigFormat::Unsupported,
        ));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "VIBE_HOME 或 ~/.vibe；MCP 使用 config.toml 的 [[mcp_servers]] 数组形状，参考本身不自动管理，本目录只登记位置并明确不自动解析。"
            .to_owned(),
    );
    resolved
}

fn resolve_bub(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = home_variable(ctx, home, "BUB_HOME")
        .or_else(|| home.map(|home| normalize_path(&home.join(".bub"))));
    if let Some(root) = root {
        resolved.mcp.push((
            "Bub 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "BUB_HOME 或 ~/.bub；Bub 只读取共享 ~/.agents/skills（没有独立 skills 根），MCP 是自身目录下 mcp.json。"
            .to_owned(),
    );
    resolved
}

fn resolve_atomcode(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = home_variable(ctx, home, "ATOMCODE_HOME")
        .or_else(|| home.map(|home| normalize_path(&home.join(".atomcode"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "AtomCode 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "ATOMCODE_HOME 或 ~/.atomcode；参考未将其列入共享技能读者，mcp.json 使用 mcpServers 形状。"
            .to_owned(),
    );
    resolved
}

fn resolve_reasonix(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "REASONIX_HOME")
        .or_else(|| {
            absolute_variable(ctx, "APPDATA").map(|base| normalize_path(&base.join("reasonix")))
        })
        .or_else(|| home.map(|home| normalize_path(&home.join(".reasonix"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "REASONIX_HOME（绝对路径）优先，其次 Windows %APPDATA%/reasonix，否则 ~/.reasonix；参考未为它定义自动 MCP 文件，且设 REASONIX_HOME 后不再读取共享技能。"
            .to_owned(),
    );
    resolved
}

fn resolve_paimon(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "PAIMON_CONFIG_HOME")
        .or_else(|| home.map(|home| normalize_path(&home.join(".config").join("paimon"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "PAIMON_CONFIG_HOME（绝对路径）或 ~/.config/paimon，并读取共享技能；参考未为它定义自动 MCP 文件。"
            .to_owned(),
    );
    resolved
}

fn resolve_astrbot(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    if let Some(home) = home {
        let root = absolute_variable(ctx, "ASTRBOT_ROOT").unwrap_or_else(|| {
            let legacy = normalize_path(&home.join(".astrbot"));
            if legacy.join("data").join("cmd_config.json").is_file() {
                legacy
            } else if legacy.is_file() {
                normalize_path(home)
            } else {
                legacy
            }
        });
        let data = normalize_path(&root.join("data"));
        resolved
            .skills_dirs
            .push(normalize_path(&data.join("skills")));
        resolved.config_dir = Some(data);
    }
    resolved.notes.push(
        "ASTRBOT_ROOT 或探测到的 ~/.astrbot 为应用根，技能目录是其 data/skills；参考未为它定义自动 MCP 文件。仅采用固定候选，不递归搜索其它安装目录。"
            .to_owned(),
    );
    resolved
}

fn resolve_zed(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "MAGPIE_ZED_CONFIG_DIR").or_else(|| {
        #[cfg(windows)]
        {
            absolute_variable(ctx, "APPDATA")
                .or_else(|| home.map(|home| normalize_path(&home.join("AppData").join("Roaming"))))
                .map(|base| normalize_path(&base.join("Zed")))
        }
        #[cfg(not(windows))]
        {
            config_base(ctx, home).map(|base| normalize_path(&base.join("zed")))
        }
    });
    if let Some(root) = root {
        resolved.mcp.push((
            "Zed 用户 MCP 配置",
            normalize_path(&root.join("settings.json")),
            McpConfigFormat::ZedJson,
        ));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "Zed 直接读取共享 ~/.agents/skills，没有独立 skills 根；MCP 在设置文件的 context_servers 中。Windows 使用 %APPDATA%/Zed/settings.json，也遵循参考的 MAGPIE_ZED_CONFIG_DIR 路径覆盖。"
            .to_owned(),
    );
    resolved
}

fn resolve_oi(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = config_base(ctx, home).map(|base| normalize_path(&base.join("oi")));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "oi 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::OiJson,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "XDG_CONFIG_HOME/oi 或 ~/.config/oi（Windows 同样在 home 下）；oi 读取共享技能与自有技能根，并支持对象型环境变量引用。"
            .to_owned(),
    );
    resolved
}

fn resolve_kiro(_ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    if let Some(home) = home {
        let root = normalize_path(&home.join(".kiro"));
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Kiro 用户 MCP 配置",
            normalize_path(&root.join("settings").join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "Kiro CLI/IDE 共用 ~/.kiro；skills 与 settings/mcp.json 为参考固定位置，不将其列为共享技能读者。"
            .to_owned(),
    );
    resolved
}

fn resolve_ante(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = home_variable(ctx, home, "ANTE_HOME")
        .or_else(|| home.map(|home| normalize_path(&home.join(".ante"))));
    if let Some(root) = root {
        resolved.mcp.push((
            "Ante 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "ANTE_HOME 或 ~/.ante；参考没有给 Ante 定义独立技能根或共享技能归属，只从 mcp.json 读取 MCP。"
            .to_owned(),
    );
    resolved
}

fn resolve_deeptutor(_ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    #[cfg(windows)]
    let base = absolute_variable(_ctx, "LOCALAPPDATA")
        .or_else(|| home.map(|home| normalize_path(&home.join("AppData").join("Local"))));
    #[cfg(not(windows))]
    let base: Option<PathBuf> = None;
    if let Some(root) =
        base.map(|base| normalize_path(&base.join("Open DeepTutor").join("workspace")))
    {
        resolved.mcp.push((
            "DeepTutor 用户 MCP 配置",
            normalize_path(
                &root
                    .join("data")
                    .join("user")
                    .join("settings")
                    .join("mcp.json"),
            ),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "Windows 上 Open DeepTutor 的运行根位于 %LOCALAPPDATA%/Open DeepTutor/workspace，MCP 在 data/user/settings/mcp.json；参考未定义其技能目录。"
            .to_owned(),
    );
    resolved
}

fn resolve_juggler(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = home_variable(ctx, home, "JUGGLER_CONFIG_DIR")
        .or_else(|| home.map(|home| normalize_path(&home.join(".juggler"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Juggler 用户 MCP 配置",
            normalize_path(&root.join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "Windows 上 JUGGLER_CONFIG_DIR 或 ~/.juggler；参考未把 Juggler 列入静态共享技能读者，且其链接扫描行为与普通目录不同。"
            .to_owned(),
    );
    resolved
}

fn resolve_trae_cn(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    if let Some(home) = home {
        let roaming = absolute_variable(ctx, "APPDATA")
            .unwrap_or_else(|| normalize_path(&home.join("AppData").join("Roaming")));
        let user_data = normalize_path(&roaming.join("Trae CN"));
        resolved.mcp.push((
            "TRAE CN 用户 MCP 配置",
            normalize_path(&user_data.join("User").join("mcp.json")),
            McpConfigFormat::JsonStandard,
        ));
        resolved
            .skills_dirs
            .push(normalize_path(&home.join(".trae-cn").join("skills")));
        resolved.config_dir = Some(user_data);
    }
    resolved.notes.push(
        "TRAE CN 的 MCP 位于 %APPDATA%/Trae CN/User/mcp.json（JSONC），技能位于 ~/.trae-cn/skills；MCP 与技能目录来源不同。"
            .to_owned(),
    );
    resolved
}

fn resolve_liveagent(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "LIVEAGENT_HOME")
        .or_else(|| absolute_variable(ctx, "K_BRAIN_HOME"))
        .map(|path| normalize_path(&path))
        .or_else(|| home.map(|home| normalize_path(&home.join(".liveagent"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "LiveAgent 用户 MCP 配置",
            normalize_path(&root.join("config.json.live-mcp.json")),
            McpConfigFormat::LiveAgentJson,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "LIVEAGENT_HOME 或 K_BRAIN_HOME（绝对路径）优先，否则 ~/.liveagent；不读取 data-dir.json 指向的动态位置。MCP 是 config.json 旁的 live-mcp.json 文件。"
            .to_owned(),
    );
    resolved
}

fn resolve_claude_science(_ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    if let Some(home) = home {
        let root = normalize_path(&home.join(".claude-science"));
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.mcp.push((
            "Claude Science 本地 MCP 配置（动态路径，仅登记默认位置）",
            normalize_path(&root.join("mcp").join("local-mcp.json")),
            McpConfigFormat::Unsupported,
        ));
        resolved.config_dir = Some(root);
    }
    resolved.notes.push(
        "只列出 ~/.claude-science 的默认 skills 与 mcp/local-mcp.json；参考还会读取 config.toml、active-org.json 推导组织目录与 local_mcp_root，本目录不读取这些状态文件，也未启用其数组格式解析。"
            .to_owned(),
    );
    resolved
}

fn resolve_pi_desktop(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = home_variable(ctx, home, "PI_DESKTOP_AGENTS_DIR")
        .or_else(|| home.map(|home| normalize_path(&home.join(".agents"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("skills")));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "PI_DESKTOP_AGENTS_DIR 或默认 ~/.agents；默认时技能根正是共享 ~/.agents/skills。另外其 servers 是“每服务器一个 JSON 文件”的目录，不是单文件 MCP 配置，本目录只登记技能，未把目录伪装成文件候选。"
            .to_owned(),
    );
    resolved
}

fn resolve_openclaw(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let path = absolute_variable(ctx, "OPENCLAW_CONFIG_PATH").or_else(|| {
        if let Some(state) = absolute_variable(ctx, "OPENCLAW_STATE_DIR") {
            return Some(normalize_path(&state.join("openclaw.json")));
        }
        let base =
            home_variable(ctx, home, "OPENCLAW_HOME").or_else(|| home.map(Path::to_path_buf))?;
        let dir = match ctx
            .variables
            .get("OPENCLAW_PROFILE")
            .map(|value| value.trim())
            .filter(|value| !value.is_empty() && *value != "default")
        {
            Some(profile)
                if Path::new(profile).components().count() == 1
                    && !matches!(profile, "." | "..") =>
            {
                normalize_path(&base.join([".openclaw-", profile].concat()))
            }
            _ => normalize_path(&base.join(".openclaw")),
        };
        Some(normalize_path(&dir.join("openclaw.json")))
    });
    if let Some(path) = path {
        resolved.config_dir = path.parent().map(Path::to_path_buf);
        resolved.mcp.push((
            "OpenClaw 用户 MCP 配置",
            path,
            McpConfigFormat::OpenClawJson,
        ));
    }
    resolved.notes.push(
        "路径优先级 OPENCLAW_CONFIG_PATH（绝对） > OPENCLAW_STATE_DIR/openclaw.json > OPENCLAW_HOME 或主目录下的 .openclaw[-profile]/openclaw.json；参考未为 OpenClaw 定义独立技能目录。"
            .to_owned(),
    );
    resolved
}

fn resolve_openmausbot(ctx: &EcosystemContext, home: Option<&Path>) -> ResolvedPaths {
    let mut resolved = ResolvedPaths::new();
    let root = absolute_variable(ctx, "OMB_DATA_DIR")
        .or_else(|| home.map(|home| normalize_path(&home.join(".openmausbot"))));
    if let Some(root) = root {
        resolved
            .skills_dirs
            .push(normalize_path(&root.join("imported-skills")));
        resolved.config_dir = Some(normalize_path(&root));
    }
    resolved.notes.push(
        "OMB_DATA_DIR 或 ~/.openmausbot；参考中 OpenMausBot 从 imported-skills 索引读取复制型技能，本目录仅清点其中的 SKILL.md，不修改索引。无自动 MCP 文件位置。"
            .to_owned(),
    );
    resolved
}

fn zcode_home(ctx: &EcosystemContext, home: Option<&Path>) -> Option<PathBuf> {
    let home = home?;
    #[cfg(windows)]
    {
        if let Some(home_var) = absolute_variable(ctx, "HOME")
            && let Some(user_profile) = ctx
                .variables
                .get("USERPROFILE")
                .map(|value| value.trim())
                .filter(|value| !value.is_empty())
            && path_key(home) == path_key(Path::new(user_profile))
        {
            return Some(home_var);
        }
    }
    Some(home.to_path_buf())
}

fn preferred_home(variables: &BTreeMap<String, String>) -> Option<PathBuf> {
    #[cfg(windows)]
    const NAMES: [&str; 2] = ["USERPROFILE", "HOME"];
    #[cfg(not(windows))]
    const NAMES: [&str; 2] = ["HOME", "USERPROFILE"];

    NAMES
        .iter()
        .find_map(|name| variables.get(*name).and_then(|value| absolute_value(value)))
}

fn context_home(ctx: &EcosystemContext) -> Option<PathBuf> {
    let path = ctx.home.as_path();
    if path.as_os_str().is_empty() || !path.is_absolute() {
        return None;
    }
    Some(normalize_path(path))
}

fn absolute_variable(ctx: &EcosystemContext, name: &str) -> Option<PathBuf> {
    ctx.variables
        .get(name)
        .and_then(|value| absolute_value(value))
}

fn absolute_value(value: &str) -> Option<PathBuf> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let path = Path::new(value);
    if !path.is_absolute() {
        return None;
    }
    Some(normalize_path(path))
}

/// Lexically cleans separators, `.` and `..` without touching the filesystem.
///
/// All path-producing callers require absolute inputs. This is deliberately
/// not `canonicalize`: missing directories must still have stable candidates.
pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    let absolute = path.is_absolute();
    let mut output = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => output.push(prefix.as_os_str()),
            Component::RootDir => output.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if output.file_name().is_some() {
                    output.pop();
                } else if !absolute {
                    output.push(component.as_os_str());
                }
            }
            Component::Normal(part) => output.push(part),
        }
    }
    if output.as_os_str().is_empty() {
        output.push(".");
    }
    output
}

pub(crate) fn display_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub(crate) fn path_key(path: &Path) -> String {
    let normalized = normalize_path(path);
    let text = normalized.to_string_lossy().replace('/', "\\");
    #[cfg(windows)]
    {
        text.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        text
    }
}
