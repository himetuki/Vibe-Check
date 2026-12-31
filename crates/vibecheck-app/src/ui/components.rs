//! Reusable GPUI building blocks used by the shell and every route view.
//!
//! Interactive components accept a `FocusHandle` so keyboard focus is visible
//! and Tab navigation can reach them through GPUI's rendered tab-stop list.

use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, FocusHandle, FontWeight, Hsla, IntoElement, Role, SharedString, Stateful,
    Window, div, linear_color_stop, linear_gradient, px, rgb,
};

use crate::controller::Route;
use crate::ui::assets::{IconName, icon};
use crate::ui::theme::{SPACE_2, SPACE_3, SPACE_4, Theme, mono_font, sans_font};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeTone {
    Neutral,
    Accent,
    Warning,
    Danger,
    Info,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

pub(crate) fn tone_colors(theme: &Theme, tone: BadgeTone) -> (Hsla, Hsla, Hsla) {
    // (background, foreground, border)
    match tone {
        BadgeTone::Neutral => (theme.bg_badge_neutral, theme.text_secondary, theme.border),
        BadgeTone::Accent => (theme.accent_soft, theme.accent_text, theme.accent_border),
        BadgeTone::Warning => (theme.warning_soft, theme.warning_text, theme.warning_border),
        BadgeTone::Danger => (theme.danger_soft, theme.danger_text, theme.danger_border),
        BadgeTone::Info => (theme.info_soft, theme.info_text, theme.info_border),
    }
}

/// A compact tinted status label. A dot or icon ensures status is not conveyed
/// by color alone.
pub fn badge(
    theme: &Theme,
    label: impl Into<SharedString>,
    tone: BadgeTone,
    icon_name: Option<IconName>,
) -> Div {
    let (background, foreground, border) = tone_colors(theme, tone);
    let label = label.into();
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded_full()
        .border_1()
        .border_color(border)
        .bg(background)
        .px(px(10.))
        .py(px(4.))
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .line_height(px(17.))
        .text_color(foreground)
        .whitespace_nowrap()
        .when_some(icon_name, |this, icon_name| {
            this.child(icon(icon_name, 13.0, foreground))
        })
        .child(label)
}

/// Status pill with a visible dot, used for honest waiting / offline states.
pub fn status_badge(theme: &Theme, label: impl Into<SharedString>, tone: BadgeTone) -> Div {
    let (background, foreground, border) = tone_colors(theme, tone);
    let label = label.into();
    let dot_color = match tone {
        BadgeTone::Accent => theme.accent,
        BadgeTone::Warning => theme.warning,
        BadgeTone::Danger => theme.danger,
        BadgeTone::Info => theme.info,
        BadgeTone::Neutral => theme.text_muted,
    };
    div()
        .flex()
        .items_center()
        .gap(px(7.))
        .rounded_full()
        .border_1()
        .border_color(border)
        .bg(background)
        .px(px(11.))
        .py(px(5.))
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .line_height(px(18.))
        .text_color(foreground)
        .whitespace_nowrap()
        .child(div().size(px(6.)).rounded_full().bg(dot_color))
        .child(label)
}

/// Standard slate card. Callers add padding and content.
pub fn card(theme: &Theme) -> Div {
    div()
        .bg(theme.bg_card)
        .border_1()
        .border_color(theme.border)
        .rounded(px(theme.radius_lg))
        .shadow(theme.card_shadow())
}

/// Quiet nested surface for code previews, scope lists and muted blocks.
pub fn inset_panel(theme: &Theme) -> Div {
    div()
        .bg(theme.bg_card_alt)
        .border_1()
        .border_color(theme.border_subtle)
        .rounded(px(theme.radius_md))
}

/// Square icon well with semantic tint.
pub fn icon_well(theme: &Theme, icon_name: IconName, tone: BadgeTone, size: f32) -> Div {
    let (background, foreground, border) = tone_colors(theme, tone);
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(if size >= 44.0 { 13.0 } else { 10.0 }))
        .bg(background)
        .border_1()
        .border_color(border)
        .child(icon(icon_name, (size * 0.48).clamp(16.0, 24.0), foreground))
}

/// Monochrome shield check used as the VibeCheck product mark.
pub fn brand_mark(size: f32, theme: &Theme) -> Div {
    let ring = vec![
        gpui::BoxShadow::new(
            px(0.),
            px(5.),
            theme
                .accent
                .opacity(if theme.is_dark() { 0.22 } else { 0.16 }),
        )
        .blur_radius(px(16.)),
    ];
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(size * 0.29))
        .border_1()
        .border_color(theme.accent_hover.opacity(0.55))
        .bg(linear_gradient(
            135.,
            linear_color_stop(theme.accent_hover, 0.0),
            linear_color_stop(theme.accent_pressed, 1.0),
        ))
        .shadow(ring)
        .child(icon(IconName::Shield, size * 0.56, rgb(0x04251C).into()))
}

/// Small uppercase monospace label used above headings.
pub fn eyebrow(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .font(mono_font())
        .text_size(px(11.0))
        .line_height(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.accent_text)
        .child(text.into())
}

/// Page heading with a restrained accent rule, title and one-line purpose.
pub fn page_header(
    theme: &Theme,
    eyebrow_text: impl Into<SharedString>,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(7.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_2))
                .child(div().w(px(18.)).h(px(2.)).rounded_full().bg(theme.accent))
                .child(eyebrow(theme, eyebrow_text)),
        )
        .child(
            div()
                .text_size(px(28.0))
                .line_height(px(36.))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.text_primary)
                .child(title.into()),
        )
        .child(
            div()
                .max_w(px(720.))
                .text_size(px(13.5))
                .line_height(px(22.))
                .text_color(theme.text_secondary)
                .child(description.into()),
        )
}

pub fn section_title(theme: &Theme, title: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(15.0))
        .line_height(px(22.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text_primary)
        .child(title.into())
}

pub fn divider(theme: &Theme) -> Div {
    div().w_full().h(px(1.)).bg(theme.border_subtle)
}

/// Label + optional hint row used inside settings and form examples.
pub fn field_label(
    theme: &Theme,
    label: impl Into<SharedString>,
    hint: Option<&'static str>,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(SPACE_2))
        .child(
            div()
                .text_size(px(13.0))
                .line_height(px(20.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_primary)
                .child(label.into()),
        )
        .when_some(hint, |this, hint| {
            this.child(
                div()
                    .font(mono_font())
                    .text_size(px(10.5))
                    .text_color(theme.text_muted)
                    .child(hint),
            )
        })
}

/// Tinted informational / warning strip.
pub fn callout(
    theme: &Theme,
    tone: BadgeTone,
    icon_name: IconName,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
) -> Div {
    let (background, foreground, border) = tone_colors(theme, tone);
    div()
        .w_full()
        .flex()
        .items_start()
        .gap(px(SPACE_3))
        .rounded(px(theme.radius_md))
        .border_1()
        .border_color(border)
        .bg(background)
        .px(px(SPACE_4))
        .py(px(SPACE_3))
        .child(
            div()
                .mt(px(1.))
                .flex_none()
                .child(icon(icon_name, 18.0, foreground)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w(px(0.))
                .child(
                    div()
                        .text_size(px(13.0))
                        .line_height(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(foreground)
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(19.))
                        .text_color(theme.text_secondary)
                        .child(body.into()),
                ),
        )
}

/// Full-size vertical scroll container used by every page body.
pub fn scrollable_page(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .size_full()
        .min_w(px(0.))
        .overflow_hidden()
        .overflow_y_scroll()
        .scrollbar_width(px(8.))
}

/// Responsive page padding applied inside a scrollable route.
pub fn page_body(compact: bool) -> Div {
    let horizontal = if compact { 24.0 } else { 32.0 };
    div()
        .w_full()
        .min_w(px(0.))
        .px(px(horizontal))
        .pt(px(if compact { 22.0 } else { 26.0 }))
        .pb(px(32.0))
        .flex()
        .flex_col()
        .gap(px(if compact { 18.0 } else { 22.0 }))
}

/// Shared button builder with visible hover, pressed, disabled and focus states.
pub fn button<F, I>(
    id: I,
    label: impl Into<SharedString>,
    icon_name: Option<IconName>,
    variant: ButtonVariant,
    theme: &Theme,
    focus: Option<&FocusHandle>,
    enabled: bool,
    on_click: F,
) -> Stateful<Div>
where
    F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    I: Into<SharedString> + Clone,
{
    let label = label.into();
    let id: SharedString = id.into();
    let (background, foreground, border, hover_bg, hover_fg, hover_border, active_bg) =
        match variant {
            ButtonVariant::Primary => (
                theme.accent,
                theme.text_on_accent,
                theme.accent,
                theme.accent_hover,
                theme.text_on_accent,
                theme.accent_hover,
                theme.accent_pressed,
            ),
            ButtonVariant::Secondary => (
                theme.bg_control,
                theme.text_primary,
                theme.border_strong,
                theme.bg_control_hover,
                theme.text_primary,
                theme.accent_border,
                theme.bg_control_pressed,
            ),
            ButtonVariant::Ghost => (
                theme.bg_control.opacity(0.0),
                theme.text_secondary,
                theme.border.opacity(0.0),
                theme.bg_control_hover,
                theme.text_primary,
                theme.border_subtle,
                theme.bg_control_pressed,
            ),
            ButtonVariant::Danger => (
                theme.danger_soft,
                theme.danger_text,
                theme.danger_border,
                theme.danger,
                rgb(0xFFFFFF).into(),
                theme.danger_hover,
                theme.danger_hover,
            ),
        };

    let base = div()
        .id(id.clone())
        .accessibility_id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .h(px(theme.control_height))
        .px(px(15.))
        .rounded(px(theme.radius_sm))
        .border_1()
        .border_color(border)
        .bg(background)
        .text_size(px(13.0))
        .line_height(px(20.))
        .font(sans_font())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(foreground)
        .whitespace_nowrap()
        .when_some(icon_name, |this, icon_name| {
            this.child(icon(icon_name, 16.0, foreground))
        })
        .child(label);

    if enabled {
        let focused_border = theme.border_focus;
        let focus_ring = theme.focus_ring_shadow();
        base.cursor_pointer()
            .tab_stop(true)
            .when_some(focus, |this, focus| {
                this.track_focus(focus)
                    .focus(move |style| style.border_color(focused_border).shadow(focus_ring))
            })
            .hover(move |style| {
                style
                    .bg(hover_bg)
                    .text_color(hover_fg)
                    .border_color(hover_border)
            })
            .active(move |style| style.bg(active_bg).border_color(hover_border))
            .on_click(on_click)
    } else {
        base.bg(theme.bg_control_disabled)
            .border_color(theme.border_subtle)
            .text_color(theme.text_disabled)
            .cursor_not_allowed()
            .tab_stop(false)
    }
}

/// Square icon-only action for the toolbar, with an accessible label.
pub fn icon_button<F>(
    id: &'static str,
    icon_name: IconName,
    aria_label: &'static str,
    variant: ButtonVariant,
    theme: &Theme,
    focus: &FocusHandle,
    enabled: bool,
    on_click: F,
) -> Stateful<Div>
where
    F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
{
    let base = button(
        id,
        "",
        Some(icon_name),
        variant,
        theme,
        Some(focus),
        enabled,
        on_click,
    )
    .w(px(theme.control_height))
    .px(px(0.))
    .aria_label(aria_label)
    .aria_description(aria_label);
    base
}

/// One fixed-order sidebar navigation item. Attach `on_click` at the call site.
pub fn nav_item(
    route: Route,
    active: bool,
    theme: &Theme,
    focus: &FocusHandle,
    shortcut: &'static str,
) -> Stateful<Div> {
    let (background, foreground, icon_color, border, indicator, hover_bg, hover_border) = if active
    {
        (
            theme.nav_active_bg,
            theme.nav_active_text,
            theme.accent_text,
            theme.nav_active_border,
            theme.accent,
            theme.accent_soft_hover,
            theme.nav_active_border,
        )
    } else {
        (
            theme.nav_hover_bg.opacity(0.0),
            theme.text_secondary,
            theme.text_muted,
            theme.border.opacity(0.0),
            theme.accent.opacity(0.0),
            theme.nav_hover_bg,
            theme.border_subtle,
        )
    };
    let focused_border = theme.border_focus;
    let focus_ring = theme.focus_ring_shadow();

    div()
        .id(("nav-item", route.index()))
        .accessibility_id(SharedString::from(format!("nav-{}", route.slug())))
        .role(Role::Tab)
        .aria_label(route.label())
        .aria_description(SharedString::from(format!(
            "{}，快捷键 {}",
            route.label(),
            shortcut
        )))
        .aria_selected(active)
        .aria_position_in_set(route.index() + 1)
        .aria_size_of_set(Route::ALL.len())
        .w_full()
        .h(px(46.))
        .px(px(11.))
        .flex()
        .items_center()
        .gap(px(10.))
        .rounded(px(theme.radius_md))
        .border_1()
        .border_color(border)
        .bg(background)
        .text_color(foreground)
        .cursor_pointer()
        .tab_stop(true)
        .track_focus(focus)
        .focus(move |style| style.border_color(focused_border).shadow(focus_ring))
        .hover(move |style| style.bg(hover_bg).border_color(hover_border))
        .active(|style| style.opacity(0.86))
        .child(
            div()
                .w(px(3.))
                .h(px(20.))
                .rounded_full()
                .bg(indicator)
                .flex_none(),
        )
        .child(icon(route_icon(route), 19.0, icon_color))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(13.5))
                .line_height(px(20.))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .truncate()
                .child(route.label()),
        )
}

pub fn route_icon(route: Route) -> IconName {
    match route {
        Route::Dashboard => IconName::Dashboard,
        Route::Environment => IconName::Environment,
        Route::Tools => IconName::Tools,
        Route::Skills => IconName::Skills,
        Route::Mcp => IconName::Mcp,
        Route::Reports => IconName::Reports,
        Route::Settings => IconName::Settings,
    }
}

/// Code-styled label chip for technical terms.
pub fn code_chip(theme: &Theme, label: impl Into<SharedString>, tone: BadgeTone) -> Div {
    let (background, foreground, border) = tone_colors(theme, tone);
    div()
        .rounded(px(6.))
        .border_1()
        .border_color(border)
        .bg(background)
        .px(px(7.))
        .py(px(2.5))
        .font(mono_font())
        .text_size(px(10.5))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(foreground)
        .whitespace_nowrap()
        .child(label.into())
}

/// Short keyboard keycap used in hints.
pub fn kbd(theme: &Theme, label: impl Into<SharedString>) -> Div {
    div()
        .rounded(px(5.))
        .border_1()
        .border_color(theme.border_strong)
        .bg(theme.bg_control)
        .px(px(5.))
        .py(px(1.))
        .font(mono_font())
        .text_size(px(10.0))
        .line_height(px(15.))
        .text_color(theme.text_muted)
        .child(label.into())
}

/// Make an element type-erased for conditional page rendering.
pub fn any(element: impl IntoElement) -> gpui::AnyElement {
    element.into_any_element()
}
