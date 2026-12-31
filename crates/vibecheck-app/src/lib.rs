//! VibeCheck desktop application library.
//!
//! Pure navigation/theme/text state is kept separate from the GPUI render
//! layer so the shell contracts can be verified without a GPU.

pub mod app_paths;
pub mod bootstrap;
pub mod controller;
pub mod logging;
pub mod ui;

pub const PRODUCT_NAME: &str = "VibeCheck";
pub const PRODUCT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Starts the native GPUI desktop shell.
pub fn run() {
    ui::shell::run();
}
