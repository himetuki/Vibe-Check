//! Root entity: owns navigation, theme, page state, overlay state and focus
//! handles. Rendering is a pure projection of these fields plus `Theme`.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, FontWeight, IntoElement,
    KeyBinding, MouseButton, Render, Role, SharedString, Subscription, Task, Window, actions, div,
    px,
};
use vibecheck_core::{AppSettings, DiagnosticCategory, ReportFormat, ReportScope};
use vibecheck_diagnostics::McpConfigFormat;
use vibecheck_infrastructure::{JsonCustomToolStore, JsonSettingsStore, ReportGenerator};

use crate::PRODUCT_VERSION;
use crate::app_paths::AppPaths;
use crate::bootstrap::{
    PersistenceRuntime, ToolsRuntime, build_diagnostic_runtime, build_persistence_runtime,
    build_tools_runtime,
};
use crate::controller::{
    AddToolField, AddToolOutcome, CustomProbeBackend, CustomProbeController, CustomProbeEvent,
    DashboardProjection, DashboardState, DiagnosticController, DiagnosticEvent, DiagnosticPhase,
    DiagnosticsState, ExportEvent, HistoryController, HistoryEvent, McpController, McpEvent,
    McpState, NavigationState, RECENT_HISTORY_LIMIT, RecordStart, ReportExportController,
    ReportsState, Route, SETTINGS_LOAD_WARNING_TEXT, SettingsChangeOutcome, SettingsController,
    SettingsPageState, SkillsController, SkillsEvent, SkillsState, StartupOutcome, StartupPolicy,
    ThemeMode, ToolsState, apply_settings_to_history, build_confirmation,
    format_result_for_clipboard, plan_history_report_navigation, run_startup_policy,
};
use crate::logging::AppLogger;
use crate::ui::assets::{IconName, icon};
use crate::ui::components::{
    BadgeTone, ButtonVariant, badge, brand_mark, button, divider, icon_button, inset_panel,
    nav_item, route_icon, status_badge,
};
use crate::ui::input::{self, TextInput, TextInputEvent};
use crate::ui::theme::{SIDEBAR_WIDTH, TOPBAR_HEIGHT, Theme, mono_font, sans_font};
use crate::ui::views;

actions!(
    vibecheck_shell,
    [
        GoDashboard,
        GoEnvironment,
        GoTools,
        GoSkills,
        GoMcp,
        GoReports,
        GoSettings,
        ToggleTheme,
        CloseOverlay,
        FocusNext,
        FocusPrevious,
    ]
);

const SHORTCUTS: [&str; 7] = [
    "Ctrl+1", "Ctrl+2", "Ctrl+3", "Ctrl+4", "Ctrl+5", "Ctrl+6", "Ctrl+7",
];

pub(crate) fn bind_shell_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-1", GoDashboard, None),
        KeyBinding::new("ctrl-2", GoEnvironment, None),
        KeyBinding::new("ctrl-3", GoTools, None),
        KeyBinding::new("ctrl-4", GoSkills, None),
        KeyBinding::new("ctrl-5", GoMcp, None),
        KeyBinding::new("ctrl-6", GoReports, None),
        KeyBinding::new("ctrl-7", GoSettings, None),
        KeyBinding::new("ctrl-,", GoSettings, None),
        KeyBinding::new("ctrl-shift-t", ToggleTheme, None),
        KeyBinding::new("escape", CloseOverlay, None),
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrevious, None),
    ]);
    input::bind_key_bindings(cx);
}

pub(crate) fn diagnostic_phase_tone(phase: &DiagnosticPhase) -> BadgeTone {
    match phase {
        DiagnosticPhase::Idle => BadgeTone::Neutral,
        DiagnosticPhase::Running { .. } => BadgeTone::Info,
        DiagnosticPhase::Cancelling { .. } | DiagnosticPhase::Cancelled => BadgeTone::Warning,
        DiagnosticPhase::Completed => BadgeTone::Accent,
        DiagnosticPhase::Failed { .. } => BadgeTone::Danger,
    }
}

pub struct RootView {
    navigation: NavigationState,
    theme_mode: ThemeMode,
    about_open: bool,
    settings: SettingsPageState,
    search_input: Entity<TextInput>,
    _search_subscription: Subscription,
    root_focus: FocusHandle,
    nav_focus: [FocusHandle; 7],
    topbar_settings_focus: FocusHandle,
    about_focus: FocusHandle,
    about_close_icon_focus: FocusHandle,
    about_close_focus: FocusHandle,
    theme_dark_focus: FocusHandle,
    theme_light_focus: FocusHandle,
    auto_run_focus: FocusHandle,
    auto_save_focus: FocusHandle,
    history_limit_save_focus: FocusHandle,
    settings_warning_dismiss_focus: FocusHandle,
    startup_policy: StartupPolicy,
    view_action_focus: FocusHandle,
    diagnostics: DiagnosticsState,
    diagnostic_controller: DiagnosticController,
    _diagnostic_task: Task<()>,
    tools: ToolsState,
    tools_store: JsonCustomToolStore,
    tools_probe: Arc<dyn CustomProbeBackend>,
    custom_probe_controller: CustomProbeController,
    _custom_probe_task: Task<()>,
    tools_name_input: Entity<TextInput>,
    tools_command_input: Entity<TextInput>,
    tools_arguments_input: Entity<TextInput>,
    _tools_input_subscriptions: Vec<Subscription>,
    tools_run_all_focus: FocusHandle,
    tools_cancel_focus: FocusHandle,
    tools_add_focus: FocusHandle,
    tools_save_focus: FocusHandle,
    tools_form_cancel_focus: FocusHandle,
    tools_reload_focus: FocusHandle,
    tools_custom_cancel_focus: FocusHandle,
    tools_confirm_cancel_focus: FocusHandle,
    tools_confirm_accept_focus: FocusHandle,
    mcp: McpState,
    mcp_controller: McpController,
    _mcp_task: Task<()>,
    mcp_import_focus: FocusHandle,
    mcp_refresh_focus: FocusHandle,
    mcp_cancel_focus: FocusHandle,
    skills: SkillsState,
    skills_controller: SkillsController,
    _skills_task: Task<()>,
    skills_refresh_focus: FocusHandle,
    settings_store: JsonSettingsStore,
    settings_controller: SettingsController,
    app_settings: AppSettings,
    history_limit_input: Entity<TextInput>,
    _history_limit_subscription: Subscription,
    history_controller: Option<HistoryController>,
    history_init_error: Option<String>,
    _history_task: Option<Task<()>>,
    dashboard: DashboardState,
    reports: ReportsState,
    report_generator: ReportGenerator,
    export_controller: ReportExportController,
    _export_task: Task<()>,
    dashboard_run_focus: FocusHandle,
    dashboard_cancel_focus: FocusHandle,
    dashboard_history_refresh_focus: FocusHandle,
    history_report_focus: [FocusHandle; RECENT_HISTORY_LIMIT],
    reports_scope_focus: [FocusHandle; 5],
    reports_format_focus: [FocusHandle; 2],
    reports_custom_focus: [FocusHandle; 4],
    reports_source_current_focus: FocusHandle,
    reports_history_source_focus: [FocusHandle; RECENT_HISTORY_LIMIT],
    reports_copy_focus: FocusHandle,
    reports_export_markdown_focus: FocusHandle,
    reports_export_json_focus: FocusHandle,
    reports_retry_history_focus: FocusHandle,
    reports_empty_action_focus: FocusHandle,
    logger: AppLogger,
}

impl RootView {
    pub fn new(window: &mut Window, logger: AppLogger, cx: &mut Context<Self>) -> Self {
        // Load settings before creating any theme-aware input or choosing the
        // first-render theme, so a saved light preference never flashes dark.
        let paths = AppPaths::from_process();
        let PersistenceRuntime {
            settings_store,
            settings: app_settings,
            settings_warning: raw_settings_warning,
            history_store: _history_store,
            history_controller,
            history_events,
            history_init_error,
        } = build_persistence_runtime(paths.as_data_paths());
        let initial_theme_mode = ThemeMode::from(app_settings.theme);
        let theme = Theme::for_mode(initial_theme_mode);
        let settings_warning = raw_settings_warning.map(|_| SETTINGS_LOAD_WARNING_TEXT.to_owned());
        let settings_controller = SettingsController::from_store(
            &settings_store,
            app_settings.clone(),
            settings_warning.clone(),
        );
        let startup_policy = StartupPolicy::from_settings(&app_settings);
        let root_focus = cx.focus_handle();
        let nav_focus = std::array::from_fn(|_| cx.focus_handle().tab_stop(true));
        let search_input = cx.new(|cx| {
            TextInput::new("搜索设置，例如：主题、历史", theme.clone(), cx)
                .with_aria_label("搜索设置")
                .with_element_id("settings-search-input")
                .with_leading_icon(IconName::Search)
        });
        let search_subscription = cx.subscribe(
            &search_input,
            |this: &mut Self, _: Entity<TextInput>, event: &TextInputEvent, cx| {
                if let TextInputEvent::Changed(text) = event
                    && this.settings.query() != text.as_ref()
                {
                    this.settings.set_query(text.to_string());
                    cx.notify();
                }
            },
        );
        let initial_history_limit = settings_controller.history_limit_draft();
        let history_limit_input = cx.new(|cx| {
            TextInput::new("1–100", theme.clone(), cx)
                .with_text(initial_history_limit)
                .with_aria_label("保存历史数量（1 到 100）")
                .with_element_id("settings-history-limit-input")
                .with_leading_icon(IconName::Clock)
        });
        let history_limit_subscription = cx.subscribe(
            &history_limit_input,
            |this: &mut Self, _: Entity<TextInput>, event: &TextInputEvent, cx| {
                if let TextInputEvent::Changed(text) = event
                    && this
                        .settings_controller
                        .set_history_limit_draft(text.to_string())
                {
                    cx.notify();
                }
            },
        );
        let tools_name_input = cx.new(|cx| {
            TextInput::new("例如：My Coding Tool", theme.clone(), cx)
                .with_aria_label("工具名称")
                .with_element_id("tools-name-input")
                .with_leading_icon(IconName::Tools)
        });
        let tools_command_input = cx.new(|cx| {
            TextInput::new("例如：where.exe 或完整可执行文件路径", theme.clone(), cx)
                .with_aria_label("命令或可执行文件路径")
                .with_element_id("tools-command-input")
                .with_leading_icon(IconName::Tools)
        });
        let tools_arguments_input = cx.new(|cx| {
            TextInput::new("例如：--version（可留空）", theme.clone(), cx)
                .with_aria_label("版本参数")
                .with_element_id("tools-arguments-input")
                .with_leading_icon(IconName::Info)
        });
        let mut tools_input_subscriptions = Vec::new();
        tools_input_subscriptions.push(cx.subscribe(
            &tools_name_input,
            |this: &mut Self, _: Entity<TextInput>, event: &TextInputEvent, cx| {
                if let TextInputEvent::Changed(text) = event {
                    this.tools.form_name_changed(text.to_string());
                    cx.notify();
                }
            },
        ));
        tools_input_subscriptions.push(cx.subscribe(
            &tools_command_input,
            |this: &mut Self, _: Entity<TextInput>, event: &TextInputEvent, cx| {
                if let TextInputEvent::Changed(text) = event {
                    this.tools.form_command_changed(text.to_string());
                    cx.notify();
                }
            },
        ));
        tools_input_subscriptions.push(cx.subscribe(
            &tools_arguments_input,
            |this: &mut Self, _: Entity<TextInput>, event: &TextInputEvent, cx| {
                if let TextInputEvent::Changed(text) = event {
                    this.tools.form_arguments_changed(text.to_string());
                    cx.notify();
                }
            },
        ));
        let runtime = build_diagnostic_runtime();
        let diagnostic_controller = runtime.controller;
        let diagnostic_events = runtime.events;
        let diagnostic_task = cx.spawn(async move |this, cx| {
            while let Ok(event) = diagnostic_events.recv().await {
                let still_open = this
                    .update(cx, |root, cx| {
                        if root.diagnostics.apply_event(&event) {
                            match &event {
                                DiagnosticEvent::Completed { snapshot, .. } => {
                                    root.logger.info("diagnostics_completed");
                                    root.after_snapshot_completed(snapshot.clone());
                                }
                                DiagnosticEvent::Cancelled { .. } => {
                                    root.logger.info("diagnostics_cancelled");
                                }
                                DiagnosticEvent::Failed { .. } => {
                                    root.logger.info("diagnostics_failed");
                                }
                                DiagnosticEvent::Progress { .. } => {}
                            }
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !still_open {
                    break;
                }
            }
        });
        // MCP static diagnostics: one worker/controller over the Task-09
        // service that is shared with the registered `mcp.config` checker on
        // the same orchestrator. The initial candidate refresh runs on a
        // worker thread; reading the initial selection/report is lock-only.
        let (mcp_controller, mcp_events) =
            McpController::production(runtime.mcp_service.clone(), runtime.orchestrator.clone());
        let mut mcp = McpState::new(mcp_controller.initial_state());
        match mcp_controller.start_refresh_candidates() {
            Ok(start) => {
                mcp.begin_run(&start);
            }
            Err(error) => {
                mcp.record_start_error(error.to_string());
            }
        }
        let mcp_task = cx.spawn(async move |this, cx| {
            while let Ok(event) = mcp_events.recv().await {
                let still_open = this
                    .update(cx, |root, cx| {
                        if root.mcp.apply_event(&event) {
                            match &event {
                                McpEvent::Analyzed { snapshot, .. } => {
                                    // Publish the newly committed single-checker
                                    // snapshot to the shared diagnostics state so
                                    // Environment/Tools/Reports see the same
                                    // result and mcp_report as the orchestrator.
                                    if root.diagnostics.adopt_snapshot(snapshot.clone()) {
                                        root.after_snapshot_adopted(snapshot.clone());
                                    }
                                    root.logger.info("mcp_analysis_completed");
                                }
                                McpEvent::Failed { .. } => {
                                    root.logger.info("mcp_analysis_failed");
                                }
                                McpEvent::Cancelled { .. } => {
                                    root.logger.info("mcp_analysis_cancelled");
                                }
                                McpEvent::PickCancelled { .. } => {
                                    root.logger.info("mcp_import_cancelled");
                                }
                                McpEvent::CandidatesRefreshed { .. } => {
                                    root.logger.info("mcp_candidates_refreshed");
                                }
                                McpEvent::FileChosen { .. } => {}
                            }
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !still_open {
                    break;
                }
            }
        });
        // Skills: a read-only inventory scanned on a dedicated worker thread.
        // The initial refresh is started once at construction; rendering uses
        // the loading state until the worker publishes the real result.
        let (skills_controller, skills_events) = SkillsController::production();
        let mut skills = SkillsState::new();
        match skills_controller.start_refresh() {
            Ok(start) => {
                skills.begin_run(&start);
            }
            Err(error) => {
                skills.record_start_error(error.to_string());
            }
        }
        let skills_task = cx.spawn(async move |this, cx| {
            while let Ok(event) = skills_events.recv().await {
                let still_open = this
                    .update(cx, |root, cx| {
                        if root.skills.apply_event(&event) {
                            match &event {
                                SkillsEvent::Loaded { .. } => {
                                    root.logger.info("skills_scan_completed");
                                }
                                SkillsEvent::Failed { .. } => {
                                    root.logger.info("skills_scan_failed");
                                }
                            }
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !still_open {
                    break;
                }
            }
        });
        let history_task = history_events.map(|history_events| {
            cx.spawn(async move |this, cx| {
                while let Ok(event) = history_events.recv().await {
                    let still_open = this
                        .update(cx, |root, cx| {
                            root.handle_history_event(event, cx);
                        })
                        .is_ok();
                    if !still_open {
                        break;
                    }
                }
            })
        });
        let (export_controller, export_events) = ReportExportController::production();
        let export_task = cx.spawn(async move |this, cx| {
            while let Ok(event) = export_events.recv().await {
                let still_open = this
                    .update(cx, |root, cx| {
                        root.handle_export_event(event, cx);
                    })
                    .is_ok();
                if !still_open {
                    break;
                }
            }
        });
        let ToolsRuntime {
            store: tools_store,
            probe: tools_probe,
            controller: custom_probe_controller,
            events: custom_events,
            state: tools,
        } = build_tools_runtime(paths.as_data_paths());
        let custom_probe_task = cx.spawn(async move |this, cx| {
            while let Ok(event) = custom_events.recv().await {
                let still_open = this
                    .update(cx, |root, cx| {
                        if root.tools.apply_custom_event(&event) {
                            match &event {
                                CustomProbeEvent::Completed { result, .. } => {
                                    let cancelled = result
                                        .metadata
                                        .get("cancelled")
                                        .is_some_and(|value| value.eq_ignore_ascii_case("true"));
                                    if cancelled {
                                        root.logger.info("custom_tool_check_cancelled");
                                    } else {
                                        root.logger.info("custom_tool_check_completed");
                                    }
                                }
                                CustomProbeEvent::Failed { .. } => {
                                    root.logger.info("custom_tool_check_failed");
                                }
                            }
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !still_open {
                    break;
                }
            }
        });
        let dashboard = DashboardState::with_settings_warning(settings_warning);
        let reports = ReportsState::new();
        let report_generator = ReportGenerator::new();
        let dashboard_run_focus = cx.focus_handle().tab_stop(true);
        let dashboard_cancel_focus = cx.focus_handle().tab_stop(true);
        let dashboard_history_refresh_focus = cx.focus_handle().tab_stop(true);
        let history_report_focus: [FocusHandle; RECENT_HISTORY_LIMIT] =
            std::array::from_fn(|_| cx.focus_handle().tab_stop(true));
        let reports_scope_focus: [FocusHandle; 5] =
            std::array::from_fn(|_| cx.focus_handle().tab_stop(true));
        let reports_format_focus: [FocusHandle; 2] =
            std::array::from_fn(|_| cx.focus_handle().tab_stop(true));
        let reports_custom_focus: [FocusHandle; 4] =
            std::array::from_fn(|_| cx.focus_handle().tab_stop(true));
        let reports_history_source_focus: [FocusHandle; RECENT_HISTORY_LIMIT] =
            std::array::from_fn(|_| cx.focus_handle().tab_stop(true));
        let reports_source_current_focus = cx.focus_handle().tab_stop(true);
        let reports_copy_focus = cx.focus_handle().tab_stop(true);
        let reports_export_markdown_focus = cx.focus_handle().tab_stop(true);
        let reports_export_json_focus = cx.focus_handle().tab_stop(true);
        let reports_retry_history_focus = cx.focus_handle().tab_stop(true);
        let reports_empty_action_focus = cx.focus_handle().tab_stop(true);
        let mut view = Self {
            navigation: NavigationState::new(),
            theme_mode: initial_theme_mode,
            about_open: false,
            settings: SettingsPageState::default(),
            search_input,
            _search_subscription: search_subscription,
            root_focus: root_focus.clone(),
            nav_focus,
            topbar_settings_focus: cx.focus_handle().tab_stop(true),
            about_focus: cx.focus_handle().tab_stop(true),
            about_close_icon_focus: cx.focus_handle().tab_stop(true),
            about_close_focus: cx.focus_handle().tab_stop(true),
            theme_dark_focus: cx.focus_handle().tab_stop(true),
            theme_light_focus: cx.focus_handle().tab_stop(true),
            auto_run_focus: cx.focus_handle().tab_stop(true),
            auto_save_focus: cx.focus_handle().tab_stop(true),
            history_limit_save_focus: cx.focus_handle().tab_stop(true),
            settings_warning_dismiss_focus: cx.focus_handle().tab_stop(true),
            startup_policy,
            view_action_focus: cx.focus_handle().tab_stop(true),
            diagnostics: DiagnosticsState::new(),
            diagnostic_controller,
            _diagnostic_task: diagnostic_task,
            tools,
            tools_store,
            tools_probe,
            custom_probe_controller,
            _custom_probe_task: custom_probe_task,
            tools_name_input,
            tools_command_input,
            tools_arguments_input,
            _tools_input_subscriptions: tools_input_subscriptions,
            tools_run_all_focus: cx.focus_handle().tab_stop(true),
            tools_cancel_focus: cx.focus_handle().tab_stop(true),
            tools_add_focus: cx.focus_handle().tab_stop(true),
            tools_save_focus: cx.focus_handle().tab_stop(true),
            tools_form_cancel_focus: cx.focus_handle().tab_stop(true),
            tools_reload_focus: cx.focus_handle().tab_stop(true),
            tools_custom_cancel_focus: cx.focus_handle().tab_stop(true),
            tools_confirm_cancel_focus: cx.focus_handle().tab_stop(true),
            tools_confirm_accept_focus: cx.focus_handle().tab_stop(true),
            mcp,
            mcp_controller,
            _mcp_task: mcp_task,
            mcp_import_focus: cx.focus_handle().tab_stop(true),
            mcp_refresh_focus: cx.focus_handle().tab_stop(true),
            mcp_cancel_focus: cx.focus_handle().tab_stop(true),
            skills,
            skills_controller,
            _skills_task: skills_task,
            skills_refresh_focus: cx.focus_handle().tab_stop(true),
            settings_store,
            settings_controller,
            app_settings,
            history_limit_input,
            _history_limit_subscription: history_limit_subscription,
            history_controller,
            history_init_error,
            _history_task: history_task,
            dashboard,
            reports,
            report_generator,
            export_controller,
            _export_task: export_task,
            dashboard_run_focus,
            dashboard_cancel_focus,
            dashboard_history_refresh_focus,
            history_report_focus,
            reports_scope_focus,
            reports_format_focus,
            reports_custom_focus,
            reports_source_current_focus,
            reports_history_source_focus,
            reports_copy_focus,
            reports_export_markdown_focus,
            reports_export_json_focus,
            reports_retry_history_focus,
            reports_empty_action_focus,
            logger,
        };
        window.focus(&root_focus, cx);
        view.logger.info("shell_root_ready");
        if view.tools.load_error().is_some() {
            view.logger.error("custom_tools_load_failed");
        }
        if view.settings_controller.load_warning().is_some() {
            view.logger.error("settings_load_warning");
        }
        if view.history_controller.is_some() {
            view.refresh_history(cx);
        } else {
            let message = format!(
                "历史记录暂不可用：{}",
                view.history_init_error
                    .clone()
                    .unwrap_or_else(|| "本地历史数据库未能初始化。".to_owned())
            );
            view.dashboard.force_recent_error(message.clone());
            view.logger
                .error(&format!("history_unavailable: {message}"));
        }
        view
    }

    pub fn current_route(&self) -> Route {
        self.navigation.current()
    }

    pub fn theme_mode(&self) -> ThemeMode {
        self.theme_mode
    }

    pub fn is_about_open(&self) -> bool {
        self.about_open
    }

    /// Settings store shared with Task-14's Settings page.
    pub fn settings_store(&self) -> &JsonSettingsStore {
        &self.settings_store
    }

    /// Settings loaded at startup plus any updates applied in this session.
    pub fn app_settings(&self) -> &AppSettings {
        &self.app_settings
    }

    /// Background history controller, when the SQLite store opened successfully.
    pub fn history_controller(&self) -> Option<&HistoryController> {
        self.history_controller.as_ref()
    }

    /// Applies updated settings to in-memory state and to the live history
    /// recorder (auto-save switch and retention limit). Persisting to
    /// `settings.json` via [`Self::settings_store`] remains the caller's job.
    pub fn apply_app_settings(&mut self, settings: AppSettings) {
        apply_settings_to_history(self.history_controller.as_ref(), &settings);
        self.app_settings = settings;
    }

    pub fn navigate(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        if self.navigation.navigate(route) {
            if route != Route::Tools && self.tools.cancel_confirmation().is_some() {
                self.logger.info("custom_tool_confirmation_cancelled");
            }
            self.about_open = false;
            self.logger.info(match route {
                Route::Dashboard => "route_dashboard",
                Route::Environment => "route_environment",
                Route::Tools => "route_tools",
                Route::Skills => "route_skills",
                Route::Mcp => "route_mcp",
                Route::Reports => "route_reports",
                Route::Settings => "route_settings",
            });
            window.focus(&self.root_focus, cx);
            cx.notify();
        }
    }

    fn navigate_from_sidebar(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(route, window, cx);
        window.focus(&self.nav_focus[route.index()], cx);
        cx.notify();
    }

    fn set_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        if self.theme_mode == mode {
            return;
        }
        self.theme_mode = mode;
        let theme = Theme::for_mode(mode);
        self.search_input
            .update(cx, |input, cx| input.set_theme(theme.clone(), cx));
        self.tools_name_input
            .update(cx, |input, cx| input.set_theme(theme.clone(), cx));
        self.tools_command_input
            .update(cx, |input, cx| input.set_theme(theme.clone(), cx));
        self.tools_arguments_input
            .update(cx, |input, cx| input.set_theme(theme.clone(), cx));
        self.history_limit_input
            .update(cx, |input, cx| input.set_theme(theme, cx));
        self.logger.info(match mode {
            ThemeMode::Dark => "theme_dark",
            ThemeMode::Light => "theme_light",
        });
        cx.notify();
    }

    fn start_full_diagnostics_checked(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.diagnostics.is_busy() {
            return Ok(());
        }
        match self.diagnostic_controller.start_full() {
            Ok(start) => {
                if self.diagnostics.begin_run(start) {
                    self.logger.info("diagnostics_started_full");
                    cx.notify();
                }
                Ok(())
            }
            Err(crate::controller::StartRunError::AlreadyRunning) => Ok(()),
            Err(error) => {
                let message = error.to_string();
                self.logger.info("diagnostics_start_rejected");
                if self.diagnostics.fail_to_start(message.clone()) {
                    cx.notify();
                }
                Err(message)
            }
        }
    }

    pub(crate) fn start_full_diagnostics(&mut self, cx: &mut Context<Self>) {
        let _ = self.start_full_diagnostics_checked(cx);
    }

    /// Called by the shell after the main window completed its first rendered
    /// frame. The policy snapshot was captured from startup settings and only
    /// this callback can dispatch the one allowed automatic full diagnostic.
    pub(crate) fn on_window_ready(&mut self, cx: &mut Context<Self>) {
        let mut policy = self.startup_policy;
        let outcome = run_startup_policy(&mut policy, true, || {
            self.start_full_diagnostics_checked(cx)
        });
        self.startup_policy = policy;
        match outcome {
            StartupOutcome::Started => {
                self.logger.info("startup_auto_diagnostics_started");
            }
            StartupOutcome::Failed(message) => {
                self.logger.error("startup_auto_diagnostics_failed");
                if self.diagnostics.fail_to_start(message) {
                    cx.notify();
                }
            }
            StartupOutcome::WaitingForWindow
            | StartupOutcome::SkippedDisabled
            | StartupOutcome::AlreadyHandled => {}
        }
    }

    pub(crate) fn start_single_diagnostic(&mut self, checker_id: String, cx: &mut Context<Self>) {
        if self.diagnostics.is_busy() {
            return;
        }
        match self.diagnostic_controller.start_checker(&checker_id) {
            Ok(start) => {
                if self.diagnostics.begin_run(start) {
                    self.logger.info("diagnostics_started_single");
                    cx.notify();
                }
            }
            Err(crate::controller::StartRunError::AlreadyRunning) => {}
            Err(error) => {
                self.logger.info("diagnostics_start_rejected");
                if self.diagnostics.fail_to_start(error.to_string()) {
                    cx.notify();
                }
            }
        }
    }

    pub(crate) fn cancel_diagnostics(&mut self, cx: &mut Context<Self>) {
        if self.diagnostic_controller.cancel_active()
            && self.diagnostics.mark_cancelling().is_some()
        {
            self.logger.info("diagnostics_cancel_requested");
            cx.notify();
        }
    }

    /// Called after a `DiagnosticEvent::Completed` snapshot was accepted.
    fn after_snapshot_completed(&mut self, snapshot: vibecheck_core::DiagnosticSnapshot) {
        self.reports
            .refresh_current(self.diagnostics.snapshot(), &self.report_generator);
        self.record_history_snapshot(snapshot);
    }

    /// Called when a snapshot published outside `DiagnosticController` (the
    /// MCP page's worker) became the newest shared snapshot.
    fn after_snapshot_adopted(&mut self, snapshot: vibecheck_core::DiagnosticSnapshot) {
        self.reports
            .refresh_current(self.diagnostics.snapshot(), &self.report_generator);
        self.record_history_snapshot(snapshot);
    }

    /// Hands one successfully completed/newest snapshot to the background
    /// recorder. Duplicate notifications are deduplicated by snapshot id in
    /// the controller.
    fn record_history_snapshot(&mut self, snapshot: vibecheck_core::DiagnosticSnapshot) {
        if !self.app_settings.auto_save_history {
            return;
        }
        let Some(controller) = &self.history_controller else {
            self.dashboard.apply_save_error(
                "历史记录未能保存：本地历史数据库未能打开。当前检查结果仍保留在本次会话中。"
                    .to_owned(),
            );
            self.logger.error("history_save_unavailable");
            return;
        };
        match controller.record_completed(snapshot) {
            RecordStart::Started | RecordStart::Disabled | RecordStart::Duplicate => {}
            RecordStart::SpawnFailed(error) => {
                self.dashboard.apply_save_error(format!(
                    "历史记录未能保存：无法启动后台保存任务（{error}）。当前检查结果仍保留在本次会话中。"
                ));
                self.logger.error("history_save_spawn_failed");
            }
        }
    }

    /// Starts (or retries) a background load of the newest five history rows.
    pub(crate) fn refresh_history(&mut self, cx: &mut Context<Self>) {
        self.dashboard.begin_recent_load();
        if let Some(controller) = &self.history_controller {
            if let Err(error) = controller.refresh_recent() {
                let message = format!("无法读取最近历史记录：{error}");
                self.dashboard.force_recent_error(message.clone());
                self.logger
                    .error(&format!("history_recent_start_failed: {message}"));
            }
        } else {
            let message = format!(
                "历史记录暂不可用：{}",
                self.history_init_error
                    .clone()
                    .unwrap_or_else(|| "本地历史数据库未能初始化。".to_owned())
            );
            self.dashboard.force_recent_error(message.clone());
            self.logger
                .error(&format!("history_unavailable: {message}"));
        }
        cx.notify();
    }

    fn start_history_snapshot_load(&mut self, id: i64) {
        match &self.history_controller {
            Some(controller) => {
                if let Err(error) = controller.load_snapshot(id) {
                    let message = format!("无法读取历史记录 #{id}：{error}");
                    if self
                        .reports
                        .apply_history_error(id, message.clone(), &self.report_generator)
                    {
                        self.logger
                            .error(&format!("history_snapshot_start_failed: {message}"));
                    }
                }
            }
            None => {
                let message = "历史记录暂不可用：本地历史数据库未能打开。".to_owned();
                if self
                    .reports
                    .apply_history_error(id, message, &self.report_generator)
                {
                    self.logger.error("history_snapshot_unavailable");
                }
            }
        }
    }

    /// Dashboard "查看报告": keeps the history id as the Reports data source
    /// and switches to the Reports route. The current snapshot never replaces
    /// the selected history record.
    pub(crate) fn open_history_report(
        &mut self,
        history_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let navigation =
            plan_history_report_navigation(&mut self.reports, history_id, &self.report_generator);
        if navigation.needs_load {
            self.start_history_snapshot_load(navigation.history_id);
        }
        self.logger.info("history_report_opened");
        self.navigate(navigation.route, window, cx);
        cx.notify();
    }

    /// Reports data-source radio: switch to the newest in-memory snapshot.
    pub(crate) fn reports_select_current(&mut self, cx: &mut Context<Self>) {
        let current = self.diagnostics.snapshot();
        if self.reports.select_current(current, &self.report_generator) {
            self.logger.info("report_source_current");
            cx.notify();
        }
    }

    /// Reports data-source radio: select a history row and load its snapshot.
    pub(crate) fn reports_select_history_source(&mut self, id: i64, cx: &mut Context<Self>) {
        if !self.reports.select_history(id, &self.report_generator) {
            return;
        }
        self.logger.info("report_history_selected");
        self.start_history_snapshot_load(id);
        cx.notify();
    }

    /// Retry a failed history snapshot read.
    pub(crate) fn reports_retry_history(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.reports.source_history_id() else {
            return;
        };
        if !self.reports.retry_history(id, &self.report_generator) {
            return;
        }
        self.logger.info("report_history_retry");
        self.start_history_snapshot_load(id);
        cx.notify();
    }

    pub(crate) fn reports_select_scope(&mut self, scope: ReportScope, cx: &mut Context<Self>) {
        let snapshot = self.diagnostics.snapshot();
        if self
            .reports
            .set_scope(scope, snapshot, &self.report_generator)
        {
            self.logger.info("report_scope_changed");
            cx.notify();
        }
    }

    pub(crate) fn reports_select_format(&mut self, format: ReportFormat, cx: &mut Context<Self>) {
        let snapshot = self.diagnostics.snapshot();
        if self
            .reports
            .set_format(format, snapshot, &self.report_generator)
        {
            self.logger.info("report_format_changed");
            cx.notify();
        }
    }

    pub(crate) fn reports_toggle_custom(
        &mut self,
        category: DiagnosticCategory,
        cx: &mut Context<Self>,
    ) {
        let snapshot = self.diagnostics.snapshot();
        let selected = self.reports.custom_selected(category);
        if self
            .reports
            .set_custom_category(category, !selected, snapshot, &self.report_generator)
        {
            self.logger.info("report_custom_category_toggled");
            cx.notify();
        }
    }

    /// Copies the exact content of the currently previewed redacted document.
    pub(crate) fn reports_copy(&mut self, cx: &mut Context<Self>) {
        let Some(document) = self.reports.document() else {
            return;
        };
        let content = document.content.clone();
        cx.write_to_clipboard(ClipboardItem::new_string(content));
        if self.reports.mark_copied() {
            self.logger.info("report_copied");
            cx.notify();
        }
    }

    /// Exports the document for `target_format`. If the preview currently uses
    /// another format, the preview is switched first so the exported bytes are
    /// exactly the document shown in the preview.
    pub(crate) fn reports_export(&mut self, target_format: ReportFormat, cx: &mut Context<Self>) {
        if self.reports.export_busy() {
            return;
        }
        if self.reports.format() != target_format {
            let snapshot = self.diagnostics.snapshot();
            if self
                .reports
                .set_format(target_format, snapshot, &self.report_generator)
            {
                self.logger.info("report_format_changed");
            }
        }
        let Some(document) = self.reports.document().cloned() else {
            cx.notify();
            return;
        };
        match self.export_controller.start_export(document) {
            Ok(_start) => {
                if self.reports.begin_export(target_format) {
                    self.logger.info("report_export_started");
                }
            }
            Err(error) => {
                self.reports
                    .fail_export_start(target_format, error.to_string());
                self.logger.info("report_export_rejected");
            }
        }
        cx.notify();
    }

    fn handle_export_event(&mut self, event: ExportEvent, cx: &mut Context<Self>) {
        if self.reports.apply_export_event(&event) {
            match &event {
                ExportEvent::Completed { .. } => self.logger.info("report_exported"),
                ExportEvent::Cancelled { .. } => self.logger.info("report_export_cancelled"),
                ExportEvent::Failed { message, .. } => self
                    .logger
                    .error(&format!("report_export_failed: {message}")),
            }
            cx.notify();
        }
    }

    fn handle_history_event(&mut self, event: HistoryEvent, cx: &mut Context<Self>) {
        match event {
            HistoryEvent::RecentLoaded {
                seq,
                entries,
                latest_snapshot,
            } => {
                let applied = self.dashboard.apply_recent(seq, entries);
                let mut restored = false;
                if applied
                    && self.diagnostics.snapshot().is_none()
                    && let Some(snapshot) = latest_snapshot
                    && self.diagnostics.adopt_snapshot(snapshot)
                {
                    self.reports
                        .refresh_current(self.diagnostics.snapshot(), &self.report_generator);
                    restored = true;
                    self.logger.info("history_latest_snapshot_restored");
                }
                if applied {
                    self.logger.info("history_recent_loaded");
                }
                if applied || restored {
                    cx.notify();
                }
            }
            HistoryEvent::RecentFailed { seq, message } => {
                if self.dashboard.apply_recent_error(seq, message.clone()) {
                    self.logger
                        .error(&format!("history_recent_load_failed: {message}"));
                    cx.notify();
                }
            }
            HistoryEvent::Saved { history_id, .. } => {
                self.dashboard.apply_saved(history_id);
                self.logger.info("history_saved");
                cx.notify();
            }
            HistoryEvent::SaveFailed { message, .. } => {
                let warning =
                    format!("历史记录未能保存：{message} 当前检查结果仍保留在本次会话中。");
                self.dashboard.apply_save_error(warning);
                self.logger
                    .error(&format!("history_save_failed: {message}"));
                cx.notify();
            }
            HistoryEvent::SnapshotLoaded { id, snapshot } => {
                if self
                    .reports
                    .apply_history_snapshot(id, snapshot, &self.report_generator)
                {
                    self.logger.info("history_snapshot_loaded");
                    cx.notify();
                }
            }
            HistoryEvent::SnapshotFailed { id, message } => {
                if self
                    .reports
                    .apply_history_error(id, message.clone(), &self.report_generator)
                {
                    self.logger
                        .error(&format!("history_snapshot_load_failed #{id}: {message}"));
                    cx.notify();
                }
            }
        }
    }

    pub(crate) fn start_tools_check(&mut self, cx: &mut Context<Self>) {
        if self.diagnostics.is_busy() || self.tools.is_custom_busy() {
            return;
        }
        match self.diagnostic_controller.start_tools() {
            Ok(start) => {
                if self.diagnostics.begin_run(start) {
                    self.logger.info("tools_check_all_started");
                    cx.notify();
                }
            }
            Err(crate::controller::StartRunError::AlreadyRunning) => {}
            Err(error) => {
                self.logger.info("tools_check_start_rejected");
                if self.diagnostics.fail_to_start(error.to_string()) {
                    cx.notify();
                }
            }
        }
    }

    pub(crate) fn toggle_tool_details(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.tools.toggle_details(key) {
            cx.notify();
        }
    }

    /// Starts a new background read-only Skills scan. The button is disabled
    /// while a scan is active; the controller/state pair still protects
    /// against stale worker events by generation id.
    pub(crate) fn refresh_skills(&mut self, cx: &mut Context<Self>) {
        if self.skills.is_loading() {
            return;
        }
        match self.skills_controller.start_refresh() {
            Ok(start) => {
                if self.skills.begin_run(&start) {
                    self.logger.info("skills_refresh_started");
                    cx.notify();
                }
            }
            Err(error) => {
                self.logger.info("skills_refresh_rejected");
                if self.skills.record_start_error(error.to_string()) {
                    cx.notify();
                }
            }
        }
    }

    pub(crate) fn toggle_skill_details(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.skills.toggle_details(key) {
            cx.notify();
        }
    }

    pub(crate) fn toggle_tools_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tools.form().open {
            self.tools.form_close();
            self.tools_name_input
                .update(cx, |input, cx| input.clear(window, cx));
            self.tools_command_input
                .update(cx, |input, cx| input.clear(window, cx));
            self.tools_arguments_input
                .update(cx, |input, cx| input.clear(window, cx));
            window.focus(&self.tools_add_focus, cx);
        } else {
            self.tools.form_open();
            self.tools_name_input
                .update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    pub(crate) fn close_tools_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tools.form_close();
        self.tools_name_input
            .update(cx, |input, cx| input.clear(window, cx));
        self.tools_command_input
            .update(cx, |input, cx| input.clear(window, cx));
        self.tools_arguments_input
            .update(cx, |input, cx| input.clear(window, cx));
        window.focus(&self.tools_add_focus, cx);
        cx.notify();
    }

    pub(crate) fn submit_custom_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tools.submit_add_form(&self.tools_store) {
            AddToolOutcome::Saved { .. } => {
                // Resetting the fields emits Changed events. They only clear
                // field errors; the saved notice remains visible.
                self.tools_name_input
                    .update(cx, |input, cx| input.set_text("", window, cx));
                self.tools_command_input
                    .update(cx, |input, cx| input.set_text("", window, cx));
                self.tools_arguments_input
                    .update(cx, |input, cx| input.set_text("", window, cx));
                self.logger.info("custom_tool_saved");
                window.focus(&self.tools_add_focus, cx);
                cx.notify();
            }
            AddToolOutcome::Invalid { first_invalid } => {
                self.logger.info("custom_tool_form_invalid");
                match first_invalid {
                    AddToolField::Name => {
                        self.tools_name_input
                            .update(cx, |input, cx| input.focus(window, cx));
                    }
                    AddToolField::Command => {
                        self.tools_command_input
                            .update(cx, |input, cx| input.focus(window, cx));
                    }
                    AddToolField::VersionArguments => {
                        self.tools_arguments_input
                            .update(cx, |input, cx| input.focus(window, cx));
                    }
                }
                cx.notify();
            }
            AddToolOutcome::StoreError { .. } => {
                self.logger.error("custom_tool_save_failed");
                cx.notify();
            }
        }
    }

    pub(crate) fn reload_custom_tools(&mut self, cx: &mut Context<Self>) {
        self.tools.load_custom_tools(&self.tools_store);
        if self.tools.load_error().is_some() {
            self.logger.error("custom_tools_load_failed");
        } else {
            self.logger.info("custom_tools_reloaded");
        }
        cx.notify();
    }

    pub(crate) fn request_custom_check(
        &mut self,
        definition_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.diagnostics.is_busy()
            || self.tools.is_custom_busy()
            || self.tools.confirmation().is_some()
        {
            return;
        }
        let Some(definition) = self
            .tools
            .custom_entry(&definition_id)
            .map(|entry| entry.definition.clone())
        else {
            return;
        };
        match build_confirmation(self.tools_probe.as_ref(), &definition) {
            Ok(confirmation) => {
                if self.tools.open_confirmation(confirmation) {
                    self.logger.info("custom_tool_confirmation_opened");
                    window.focus(&self.tools_confirm_cancel_focus, cx);
                    cx.notify();
                }
            }
            Err(error) => {
                let message = format!("无法准备本次确认：{error} 未解析命令，也未启动任何进程。");
                if self.tools.fail_custom_check(&definition_id, message) {
                    self.logger.error("custom_tool_confirmation_failed");
                    cx.notify();
                }
            }
        }
    }

    pub(crate) fn cancel_custom_confirmation(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tools.cancel_confirmation().is_some() {
            self.logger.info("custom_tool_confirmation_cancelled");
            window.focus(&self.root_focus, cx);
            cx.notify();
        }
    }

    pub(crate) fn confirm_custom_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirmation) = self.tools.take_confirmation() else {
            return;
        };
        if self.diagnostics.is_busy() || self.tools.is_custom_busy() {
            // A concurrent run started while the layer was open: do not
            // execute and keep the user informed on the card.
            let _ = self.tools.fail_custom_check(
                &confirmation.definition.id,
                "已有其他检查正在进行，本次未执行任何进程。请稍后重新点击“检查”并再次确认。"
                    .to_owned(),
            );
            window.focus(&self.root_focus, cx);
            cx.notify();
            return;
        }
        let definition = confirmation.definition;
        let confirmation_capability = match self.tools_probe.confirm(&definition) {
            Ok(capability) => capability,
            Err(error) => {
                let message =
                    format!("无法确认该自定义工具定义：{error} 未解析命令，也未启动任何进程。");
                if self.tools.fail_custom_check(&definition.id, message) {
                    self.logger.error("custom_tool_check_rejected");
                }
                window.focus(&self.root_focus, cx);
                cx.notify();
                return;
            }
        };
        match self.custom_probe_controller.start(confirmation_capability) {
            Ok(start) => {
                self.tools.begin_custom_check(&start.definition_id);
                self.logger.info("custom_tool_check_started");
                window.focus(&self.root_focus, cx);
                cx.notify();
            }
            Err(error) => {
                let message = format!("{error} 未启动任何进程。");
                if self.tools.fail_custom_check(&definition.id, message) {
                    self.logger.error("custom_tool_check_start_failed");
                }
                window.focus(&self.root_focus, cx);
                cx.notify();
            }
        }
    }

    pub(crate) fn cancel_custom_check(&mut self, cx: &mut Context<Self>) {
        if self.custom_probe_controller.cancel_active() && self.tools.mark_custom_cancel_requested()
        {
            self.logger.info("custom_tool_check_cancel_requested");
            cx.notify();
        }
    }

    /// Starts the blocking native JSON file picker on the MCP worker thread.
    /// Dismissing the picker has no side effects.
    pub(crate) fn mcp_start_import(&mut self, cx: &mut Context<Self>) {
        if self.mcp.is_busy() {
            return;
        }
        match self.mcp_controller.start_import() {
            Ok(start) => {
                if self.mcp.begin_run(&start) {
                    self.logger.info("mcp_import_started");
                    cx.notify();
                } else {
                    self.mcp_controller.cancel_active();
                }
            }
            Err(error) => {
                self.logger.info("mcp_import_rejected");
                if self.mcp.record_start_error(error.to_string()) {
                    cx.notify();
                }
            }
        }
    }

    pub(crate) fn mcp_refresh_candidates(&mut self, cx: &mut Context<Self>) {
        if self.mcp.is_busy() {
            return;
        }
        match self.mcp_controller.start_refresh_candidates() {
            Ok(start) => {
                if self.mcp.begin_run(&start) {
                    self.logger.info("mcp_candidates_refresh_started");
                    cx.notify();
                } else {
                    self.mcp_controller.cancel_active();
                }
            }
            Err(error) => {
                self.logger.info("mcp_candidates_refresh_rejected");
                if self.mcp.record_start_error(error.to_string()) {
                    cx.notify();
                }
            }
        }
    }

    /// Starts read-only static analysis for one discovered candidate path.
    /// A candidate click never executes the configured command.
    pub(crate) fn mcp_select_candidate(
        &mut self,
        path: std::path::PathBuf,
        format_hint: Option<McpConfigFormat>,
        cx: &mut Context<Self>,
    ) {
        if self.mcp.is_busy() {
            return;
        }
        match self
            .mcp_controller
            .start_select_with_format(path, format_hint)
        {
            Ok(start) => {
                if self.mcp.begin_run(&start) {
                    self.logger.info("mcp_candidate_analysis_started");
                    cx.notify();
                } else {
                    self.mcp_controller.cancel_active();
                }
            }
            Err(error) => {
                self.logger.info("mcp_candidate_analysis_rejected");
                if self.mcp.record_start_error(error.to_string()) {
                    cx.notify();
                }
            }
        }
    }

    pub(crate) fn mcp_cancel_active(&mut self, cx: &mut Context<Self>) {
        if self.mcp.request_cancel() && self.mcp_controller.cancel_active() {
            self.logger.info("mcp_operation_cancel_requested");
            cx.notify();
        }
    }

    pub(crate) fn mcp_select_server(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.mcp.is_busy() {
            return;
        }
        if self.mcp.select_server(index) {
            cx.notify();
        }
    }

    pub(crate) fn toggle_result_details(&mut self, checker_id: &str, cx: &mut Context<Self>) {
        if self.diagnostics.toggle_details(checker_id) {
            cx.notify();
        }
    }

    pub(crate) fn toggle_result_faq(&mut self, checker_id: &str, cx: &mut Context<Self>) {
        if self.diagnostics.toggle_faq(checker_id) {
            cx.notify();
        }
    }

    pub(crate) fn copy_result_summary(&mut self, checker_id: &str, cx: &mut Context<Self>) {
        let Some(result) = self
            .diagnostics
            .snapshot()
            .and_then(|snapshot| snapshot.find(checker_id))
            .cloned()
        else {
            return;
        };
        let summary = format_result_for_clipboard(&result);
        cx.write_to_clipboard(ClipboardItem::new_string(summary));
        if self.diagnostics.mark_copied(checker_id) {
            self.logger.info("diagnostics_summary_copied");
            cx.notify();
        }
    }

    /// Persists a theme change first. Only a store-confirmed value is applied
    /// to the live root and every theme-aware input entity.
    fn persist_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) -> bool {
        let outcome = self.settings_controller.change_theme(mode.into());
        match outcome {
            SettingsChangeOutcome::Persisted { settings, .. } => {
                self.apply_app_settings(settings);
                self.set_theme_mode(mode, cx);
                self.logger.info("settings_saved_theme");
                true
            }
            SettingsChangeOutcome::Unchanged { .. } => {
                self.set_theme_mode(mode, cx);
                true
            }
            SettingsChangeOutcome::ValidationRejected { .. } => {
                self.logger.info("settings_validation_failed");
                cx.notify();
                false
            }
            SettingsChangeOutcome::SaveFailed { .. } => {
                self.logger.error("settings_save_failed_theme");
                cx.notify();
                false
            }
        }
    }

    /// Used from the Settings segmented control; preserves focus on the
    /// clicked option while repainting every semantic token.
    pub(crate) fn choose_theme(
        &mut self,
        mode: ThemeMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self.persist_theme_mode(mode, cx);
        let focus = match mode {
            ThemeMode::Dark => self.theme_dark_focus.clone(),
            ThemeMode::Light => self.theme_light_focus.clone(),
        };
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(crate) fn toggle_auto_run_at_startup(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let enabled = !self.app_settings.auto_run_at_startup;
        match self.settings_controller.set_auto_run_at_startup(enabled) {
            SettingsChangeOutcome::Persisted { settings, .. } => {
                self.apply_app_settings(settings);
                self.logger.info("settings_saved_auto_run_at_startup");
            }
            SettingsChangeOutcome::Unchanged { .. } => {}
            SettingsChangeOutcome::ValidationRejected { .. } => {
                self.logger.info("settings_validation_failed");
            }
            SettingsChangeOutcome::SaveFailed { .. } => {
                self.logger
                    .error("settings_save_failed_auto_run_at_startup");
            }
        }
        window.focus(&self.auto_run_focus, cx);
        cx.notify();
    }

    pub(crate) fn toggle_auto_save_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let enabled = !self.app_settings.auto_save_history;
        match self.settings_controller.set_auto_save_history(enabled) {
            SettingsChangeOutcome::Persisted { settings, .. } => {
                self.apply_app_settings(settings);
                self.logger.info("settings_saved_auto_save_history");
            }
            SettingsChangeOutcome::Unchanged { .. } => {}
            SettingsChangeOutcome::ValidationRejected { .. } => {
                self.logger.info("settings_validation_failed");
            }
            SettingsChangeOutcome::SaveFailed { .. } => {
                self.logger.error("settings_save_failed_auto_save_history");
            }
        }
        window.focus(&self.auto_save_focus, cx);
        cx.notify();
    }

    pub(crate) fn save_history_limit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.settings_controller.commit_history_limit() {
            SettingsChangeOutcome::Persisted { settings, .. } => {
                self.apply_app_settings(settings);
                self.logger.info("settings_saved_history_limit");
                let draft = self.settings_controller.history_limit_draft();
                self.history_limit_input
                    .update(cx, |input, cx| input.set_text(draft, window, cx));
            }
            SettingsChangeOutcome::Unchanged { .. } => {
                let draft = self.settings_controller.history_limit_draft();
                self.history_limit_input
                    .update(cx, |input, cx| input.set_text(draft, window, cx));
            }
            SettingsChangeOutcome::ValidationRejected { .. } => {
                self.logger.info("history_limit_validation_failed");
            }
            SettingsChangeOutcome::SaveFailed { .. } => {
                self.logger.error("settings_save_failed_history_limit");
                let draft = self.settings_controller.history_limit_draft();
                self.history_limit_input
                    .update(cx, |input, cx| input.set_text(draft, window, cx));
            }
        }
        window.focus(&self.history_limit_save_focus, cx);
        cx.notify();
    }

    pub(crate) fn dismiss_settings_warning(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let removed = self.settings_controller.dismiss_load_warning();
        self.dashboard.set_settings_warning(None);
        if removed {
            self.logger.info("settings_load_warning_dismissed");
        }
        window.focus(&self.root_focus, cx);
        cx.notify();
    }

    fn open_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.about_open {
            self.about_open = true;
            self.logger.info("about_opened");
            window.focus(&self.about_close_focus, cx);
            cx.notify();
        }
    }

    fn close_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.about_open {
            self.about_open = false;
            self.logger.info("about_closed");
            window.focus(&self.about_focus, cx);
            cx.notify();
        }
    }

    fn on_go_dashboard(&mut self, _: &GoDashboard, window: &mut Window, cx: &mut Context<Self>) {
        if self.about_open {
            return;
        }
        self.navigate(Route::Dashboard, window, cx);
    }

    fn on_go_environment(
        &mut self,
        _: &GoEnvironment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.about_open {
            return;
        }
        self.navigate(Route::Environment, window, cx);
    }

    fn on_go_tools(&mut self, _: &GoTools, window: &mut Window, cx: &mut Context<Self>) {
        if self.about_open {
            return;
        }
        self.navigate(Route::Tools, window, cx);
    }

    fn on_go_skills(&mut self, _: &GoSkills, window: &mut Window, cx: &mut Context<Self>) {
        if self.about_open {
            return;
        }
        self.navigate(Route::Skills, window, cx);
    }

    fn on_go_mcp(&mut self, _: &GoMcp, window: &mut Window, cx: &mut Context<Self>) {
        if self.about_open {
            return;
        }
        self.navigate(Route::Mcp, window, cx);
    }

    fn on_go_reports(&mut self, _: &GoReports, window: &mut Window, cx: &mut Context<Self>) {
        if self.about_open {
            return;
        }
        self.navigate(Route::Reports, window, cx);
    }

    fn on_go_settings(&mut self, _: &GoSettings, window: &mut Window, cx: &mut Context<Self>) {
        if self.about_open {
            return;
        }
        self.navigate(Route::Settings, window, cx);
    }

    fn on_toggle_theme(&mut self, _: &ToggleTheme, _window: &mut Window, cx: &mut Context<Self>) {
        if self.about_open {
            return;
        }
        let next = self.theme_mode.toggled();
        let _ = self.persist_theme_mode(next, cx);
    }

    fn on_close_overlay(&mut self, _: &CloseOverlay, window: &mut Window, cx: &mut Context<Self>) {
        if self.tools.confirmation().is_some() {
            self.cancel_custom_confirmation(window, cx);
        } else if self.about_open {
            self.close_about(window, cx);
        }
    }

    fn on_focus_next(&mut self, _: &FocusNext, window: &mut Window, cx: &mut Context<Self>) {
        if self.about_open {
            let target = if self.about_close_focus.is_focused(window) {
                self.about_close_icon_focus.clone()
            } else {
                self.about_close_focus.clone()
            };
            window.focus(&target, cx);
            return;
        }
        window.focus_next(cx);
    }

    fn on_focus_previous(
        &mut self,
        _: &FocusPrevious,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.about_open {
            let target = if self.about_close_focus.is_focused(window) {
                self.about_close_icon_focus.clone()
            } else {
                self.about_close_focus.clone()
            };
            window.focus(&target, cx);
            return;
        }
        window.focus_prev(cx);
    }

    fn render_sidebar(&self, theme: &Theme, compact: bool, cx: &mut Context<Self>) -> gpui::Div {
        let width = if compact {
            SIDEBAR_WIDTH - 12.0
        } else {
            SIDEBAR_WIDTH
        };
        let active_route = self.navigation.current();
        let nav = Route::ALL.into_iter().map(|route| {
            let active = route == active_route;
            let focus = &self.nav_focus[route.index()];
            nav_item(route, active, theme, focus, SHORTCUTS[route.index()]).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.navigate_from_sidebar(route, window, cx);
                },
            ))
        });

        div()
            .w(px(width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(theme.bg_sidebar)
            .border_r_1()
            .border_color(theme.border_subtle)
            .px(px(14.))
            .pt(px(20.))
            .pb(px(16.))
            .child(
                div()
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .child(brand_mark(36.0, theme))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(17.0))
                                    .line_height(px(23.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.text_primary)
                                    .child("VibeCheck"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .line_height(px(15.))
                                    .text_color(theme.text_muted)
                                    .whitespace_nowrap()
                                    .child("AI Coding 环境诊断"),
                            ),
                    ),
            )
            .child(div().h(px(26.)))
            .child(
                div()
                    .px(px(8.))
                    .pb(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .line_height(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_muted)
                            .child("导航"),
                    )
                    .child(
                        div()
                            .font(mono_font())
                            .text_size(px(9.5))
                            .text_color(theme.text_faint)
                            .child("CTRL 1–7"),
                    ),
            )
            .child(div().flex().flex_col().gap(px(4.)).children(nav))
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .child(divider(theme))
                    .child(
                        div()
                            .px(px(4.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .child(icon(IconName::Shield, 15.0, theme.accent_text))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .line_height(px(18.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_secondary)
                                            .child(format!("VibeCheck {PRODUCT_VERSION}")),
                                    ),
                            )
                            .child(badge(theme, "本地", BadgeTone::Neutral, None)),
                    )
                    .child(
                        div()
                            .px(px(4.))
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(icon(IconName::Refresh, 14.0, theme.text_muted))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(11.3))
                                    .line_height(px(17.))
                                    .text_color(theme.text_muted)
                                    .child("更新状态 · 后续版本开放"),
                            ),
                    )
                    .child(
                        button(
                            "about-open-button",
                            "关于 VibeCheck",
                            Some(IconName::Info),
                            ButtonVariant::Secondary,
                            theme,
                            Some(&self.about_focus),
                            true,
                            cx.listener(|this, _, window, cx| this.open_about(window, cx)),
                        )
                        .w_full(),
                    )
                    .child(
                        div()
                            .px(px(4.))
                            .text_size(px(10.2))
                            .line_height(px(15.))
                            .text_color(theme.text_faint)
                            .child("本地优先 · 不上传环境信息"),
                    ),
            )
    }

    fn render_topbar(&self, theme: &Theme, compact: bool, cx: &mut Context<Self>) -> gpui::Div {
        let route = self.navigation.current();
        div()
            .h(px(TOPBAR_HEIGHT))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .px(px(if compact { 24. } else { 32. }))
            .bg(theme.bg_window)
            .border_b_1()
            .border_color(theme.border_subtle)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .font(mono_font())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_faint)
                            .child("VIBECHECK"),
                    )
                    .child(div().size(px(3.)).rounded_full().bg(theme.text_faint))
                    .child(icon(route_icon(route), 15.0, theme.accent_text))
                    .child(
                        div()
                            .min_w(px(0.))
                            .text_size(px(12.5))
                            .line_height(px(19.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .truncate()
                            .child(route.label()),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(status_badge(
                        theme,
                        self.diagnostics.status_label(),
                        diagnostic_phase_tone(self.diagnostics.phase()),
                    ))
                    .child(div().w(px(1.)).h(px(20.)).bg(theme.border_subtle))
                    .child(badge(
                        theme,
                        SharedString::from(format!("v{PRODUCT_VERSION}")),
                        BadgeTone::Neutral,
                        Some(IconName::Shield),
                    ))
                    .child(icon_button(
                        "topbar-settings-button",
                        IconName::Settings,
                        "打开设置",
                        ButtonVariant::Secondary,
                        theme,
                        &self.topbar_settings_focus,
                        true,
                        cx.listener(|this, _, window, cx| {
                            this.navigate(Route::Settings, window, cx);
                            window.focus(&this.topbar_settings_focus, cx);
                            cx.notify();
                        }),
                    )),
            )
    }

    fn render_page(&self, theme: &Theme, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        match self.navigation.current() {
            Route::Dashboard => {
                let projection = DashboardProjection::from_snapshot(self.diagnostics.snapshot());
                let refs = views::dashboard::DashboardViewRefs {
                    run_full_focus: &self.dashboard_run_focus,
                    cancel_focus: &self.dashboard_cancel_focus,
                    history_refresh_focus: &self.dashboard_history_refresh_focus,
                    history_report_focus: &self.history_report_focus,
                    settings_warning_dismiss_focus: &self.settings_warning_dismiss_focus,
                };
                views::dashboard::render(
                    theme,
                    compact,
                    &self.dashboard,
                    &self.diagnostics,
                    &projection,
                    self.diagnostic_controller.checker_catalog(),
                    self.history_controller.is_some(),
                    &refs,
                    cx,
                )
            }
            Route::Environment => views::environment::render(
                theme,
                compact,
                &self.diagnostics,
                self.diagnostic_controller.checker_count(),
                &self.view_action_focus,
                cx,
            ),
            Route::Tools => {
                let refs = views::tools::ToolsViewRefs {
                    name_input: &self.tools_name_input,
                    command_input: &self.tools_command_input,
                    arguments_input: &self.tools_arguments_input,
                    run_all_focus: &self.tools_run_all_focus,
                    cancel_focus: &self.tools_cancel_focus,
                    add_focus: &self.tools_add_focus,
                    save_focus: &self.tools_save_focus,
                    form_cancel_focus: &self.tools_form_cancel_focus,
                    reload_focus: &self.tools_reload_focus,
                    custom_cancel_focus: &self.tools_custom_cancel_focus,
                };
                views::tools::render(theme, compact, &self.tools, &self.diagnostics, &refs, cx)
            }
            Route::Skills => {
                views::skills::render(theme, compact, &self.skills, &self.skills_refresh_focus, cx)
            }
            Route::Mcp => {
                let refs = views::mcp::McpViewRefs {
                    import_focus: &self.mcp_import_focus,
                    refresh_focus: &self.mcp_refresh_focus,
                    cancel_focus: &self.mcp_cancel_focus,
                };
                views::mcp::render(theme, compact, &self.mcp, &refs, cx)
            }
            Route::Reports => {
                let refs = views::reports::ReportsViewRefs {
                    scope_focus: &self.reports_scope_focus,
                    format_focus: &self.reports_format_focus,
                    custom_focus: &self.reports_custom_focus,
                    source_current_focus: &self.reports_source_current_focus,
                    history_source_focus: &self.reports_history_source_focus,
                    copy_focus: &self.reports_copy_focus,
                    export_markdown_focus: &self.reports_export_markdown_focus,
                    export_json_focus: &self.reports_export_json_focus,
                    retry_history_focus: &self.reports_retry_history_focus,
                    empty_action_focus: &self.reports_empty_action_focus,
                };
                views::reports::render(
                    theme,
                    compact,
                    &self.reports,
                    self.diagnostics.snapshot(),
                    self.dashboard.recent(),
                    self.dashboard.recent_status(),
                    self.diagnostic_controller.checker_catalog(),
                    self.history_controller.is_some(),
                    &refs,
                    cx,
                )
            }
            Route::Settings => {
                let refs = views::settings::SettingsViewRefs {
                    search_input: &self.search_input,
                    history_limit_input: &self.history_limit_input,
                    theme_dark_focus: &self.theme_dark_focus,
                    theme_light_focus: &self.theme_light_focus,
                    auto_run_focus: &self.auto_run_focus,
                    auto_save_focus: &self.auto_save_focus,
                    history_limit_save_focus: &self.history_limit_save_focus,
                    warning_dismiss_focus: &self.settings_warning_dismiss_focus,
                };
                views::settings::render(
                    theme,
                    compact,
                    &self.settings,
                    &self.settings_controller,
                    &refs,
                    cx,
                )
            }
        }
    }

    fn render_about(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let info_rows = [
            (
                IconName::Shield,
                "本地优先",
                "检查、历史与报告均在本机处理；不执行网络检查，也不上传环境信息。",
            ),
            (
                IconName::Lock,
                "不采集凭据",
                "不读取 API Key、Cookie、SSH 私钥或账号凭据。",
            ),
            (
                IconName::Info,
                "不自动修改系统",
                "诊断仅做只读检查，不自动安装软件，也不改动 PATH、注册表、MCP 配置或项目文件。",
            ),
        ]
        .into_iter()
        .map(|(icon_name, title, description)| {
            div()
                .flex()
                .items_start()
                .gap(px(11.))
                .child(
                    div()
                        .mt(px(1.))
                        .size(px(30.))
                        .flex_none()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme.accent_border)
                        .bg(theme.accent_soft)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(icon_name, 15.0, theme.accent_text)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .line_height(px(19.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .line_height(px(18.))
                                .text_color(theme.text_muted)
                                .child(description),
                        ),
                )
        });

        div()
            .id("about-backdrop")
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.overlay_scrim)
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_about(window, cx)),
            )
            .child(
                div()
                    .id("about-dialog")
                    .accessibility_id("about-dialog")
                    .role(Role::Dialog)
                    .aria_label("关于 VibeCheck")
                    .aria_description(SharedString::from(format!(
                        "VibeCheck {PRODUCT_VERSION} 产品、版本与隐私信息"
                    )))
                    .w(px(510.))
                    .overflow_hidden()
                    .rounded(px(theme.radius_xl))
                    .border_1()
                    .border_color(theme.border_strong)
                    .bg(theme.bg_card)
                    .shadow(theme.modal_shadow())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .child(
                        div()
                            .px(px(22.))
                            .py(px(18.))
                            .flex()
                            .items_center()
                            .gap(px(13.))
                            .child(brand_mark(44.0, theme))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(20.0))
                                            .line_height(px(26.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.text_primary)
                                            .child("VibeCheck"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .line_height(px(18.))
                                            .text_color(theme.text_muted)
                                            .child(format!(
                                                "版本 {PRODUCT_VERSION} · AI Coding 环境诊断"
                                            )),
                                    ),
                            )
                            .child(icon_button(
                                "about-close-icon-button",
                                IconName::Close,
                                "关闭关于窗口",
                                ButtonVariant::Ghost,
                                theme,
                                &self.about_close_icon_focus,
                                true,
                                cx.listener(|this, _, window, cx| this.close_about(window, cx)),
                            )),
                    )
                    .child(divider(theme))
                    .child(
                        div()
                            .px(px(22.))
                            .py(px(18.))
                            .flex()
                            .flex_col()
                            .gap(px(13.))
                            .child(
                                div()
                                    .font(mono_font())
                                    .text_size(px(10.5))
                                    .line_height(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.accent_text)
                                    .child("Know your environment. Start creating."),
                            )
                            .child(
                                div()
                                    .text_size(px(16.0))
                                    .line_height(px(24.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child("让 AI 编程环境检查变得简单、透明、可理解。"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                .line_height(px(20.))
                                .text_color(theme.text_secondary)
                                .child("VibeCheck 是本地优先的 AI Coding 环境诊断工具。在开始编码前了解工具、开发基础与 MCP 配置的完整性，并获得可复制的本地报告。"),
                            )
                            .child(
                                inset_panel(theme)
                                    .w_full()
                                    .p(px(14.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(11.))
                                    .children(info_rows),
                            ),
                    )
                    .child(divider(theme))
                    .child(
                        div()
                            .px(px(22.))
                            .py(px(14.))
                            .bg(theme.bg_card_alt)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(14.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(11.3))
                                    .line_height(px(17.))
                                    .text_color(theme.text_muted)
                                    .child(SharedString::from(format!(
                                        "版本 {PRODUCT_VERSION} · 自动更新检查后续版本开放"
                                    ))),
                            )
                            .child(button(
                                "about-close-button",
                                "关闭",
                                Some(IconName::Check),
                                ButtonVariant::Primary,
                                theme,
                                Some(&self.about_close_focus),
                                true,
                                cx.listener(|this, _, window, cx| this.close_about(window, cx)),
                            )),
                    ),
            )
    }
}

impl Render for RootView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_mode(self.theme_mode);
        let compact = window.viewport_size().width < px(1080.);
        let mut root = div()
            .id("vibecheck-root")
            .role(Role::Application)
            .aria_label("VibeCheck — AI Coding 环境诊断")
            .key_context("VibeCheck")
            .track_focus(&self.root_focus)
            .relative()
            .size_full()
            .flex()
            .bg(theme.bg_window)
            .text_color(theme.text_primary)
            .font(sans_font())
            .on_action(cx.listener(Self::on_go_dashboard))
            .on_action(cx.listener(Self::on_go_environment))
            .on_action(cx.listener(Self::on_go_tools))
            .on_action(cx.listener(Self::on_go_skills))
            .on_action(cx.listener(Self::on_go_mcp))
            .on_action(cx.listener(Self::on_go_reports))
            .on_action(cx.listener(Self::on_go_settings))
            .on_action(cx.listener(Self::on_toggle_theme))
            .on_action(cx.listener(Self::on_close_overlay))
            .on_action(cx.listener(Self::on_focus_next))
            .on_action(cx.listener(Self::on_focus_previous))
            .child(
                div()
                    .id("sidebar-navigation")
                    .role(Role::Navigation)
                    .aria_label("主导航")
                    .h_full()
                    .flex_none()
                    .child(self.render_sidebar(&theme, compact, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .flex()
                    .flex_col()
                    .bg(theme.bg_content)
                    .child(self.render_topbar(&theme, compact, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h(px(0.))
                            .min_w(px(0.))
                            .w_full()
                            .overflow_hidden()
                            .child(self.render_page(&theme, compact, cx)),
                    ),
            );
        if self.about_open {
            root = root.child(self.render_about(&theme, cx));
        }
        if let Some(confirmation) = self.tools.confirmation().cloned() {
            root = root.child(views::tools::render_custom_confirmation(
                &theme,
                &confirmation,
                &self.tools_confirm_cancel_focus,
                &self.tools_confirm_accept_focus,
                cx,
            ));
        }
        root
    }
}
