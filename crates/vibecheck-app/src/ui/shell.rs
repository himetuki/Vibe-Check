//! Native GPUI application entry and main-window geometry.

use gpui::{
    App, AppContext as _, Bounds, QuitMode, SharedString, TitlebarOptions, WindowBounds,
    WindowOptions, px, size,
};
use gpui_platform::application;

use crate::PRODUCT_NAME;
use crate::app_paths::AppPaths;
use crate::logging::AppLogger;
use crate::ui::assets::Assets;
use crate::ui::root::{RootView, bind_shell_keys};

pub const WINDOW_TITLE: &str = PRODUCT_NAME;
pub const INITIAL_WINDOW_WIDTH: f32 = 1200.0;
pub const INITIAL_WINDOW_HEIGHT: f32 = 780.0;
pub const MIN_WINDOW_WIDTH: f32 = 900.0;
pub const MIN_WINDOW_HEIGHT: f32 = 620.0;
pub const MIN_USABLE_WIDTH: f32 = 900.0;

/// Static geometry contract checked without launching a GPU window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowSpec {
    pub title: &'static str,
    pub initial_width: f32,
    pub initial_height: f32,
    pub min_width: f32,
    pub min_height: f32,
    pub resizable: bool,
}

pub const WINDOW_SPEC: WindowSpec = WindowSpec {
    title: WINDOW_TITLE,
    initial_width: INITIAL_WINDOW_WIDTH,
    initial_height: INITIAL_WINDOW_HEIGHT,
    min_width: MIN_WINDOW_WIDTH,
    min_height: MIN_WINDOW_HEIGHT,
    resizable: true,
};

/// Builds the real native window options used by the application entry.
pub fn main_window_options(cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(
        None,
        size(
            px(WINDOW_SPEC.initial_width),
            px(WINDOW_SPEC.initial_height),
        ),
        cx,
    );
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(SharedString::from(WINDOW_SPEC.title)),
            ..Default::default()
        }),
        focus: true,
        show: true,
        is_resizable: WINDOW_SPEC.resizable,
        is_minimizable: true,
        window_min_size: Some(size(px(WINDOW_SPEC.min_width), px(WINDOW_SPEC.min_height))),
        ..Default::default()
    }
}

fn initialize_logging() -> Result<AppLogger, String> {
    let paths = AppPaths::from_process();
    paths
        .ensure_directories()
        .map_err(|error| format!("VibeCheck 无法准备本地运行目录：{error}"))?;
    AppLogger::open(&paths.log_file())
        .map_err(|error| format!("VibeCheck 无法初始化本地日志：{error}"))
}

/// Runs the native VibeCheck window on GPUI's Windows backend.
///
/// Kept as the only binary entry point so tests can import the library
/// without creating windows, processes, or GPU resources.
pub fn run() {
    let logger = match initialize_logging() {
        Ok(logger) => logger,
        Err(message) => {
            eprintln!("{message}");
            return;
        }
    };
    logger.info("shell_starting");
    let launch_logger = logger.clone();

    application()
        .with_assets(Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            bind_shell_keys(cx);
            let window_logger = launch_logger.clone();
            let opening = cx.open_window(main_window_options(cx), move |window, cx| {
                cx.new(|cx| RootView::new(window, window_logger, cx))
            });
            let opened_logger = launch_logger.clone();
            cx.spawn(async move |cx| match opening.await {
                Ok(handle) => {
                    opened_logger.info("main_window_opened");
                    // `open_window` draws the first frame before resolving.
                    // Dispatch the optional automatic diagnostics only now,
                    // never during window/root construction.
                    if handle
                        .update(cx, |root, _window, cx| root.on_window_ready(cx))
                        .is_err()
                    {
                        opened_logger.error("main_window_startup_hook_failed");
                    }
                    let _ = cx.update(|cx| cx.activate(true));
                }
                Err(_) => {
                    opened_logger.error("main_window_open_failed");
                    eprintln!("VibeCheck 无法创建主窗口，请检查桌面图形环境后重试。");
                    let _ = cx.update(|cx| cx.quit());
                }
            })
            .detach();
            launch_logger.info("main_window_requested");
            cx.activate(true);
        });
    logger.info("shell_stopped");
}
