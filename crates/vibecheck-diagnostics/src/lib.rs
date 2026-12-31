//! Diagnostics support: safe process execution, executable-path resolution,
//! and read-only system, environment, coding-tool, and MCP checkers.

pub mod coding_tools;
pub mod custom_tools;
pub mod ecosystem;
pub mod environment;
pub mod mcp;
pub mod orchestrator;
pub mod process;
pub mod skills;
pub mod system;

pub use coding_tools::{
    CODING_TOOL_MAX_OUTPUT_CHARS, CODING_TOOL_TIMEOUT_MS, CODING_TOOL_VERSION_ARGS,
    CodingCliChecker, CodingCliTool, CodingGuiTool, EcosystemAgentChecker, ExtendedCodingAgent,
    GuiLocationProbe, GuiPathState, GuiProbeError, GuiToolChecker, SystemGuiLocationProbe,
    coding_cli_checkers, coding_cli_checkers_with, coding_gui_checkers, coding_gui_checkers_with,
    coding_tool_checkers, coding_tool_checkers_with, coding_tool_checkers_with_gui_probe,
    ecosystem_agent_checkers, ecosystem_agent_checkers_with,
};
pub use custom_tools::{
    CUSTOM_TOOL_PROBE_MAX_OUTPUT_CHARS, CUSTOM_TOOL_PROBE_TIMEOUT_MS, CustomToolArgumentsError,
    CustomToolArgumentsErrorKind, CustomToolProbeService, CustomToolVersionSource,
    ParsedCustomToolVersion, parse_custom_tool_version, tokenize_version_arguments,
};
pub use ecosystem::{
    AgentLocations, AgentRole, ECOSYSTEM_ENV_VARS, ECOSYSTEM_REFERENCE_COMMIT, EcosystemContext,
    KnownMcpLocation, McpConfigFormat, SHARED_SKILLS_READERS, agent_reads_shared_skills,
    resolve_agent_locations, shared_skills_dir,
};
pub use environment::{
    EnvironmentChecker, EnvironmentTool, HostEnvironment, MAX_PATH_HINT_DIRECTORIES,
    MAX_PATH_HINTS, SystemHostEnvironment, VERSION_CHECK_MAX_OUTPUT_CHARS,
    VERSION_CHECK_TIMEOUT_MS, auxiliary_checkers, auxiliary_checkers_with, development_checkers,
    development_checkers_with, environment_checkers, environment_checkers_with,
};
pub use mcp::{
    DEFAULT_MCP_CONFIG_MAX_BYTES, DiscoveredMcpLocation, McpAnalysisError, McpDiagnosticChecker,
    McpDiagnosticsService, McpDiagnosticsState, McpDiscoveryRoots, McpEnvironmentProbe,
    McpLocationSource, SystemEnvironmentProbe, analyze_known_file,
    analyze_known_file_with_dependencies, analyze_path, discover_candidates,
    discover_candidates_with_roots, discover_known_mcp_locations,
    discover_known_mcp_locations_from_process,
};
pub use orchestrator::{DiagnosticOrchestrator, RegisteredChecker, SCOPE_TOOLS};
pub use process::{
    ExecutableResolver, PathEnvironment, ProcessRequest, ProcessResult, ProcessRunner,
    RegistryPathError, RegistryPathFailure, RegistryPathScope, SafeProcessRunner,
    SystemExecutableResolver,
};
pub use skills::{
    MAX_SKILL_DIRECTORIES_PER_ROOT, MAX_SKILL_FILE_BYTES, MIN_SKILL_DESCRIPTION_CHARS,
    SKILL_INVENTORY_SCHEMA_VERSION, SkillInventory, SkillInventorySummary, SkillRecord,
    SkillScanIssue, SkillSourceKind, SkillStatus, scan_skills,
};
pub use system::{
    ArchitectureChecker, DiskSpaceChecker, PowerShellChecker, SystemPathChecker,
    WindowsVersionChecker, system_basic_checkers, system_basic_checkers_with,
};
