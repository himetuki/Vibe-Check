//! Monochrome vector icons embedded in the executable.
//!
//! GPUI renders these as alpha masks tinted by the element's text color, so a
//! single white-stroke SVG follows hover, active and light/dark theme colors.

use std::borrow::Cow;

use gpui::prelude::*;
use gpui::{AssetSource, Hsla, Result as GpuiResult, SharedString, Svg, px, svg};

const ICON_BYTES: &[(&str, &[u8])] = &[
    (
        "icons/dashboard.svg",
        include_bytes!("../../../../assets/icons/dashboard.svg"),
    ),
    (
        "icons/environment.svg",
        include_bytes!("../../../../assets/icons/environment.svg"),
    ),
    (
        "icons/tools.svg",
        include_bytes!("../../../../assets/icons/tools.svg"),
    ),
    (
        "icons/skills.svg",
        include_bytes!("../../../../assets/icons/skills.svg"),
    ),
    (
        "icons/mcp.svg",
        include_bytes!("../../../../assets/icons/mcp.svg"),
    ),
    (
        "icons/reports.svg",
        include_bytes!("../../../../assets/icons/reports.svg"),
    ),
    (
        "icons/settings.svg",
        include_bytes!("../../../../assets/icons/settings.svg"),
    ),
    (
        "icons/refresh.svg",
        include_bytes!("../../../../assets/icons/refresh.svg"),
    ),
    (
        "icons/copy.svg",
        include_bytes!("../../../../assets/icons/copy.svg"),
    ),
    (
        "icons/external_link.svg",
        include_bytes!("../../../../assets/icons/external_link.svg"),
    ),
    (
        "icons/check.svg",
        include_bytes!("../../../../assets/icons/check.svg"),
    ),
    (
        "icons/arrow_right.svg",
        include_bytes!("../../../../assets/icons/arrow_right.svg"),
    ),
    (
        "icons/info.svg",
        include_bytes!("../../../../assets/icons/info.svg"),
    ),
    (
        "icons/shield.svg",
        include_bytes!("../../../../assets/icons/shield.svg"),
    ),
    (
        "icons/lock.svg",
        include_bytes!("../../../../assets/icons/lock.svg"),
    ),
    (
        "icons/alert.svg",
        include_bytes!("../../../../assets/icons/alert.svg"),
    ),
    (
        "icons/search.svg",
        include_bytes!("../../../../assets/icons/search.svg"),
    ),
    (
        "icons/moon.svg",
        include_bytes!("../../../../assets/icons/moon.svg"),
    ),
    (
        "icons/sun.svg",
        include_bytes!("../../../../assets/icons/sun.svg"),
    ),
    (
        "icons/close.svg",
        include_bytes!("../../../../assets/icons/close.svg"),
    ),
    (
        "icons/clock.svg",
        include_bytes!("../../../../assets/icons/clock.svg"),
    ),
];

/// Asset source passed to `gpui_platform::application().with_assets(...)`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> GpuiResult<Option<Cow<'static, [u8]>>> {
        Ok(ICON_BYTES
            .iter()
            .find_map(|(name, bytes)| (*name == path).then_some(Cow::Borrowed(*bytes))))
    }

    fn list(&self, path: &str) -> GpuiResult<Vec<SharedString>> {
        if path == "icons" || path == "icons/" {
            return Ok(ICON_BYTES
                .iter()
                .map(|(name, _)| SharedString::from(name.trim_start_matches("icons/")))
                .collect());
        }
        if path.is_empty() || path == "/" {
            return Ok(vec![SharedString::from("icons")]);
        }
        Ok(Vec::new())
    }
}

/// Named icons available to every VibeCheck view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconName {
    Dashboard,
    Environment,
    Tools,
    Skills,
    Mcp,
    Reports,
    Settings,
    Refresh,
    Copy,
    ExternalLink,
    Check,
    ArrowRight,
    Info,
    Shield,
    Lock,
    Alert,
    Search,
    Moon,
    Sun,
    Close,
    Clock,
}

impl IconName {
    pub const ALL: [Self; 21] = [
        Self::Dashboard,
        Self::Environment,
        Self::Tools,
        Self::Skills,
        Self::Mcp,
        Self::Reports,
        Self::Settings,
        Self::Refresh,
        Self::Copy,
        Self::ExternalLink,
        Self::Check,
        Self::ArrowRight,
        Self::Info,
        Self::Shield,
        Self::Lock,
        Self::Alert,
        Self::Search,
        Self::Moon,
        Self::Sun,
        Self::Close,
        Self::Clock,
    ];

    /// Asset path passed to GPUI's `svg().path(...)`.
    pub const fn path(self) -> &'static str {
        match self {
            Self::Dashboard => "icons/dashboard.svg",
            Self::Environment => "icons/environment.svg",
            Self::Tools => "icons/tools.svg",
            Self::Skills => "icons/skills.svg",
            Self::Mcp => "icons/mcp.svg",
            Self::Reports => "icons/reports.svg",
            Self::Settings => "icons/settings.svg",
            Self::Refresh => "icons/refresh.svg",
            Self::Copy => "icons/copy.svg",
            Self::ExternalLink => "icons/external_link.svg",
            Self::Check => "icons/check.svg",
            Self::ArrowRight => "icons/arrow_right.svg",
            Self::Info => "icons/info.svg",
            Self::Shield => "icons/shield.svg",
            Self::Lock => "icons/lock.svg",
            Self::Alert => "icons/alert.svg",
            Self::Search => "icons/search.svg",
            Self::Moon => "icons/moon.svg",
            Self::Sun => "icons/sun.svg",
            Self::Close => "icons/close.svg",
            Self::Clock => "icons/clock.svg",
        }
    }
}

/// Creates a tinted vector icon with a fixed square footprint.
pub fn icon(name: IconName, size: f32, color: Hsla) -> Svg {
    svg()
        .path(name.path())
        .size(px(size))
        .text_color(color)
        .flex_none()
}
