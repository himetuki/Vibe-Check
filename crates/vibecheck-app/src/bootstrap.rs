//! Production composition root for diagnostic dependencies.

use std::sync::Arc;

use async_channel::Receiver;
use vibecheck_core::{AppSettings, DiagnosticChecker};
use vibecheck_diagnostics::{
    CustomToolProbeService, DiagnosticOrchestrator, ExecutableResolver, McpDiagnosticChecker,
    McpDiagnosticsService, ProcessRunner, SafeProcessRunner, SystemExecutableResolver,
    coding_tool_checkers_with, ecosystem_agent_checkers, environment_checkers_with,
    system_basic_checkers_with,
};
use vibecheck_infrastructure::{
    AppDataPaths, JsonCustomToolStore, JsonSettingsStore, SettingsLoadOutcome, SqliteHistoryStore,
};

use crate::controller::{
    CustomProbeBackend, CustomProbeController, CustomProbeEvent, DiagnosticController,
    DiagnosticEvent, HistoryController, HistoryEvent, HistorySettings, ToolsState,
};

/// Fully wired diagnostic objects used by the desktop shell. The orchestrator
/// handle is retained for future history/report integration; the controller
/// owns a clone of it on the background worker path.
pub struct DiagnosticRuntime {
    pub orchestrator: DiagnosticOrchestrator,
    pub controller: DiagnosticController,
    pub events: Receiver<DiagnosticEvent>,
    /// Shared Task-09 MCP state used by both the registered `mcp.config`
    /// checker and the MCP page controller, so an analysis by the controller
    /// is immediately visible to `run_checker("mcp.config")` / full runs.
    pub mcp_service: McpDiagnosticsService,
}

impl DiagnosticRuntime {
    /// Borrows the shared MCP diagnostics service (clone it to share state).
    pub fn mcp_service(&self) -> &McpDiagnosticsService {
        &self.mcp_service
    }
}

/// Builds one shared read-only resolver and safe process runner, registers the
/// five Task-03 system checkers, all twelve Task-04 environment checkers (six
/// required, optional Java, five optional auxiliary), the six Task-06 Coding
/// tool checkers (four required CLIs + two optional GUIs), the Task-09
/// static-only `mcp.config` checker, and the five Task-18 optional extended
/// `agent.*` checkers (weight 0), then creates the background controller.
/// No checker runs during construction; the MCP checker shares its service
/// handle with the controller returned by the MCP page runtime so later
/// analyses update the same state the orchestrator reads.
pub fn build_diagnostic_runtime() -> DiagnosticRuntime {
    let resolver: Arc<dyn ExecutableResolver> = Arc::new(SystemExecutableResolver::new());
    let runner: Arc<dyn ProcessRunner> = Arc::new(SafeProcessRunner::with_shared_resolver(
        Arc::clone(&resolver),
    ));
    let mut checkers: Vec<Arc<dyn DiagnosticChecker>> =
        system_basic_checkers_with(Arc::clone(&resolver), Arc::clone(&runner));
    checkers.extend(environment_checkers_with(
        Arc::clone(&resolver),
        Arc::clone(&runner),
    ));
    checkers.extend(coding_tool_checkers_with(resolver, runner));
    let mcp_service = McpDiagnosticsService::new();
    checkers.push(Arc::new(McpDiagnosticChecker::new(mcp_service.clone())));
    checkers.extend(ecosystem_agent_checkers());
    let orchestrator = DiagnosticOrchestrator::new(checkers);
    let (controller, events) = DiagnosticController::from_orchestrator(orchestrator.clone());
    DiagnosticRuntime {
        orchestrator,
        controller,
        events,
        mcp_service,
    }
}

/// Fully wired Coding Tools dependencies. Construction only loads persisted
/// custom tool definitions; it never resolves, plans or executes a command.
pub struct ToolsRuntime {
    pub store: JsonCustomToolStore,
    pub probe: Arc<dyn CustomProbeBackend>,
    pub controller: CustomProbeController,
    pub events: Receiver<CustomProbeEvent>,
    pub state: ToolsState,
}

/// Builds the custom-tool store, confirmed probe service and background
/// controller for the given application data paths, then loads definitions
/// (read-only) into the initial page state.
pub fn build_tools_runtime(paths: &AppDataPaths) -> ToolsRuntime {
    let store = JsonCustomToolStore::from_paths(paths);
    let service: Arc<dyn CustomProbeBackend> = Arc::new(CustomToolProbeService::new());
    let (controller, events) = CustomProbeController::new(Arc::clone(&service));
    let mut state = ToolsState::new();
    state.load_custom_tools(&store);
    ToolsRuntime {
        store,
        probe: service,
        controller,
        events,
        state,
    }
}

/// Task-13 persistence wiring shared by the Dashboard and Reports pages.
///
/// Loading settings never fails: `JsonSettingsStore::load` returns safe
/// defaults plus a readable warning for a corrupt/unreadable file. Opening the
/// SQLite history store can fail independently; that error is returned in
/// `history_init_error` while the rest of the application keeps working with
/// the in-memory diagnostics snapshot.
pub struct PersistenceRuntime {
    /// Store for `settings.json`; kept in the root so Task-14 can save changes
    /// through the same process-wide path lock.
    pub settings_store: JsonSettingsStore,
    /// Settings loaded at startup (defaults when the file was missing/invalid).
    pub settings: AppSettings,
    /// Readable warning when loading fell back to defaults.
    pub settings_warning: Option<String>,
    /// Open SQLite history store, when initialization succeeded.
    pub history_store: Option<Arc<SqliteHistoryStore>>,
    /// Background history controller, when the store opened.
    pub history_controller: Option<HistoryController>,
    /// Event receiver that the GPUI event loop must consume.
    pub history_events: Option<Receiver<HistoryEvent>>,
    /// Readable database initialization error, when opening failed.
    pub history_init_error: Option<String>,
}

/// Loads settings, opens SQLite history under `paths`, and creates the
/// background history controller. Performs no diagnostic runs.
pub fn build_persistence_runtime(paths: &AppDataPaths) -> PersistenceRuntime {
    let settings_store = JsonSettingsStore::from_paths(paths);
    let SettingsLoadOutcome { settings, warning } = settings_store.load();
    let settings_warning = warning.map(|warning| warning.to_string());
    match SqliteHistoryStore::from_paths(paths) {
        Ok(store) => {
            let store = Arc::new(store);
            let (controller, events) = HistoryController::from_store(
                store.as_ref(),
                HistorySettings::from_app_settings(&settings),
            );
            PersistenceRuntime {
                settings_store,
                settings,
                settings_warning,
                history_store: Some(store),
                history_controller: Some(controller),
                history_events: Some(events),
                history_init_error: None,
            }
        }
        Err(error) => PersistenceRuntime {
            settings_store,
            settings,
            settings_warning,
            history_store: None,
            history_controller: None,
            history_events: None,
            history_init_error: Some(error.to_string()),
        },
    }
}
