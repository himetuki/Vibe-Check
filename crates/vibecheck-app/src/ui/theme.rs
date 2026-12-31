//! VibeCheck semantic design tokens.
//!
//! Both appearances expose the same field names so every control derives its
//! colors from one theme value. Brand colors stay stable; surfaces, borders
//! and text contrast are derived for the light appearance.

use gpui::{BoxShadow, Font, FontFallbacks, Hsla, px, rgb};

use crate::controller::ThemeMode;

pub const FONT_SANS: &str = "Microsoft YaHei UI";
pub const FONT_MONO: &str = "Cascadia Code";
pub const FONT_SANS_FALLBACKS: [&str; 2] = ["Segoe UI Variable Text", "Segoe UI"];
pub const FONT_MONO_FALLBACKS: [&str; 2] = ["Cascadia Mono", "Consolas"];

pub const SPACE_1: f32 = 4.0;
pub const SPACE_2: f32 = 8.0;
pub const SPACE_3: f32 = 12.0;
pub const SPACE_4: f32 = 16.0;
pub const SPACE_5: f32 = 20.0;
pub const SPACE_6: f32 = 24.0;
pub const SPACE_7: f32 = 28.0;
pub const SPACE_8: f32 = 32.0;

pub const RADIUS_SM: f32 = 8.0;
pub const RADIUS_MD: f32 = 10.0;
pub const RADIUS_LG: f32 = 12.0;
pub const RADIUS_XL: f32 = 16.0;

pub const CONTROL_HEIGHT: f32 = 38.0;
pub const TOPBAR_HEIGHT: f32 = 64.0;
pub const SIDEBAR_WIDTH: f32 = 236.0;

/// A complete brush and metric set for one appearance.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub mode: ThemeMode,

    // Surfaces.
    pub bg_window: Hsla,
    pub bg_sidebar: Hsla,
    pub bg_content: Hsla,
    pub bg_card: Hsla,
    pub bg_card_alt: Hsla,
    pub bg_elevated: Hsla,
    pub bg_input: Hsla,
    pub bg_input_focus: Hsla,
    pub bg_input_disabled: Hsla,
    pub bg_control: Hsla,
    pub bg_control_hover: Hsla,
    pub bg_control_pressed: Hsla,
    pub bg_control_disabled: Hsla,
    pub bg_badge_neutral: Hsla,
    pub hero_start: Hsla,
    pub hero_end: Hsla,
    pub hero_border: Hsla,

    // Brand and semantic statuses.
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_pressed: Hsla,
    pub accent_soft: Hsla,
    pub accent_soft_hover: Hsla,
    pub accent_border: Hsla,
    pub accent_text: Hsla,
    pub text_on_accent: Hsla,
    pub warning: Hsla,
    pub warning_text: Hsla,
    pub warning_soft: Hsla,
    pub warning_border: Hsla,
    pub danger: Hsla,
    pub danger_hover: Hsla,
    pub danger_text: Hsla,
    pub danger_soft: Hsla,
    pub danger_border: Hsla,
    pub info: Hsla,
    pub info_text: Hsla,
    pub info_soft: Hsla,
    pub info_border: Hsla,

    // Text.
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub text_faint: Hsla,
    pub text_disabled: Hsla,

    // Lines, focus and navigation.
    pub border: Hsla,
    pub border_subtle: Hsla,
    pub border_strong: Hsla,
    pub border_focus: Hsla,
    pub focus_ring: Hsla,
    pub selection: Hsla,
    pub nav_hover_bg: Hsla,
    pub nav_active_bg: Hsla,
    pub nav_active_border: Hsla,
    pub nav_active_text: Hsla,

    // Floating layers and effects.
    pub overlay_scrim: Hsla,
    pub shadow_color: Hsla,

    // Shared typography and geometry tokens.
    pub font_sans: &'static str,
    pub font_mono: &'static str,
    pub radius_sm: f32,
    pub radius_md: f32,
    pub radius_lg: f32,
    pub radius_xl: f32,
    pub control_height: f32,
}

impl Theme {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::dark(),
            ThemeMode::Light => Self::light(),
        }
    }

    pub fn mode(&self) -> ThemeMode {
        self.mode
    }

    pub fn is_dark(&self) -> bool {
        self.mode.is_dark()
    }

    pub fn card_shadow(&self) -> Vec<BoxShadow> {
        if self.is_dark() {
            vec![
                BoxShadow::new(px(0.), px(10.), self.shadow_color).blur_radius(px(28.)),
                BoxShadow::new(px(0.), px(1.), self.shadow_color.opacity(0.5)).blur_radius(px(2.)),
            ]
        } else {
            vec![
                BoxShadow::new(px(0.), px(6.), self.shadow_color).blur_radius(px(18.)),
                BoxShadow::new(px(0.), px(1.), self.shadow_color.opacity(0.55)).blur_radius(px(2.)),
            ]
        }
    }

    pub fn focus_ring_shadow(&self) -> Vec<BoxShadow> {
        vec![BoxShadow::new(px(0.), px(0.), self.focus_ring).spread_radius(px(3.))]
    }

    pub fn modal_shadow(&self) -> Vec<BoxShadow> {
        vec![
            BoxShadow::new(px(0.), px(24.), self.shadow_color).blur_radius(px(64.)),
            BoxShadow::new(px(0.), px(4.), self.shadow_color).blur_radius(px(12.)),
        ]
    }

    pub fn dark() -> Self {
        let accent = color(0x10B981);
        Self {
            mode: ThemeMode::Dark,
            bg_window: color(0x111827),
            bg_sidebar: color(0x0C1423),
            bg_content: color(0x111827),
            bg_card: color(0x1F2937),
            bg_card_alt: color(0x172235),
            bg_elevated: color(0x243247),
            bg_input: color(0x0F172A),
            bg_input_focus: color(0x101D31),
            bg_input_disabled: color(0x151F2E),
            bg_control: color(0x1A2638),
            bg_control_hover: color(0x24354D),
            bg_control_pressed: color(0x0F2F29),
            bg_control_disabled: color(0x172132),
            bg_badge_neutral: color(0x263448),
            hero_start: color(0x142A2A),
            hero_end: color(0x172136),
            hero_border: alpha(0x34D399, 0.20),
            accent,
            accent_hover: color(0x34D399),
            accent_pressed: color(0x059669),
            accent_soft: accent.opacity(0.13),
            accent_soft_hover: accent.opacity(0.20),
            accent_border: accent.opacity(0.36),
            accent_text: color(0x6EE7B7),
            text_on_accent: color(0x04251C),
            warning: color(0xF59E0B),
            warning_text: color(0xFCD34D),
            warning_soft: color(0xF59E0B).opacity(0.12),
            warning_border: color(0xF59E0B).opacity(0.34),
            danger: color(0xEF4444),
            danger_hover: color(0xF87171),
            danger_text: color(0xFCA5A5),
            danger_soft: color(0xEF4444).opacity(0.12),
            danger_border: color(0xEF4444).opacity(0.36),
            info: color(0x60A5FA),
            info_text: color(0x93C5FD),
            info_soft: color(0x60A5FA).opacity(0.12),
            info_border: color(0x60A5FA).opacity(0.32),
            text_primary: color(0xF8FAFC),
            text_secondary: color(0xCBD5E1),
            text_muted: color(0x94A3B8),
            text_faint: color(0x64748B),
            text_disabled: color(0x64748B),
            border: color(0x2C3A4F),
            border_subtle: alpha(0x94A3B8, 0.13),
            border_strong: color(0x42536C),
            border_focus: color(0x34D399),
            focus_ring: color(0x34D399).opacity(0.24),
            selection: accent.opacity(0.34),
            nav_hover_bg: color(0x162338),
            nav_active_bg: color(0x11312D),
            nav_active_border: accent.opacity(0.35),
            nav_active_text: color(0xECFDF5),
            overlay_scrim: color(0x020617).opacity(0.74),
            shadow_color: color(0x020617).opacity(0.32),
            font_sans: FONT_SANS,
            font_mono: FONT_MONO,
            radius_sm: RADIUS_SM,
            radius_md: RADIUS_MD,
            radius_lg: RADIUS_LG,
            radius_xl: RADIUS_XL,
            control_height: CONTROL_HEIGHT,
        }
    }

    pub fn light() -> Self {
        let accent = color(0x10B981);
        Self {
            mode: ThemeMode::Light,
            bg_window: color(0xF4F7FB),
            bg_sidebar: color(0xFFFFFF),
            bg_content: color(0xF4F7FB),
            bg_card: color(0xFFFFFF),
            bg_card_alt: color(0xF8FAFC),
            bg_elevated: color(0xFFFFFF),
            bg_input: color(0xFFFFFF),
            bg_input_focus: color(0xFFFFFF),
            bg_input_disabled: color(0xF1F5F9),
            bg_control: color(0xFFFFFF),
            bg_control_hover: color(0xF1F5F9),
            bg_control_pressed: color(0xE2E8F0),
            bg_control_disabled: color(0xF1F5F9),
            bg_badge_neutral: color(0xF1F5F9),
            hero_start: color(0xE9FBF3),
            hero_end: color(0xEFF8FF),
            hero_border: color(0x10B981).opacity(0.24),
            accent,
            accent_hover: color(0x059669),
            accent_pressed: color(0x047857),
            accent_soft: color(0x10B981).opacity(0.10),
            accent_soft_hover: color(0x10B981).opacity(0.16),
            accent_border: color(0x10B981).opacity(0.34),
            accent_text: color(0x047857),
            text_on_accent: color(0x04251C),
            warning: color(0xF59E0B),
            warning_text: color(0x92400E),
            warning_soft: color(0xFEF3C7),
            warning_border: color(0xFCD34D),
            danger: color(0xEF4444),
            danger_hover: color(0xDC2626),
            danger_text: color(0xB91C1C),
            danger_soft: color(0xFEE2E2),
            danger_border: color(0xFCA5A5),
            info: color(0x2563EB),
            info_text: color(0x1D4ED8),
            info_soft: color(0xEFF6FF),
            info_border: color(0xBFDBFE),
            text_primary: color(0x0F172A),
            text_secondary: color(0x334155),
            text_muted: color(0x475569),
            text_faint: color(0x64748B),
            text_disabled: color(0x94A3B8),
            border: color(0xD9E2ED),
            border_subtle: color(0xE2E8F0),
            border_strong: color(0xC2CEDC),
            border_focus: color(0x059669),
            focus_ring: color(0x10B981).opacity(0.22),
            selection: color(0x10B981).opacity(0.24),
            nav_hover_bg: color(0xF1F5F9),
            nav_active_bg: color(0xECFDF5),
            nav_active_border: color(0xA7F3D0),
            nav_active_text: color(0x065F46),
            overlay_scrim: color(0x0F172A).opacity(0.46),
            shadow_color: color(0x0F172A).opacity(0.12),
            font_sans: FONT_SANS,
            font_mono: FONT_MONO,
            radius_sm: RADIUS_SM,
            radius_md: RADIUS_MD,
            radius_lg: RADIUS_LG,
            radius_xl: RADIUS_XL,
            control_height: CONTROL_HEIGHT,
        }
    }
}

fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn alpha(hex: u32, opacity: f32) -> Hsla {
    rgb(hex).opacity(opacity).into()
}

/// Microsoft YaHei UI with installed system sans fallbacks.
pub fn sans_font() -> Font {
    Font {
        family: FONT_SANS.into(),
        fallbacks: Some(FontFallbacks::from_fonts(
            FONT_SANS_FALLBACKS
                .iter()
                .map(|family| (*family).to_owned())
                .collect(),
        )),
        ..Default::default()
    }
}

/// Cascadia Code with Cascadia Mono / Consolas fallbacks.
pub fn mono_font() -> Font {
    Font {
        family: FONT_MONO.into(),
        fallbacks: Some(FontFallbacks::from_fonts(
            FONT_MONO_FALLBACKS
                .iter()
                .map(|family| (*family).to_owned())
                .collect(),
        )),
        ..Default::default()
    }
}
