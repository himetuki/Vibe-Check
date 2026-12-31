//! MCP static diagnostics route: configuration sources, server list, and
//! per-server static check details.
//!
//! The view is a pure projection of [`McpState`]. It never reads a file,
//! opens a dialog, resolves a command, or starts any process; buttons only
//! forward user intent to `RootView`, which talks to the background controller.
//! The page has no start-server, test-connection, handshake, or restart action.
//!
//! Only privacy-safe report fields are rendered: server names, the command
//! text itself, argument counts, environment-variable names, variable
//! reference names with a defined flag, resolved paths, and static check
//! explanations. Argument text and environment-variable values are absent
//! from the report model and never rendered.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FocusHandle, FontWeight, Hsla, IntoElement, Role,
    SharedString, Stateful, Window, div, px,
};

use vibecheck_core::{
    IssueSeverity, McpCheck, McpCheckKind, McpCheckOutcome, McpDiagnosticReport, McpEnvReference,
    McpServerReport,
};
use vibecheck_diagnostics::DiscoveredMcpLocation;

use crate::controller::mcp::{McpActivity, McpState, mcp_existence_label, mcp_format_label};
use crate::controller::tools::breakable_display;
use crate::controller::{
    display_checked_at, issue_severity_label, safe_truncate, static_outcome_label,
};
use crate::ui::assets::{IconName, icon};
use crate::ui::components::{
    BadgeTone, ButtonVariant, badge, button, callout, card, code_chip, divider, icon_well,
    inset_panel, page_body, page_header, scrollable_page, status_badge,
};
use crate::ui::root::RootView;
use crate::ui::theme::{Theme, mono_font};

/// Fixed notice title for the static-only boundary.
pub const STATIC_NOTICE_TITLE: &str =
    "仅做静态检查：配置正确不代表服务器可运行，更不代表协议握手成功";
/// Fixed notice body. It repeats the boundary in the wording used by the
/// product brief and explains every operation that is deliberately absent.
pub const STATIC_NOTICE_BODY: &str = "仅静态检查：配置正确不代表服务器能运行，更不代表协议握手成功。本页只读取并静态分析本地 MCP 配置（标准 JSON/JSONC、Codex/Grok TOML、OpenCode、ZCode、Crush、Cline、Zed、LiveAgent、oi、fx、OpenClaw 等）的结构、command 路径、工作目录与环境变量引用；YAML/patch 等专有形状仅登记位置，不自动解析，不执行配置中的 command 或 args，不启动服务器，也不进行协议握手。";
pub const IMPORT_BUTTON_LABEL: &str = "导入 JSON 配置文件…";
pub const REFRESH_BUTTON_LABEL: &str = "刷新候选列表";
pub const CANCEL_BUTTON_LABEL: &str = "取消分析";

/// Focus handles owned by `RootView` and lent to the MCP page.
pub struct McpViewRefs<'a> {
    pub import_focus: &'a FocusHandle,
    pub refresh_focus: &'a FocusHandle,
    pub cancel_focus: &'a FocusHandle,
}

// ----- semantic mapping -----------------------------------------------------

fn tone_colors(theme: &Theme, tone: BadgeTone) -> (Hsla, Hsla, Hsla) {
    match tone {
        BadgeTone::Neutral => (theme.bg_badge_neutral, theme.text_secondary, theme.border),
        BadgeTone::Accent => (theme.accent_soft, theme.accent_text, theme.accent_border),
        BadgeTone::Warning => (theme.warning_soft, theme.warning_text, theme.warning_border),
        BadgeTone::Danger => (theme.danger_soft, theme.danger_text, theme.danger_border),
        BadgeTone::Info => (theme.info_soft, theme.info_text, theme.info_border),
    }
}

fn outcome_tone(outcome: McpCheckOutcome) -> BadgeTone {
    match outcome {
        McpCheckOutcome::Passed => BadgeTone::Accent,
        McpCheckOutcome::Warning => BadgeTone::Warning,
        McpCheckOutcome::Failed => BadgeTone::Danger,
        McpCheckOutcome::Unknown => BadgeTone::Info,
    }
}

fn outcome_icon(outcome: McpCheckOutcome) -> IconName {
    match outcome {
        McpCheckOutcome::Passed => IconName::Check,
        McpCheckOutcome::Warning => IconName::Alert,
        McpCheckOutcome::Failed => IconName::Close,
        McpCheckOutcome::Unknown => IconName::Info,
    }
}

fn severity_for(outcome: McpCheckOutcome) -> Option<(IssueSeverity, BadgeTone)> {
    match outcome {
        McpCheckOutcome::Failed => Some((IssueSeverity::High, BadgeTone::Danger)),
        McpCheckOutcome::Warning => Some((IssueSeverity::Medium, BadgeTone::Warning)),
        McpCheckOutcome::Unknown => Some((IssueSeverity::Low, BadgeTone::Info)),
        McpCheckOutcome::Passed => None,
    }
}

/// Header status for the current page state.
struct StatusSummary {
    label: &'static str,
    tone: BadgeTone,
}

fn status_summary(state: &McpState) -> StatusSummary {
    if let Some(report) = state.report() {
        StatusSummary {
            label: static_outcome_label(report.status),
            tone: outcome_tone(report.status),
        }
    } else if let Some(activity) = state.active() {
        let label = match activity {
            McpActivity::RefreshingCandidates { .. } => "正在刷新候选配置",
            McpActivity::ChoosingFile { .. } => "正在选择配置文件",
            McpActivity::Analyzing { .. } => "正在静态分析",
        };
        StatusSummary {
            label,
            tone: BadgeTone::Info,
        }
    } else if state.error().is_some() {
        StatusSummary {
            label: "尚未生成有效报告",
            tone: BadgeTone::Danger,
        }
    } else {
        StatusSummary {
            label: "尚未选择配置",
            tone: BadgeTone::Neutral,
        }
    }
}

// ----- small building blocks -------------------------------------------------

fn wrapped_text(text: impl Into<SharedString>, size: f32, line_height: f32, color: Hsla) -> Div {
    div()
        .w_full()
        .min_w(px(0.))
        .text_size(px(size))
        .line_height(px(line_height))
        .text_color(color)
        .whitespace_normal()
        .child(text.into())
}

/// Wrappable static-result badge. Unlike the compact chrome badge it may span
/// multiple lines in the narrow server column, so the full
/// “静态检查通过（未启动服务器）” wording never overflows or gets clipped.
fn wrapped_status_badge(theme: &Theme, label: &'static str, tone: BadgeTone) -> Div {
    let (background, foreground, border) = tone_colors(theme, tone);
    let dot_color = match tone {
        BadgeTone::Accent => theme.accent,
        BadgeTone::Warning => theme.warning,
        BadgeTone::Danger => theme.danger,
        BadgeTone::Info => theme.info,
        BadgeTone::Neutral => theme.text_muted,
    };
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(theme.radius_sm))
        .border_1()
        .border_color(border)
        .bg(background)
        .px(px(8.))
        .py(px(4.))
        .text_size(px(11.5))
        .line_height(px(17.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(foreground)
        .child(div().flex_none().size(px(6.)).rounded_full().bg(dot_color))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .whitespace_normal()
                .child(label),
        )
}

fn panel_card(theme: &Theme, id: &'static str, aria_label: &'static str) -> Stateful<Div> {
    card(theme)
        .id(id)
        .accessibility_id(id)
        .role(Role::Group)
        .aria_label(aria_label)
        .w_full()
        .min_w(px(0.))
        .p(px(14.))
        .flex()
        .flex_col()
        .gap(px(12.))
}

fn panel_title(
    theme: &Theme,
    icon_name: IconName,
    tone: BadgeTone,
    title: &'static str,
    trailing: Option<Div>,
) -> Div {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(icon_well(theme, icon_name, tone, 30.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(13.5))
                .line_height(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_primary)
                .whitespace_normal()
                .child(title),
        )
        .when_some(trailing, |this, trailing| {
            this.child(div().flex_none().child(trailing))
        })
}

fn empty_block(
    theme: &Theme,
    icon_name: IconName,
    tone: BadgeTone,
    title: &'static str,
    body: impl Into<SharedString>,
) -> Div {
    inset_panel(theme)
        .w_full()
        .min_w(px(0.))
        .p(px(14.))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(8.))
        .child(icon_well(theme, icon_name, tone, 36.0))
        .child(
            div()
                .text_size(px(13.0))
                .line_height(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_primary)
                .whitespace_normal()
                .child(title),
        )
        .child(wrapped_text(body, 12.0, 19.0, theme.text_muted))
}

fn action_button<F, I>(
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
    button(
        id, label, icon_name, variant, theme, focus, enabled, on_click,
    )
    .h(px(34.))
    .px(px(10.))
    .text_size(px(12.5))
}

/// Field whose label sits above the value. Used in narrow columns and for
/// values that may be long paths/commands and need to wrap.
fn stacked_field(
    theme: &Theme,
    label: &'static str,
    value: impl Into<SharedString>,
    mono: bool,
) -> Div {
    let mut value_style = div()
        .w_full()
        .min_w(px(0.))
        .text_size(px(12.0))
        .line_height(px(19.))
        .text_color(theme.text_secondary)
        .whitespace_normal();
    if mono {
        value_style = value_style.font(mono_font());
    }
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(1.))
        .child(
            div()
                .text_size(px(10.8))
                .line_height(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child(label),
        )
        .child(value_style.child(value.into()))
}

/// Field with a fixed-width label column. Values wrap; long technical strings
/// are passed through `breakable_display` by the caller where appropriate.
fn inline_field(
    theme: &Theme,
    label: &'static str,
    value: impl Into<SharedString>,
    mono: bool,
) -> Div {
    let mut value_style = div()
        .flex_1()
        .min_w(px(0.))
        .text_size(px(12.0))
        .line_height(px(19.))
        .text_color(theme.text_secondary)
        .whitespace_normal();
    if mono {
        value_style = value_style.font(mono_font());
    }
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_start()
        .gap(px(8.))
        .child(
            div()
                .w(px(82.))
                .flex_none()
                .text_size(px(11.5))
                .line_height(px(19.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(label),
        )
        .child(value_style.child(value.into()))
}

fn env_name_chips(theme: &Theme, names: &[String]) -> Div {
    if names.is_empty() {
        return wrapped_text("未配置 env", 11.8, 18.0, theme.text_muted);
    }
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_wrap()
        .gap(px(5.))
        .children(names.iter().map(|name| {
            code_chip(
                theme,
                SharedString::from(safe_truncate(name, 40)),
                BadgeTone::Neutral,
            )
        }))
}

fn env_reference_chips(theme: &Theme, references: &[McpEnvReference]) -> Div {
    if references.is_empty() {
        return wrapped_text(
            "未发现 ${VAR} 或 %VAR% 形式的变量引用",
            11.8,
            18.0,
            theme.text_muted,
        );
    }
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_wrap()
        .gap(px(5.))
        .children(references.iter().map(|reference| {
            let (border, background, state_color, state_text) = if reference.defined {
                (
                    theme.accent_border,
                    theme.accent_soft,
                    theme.accent_text,
                    "已定义",
                )
            } else {
                (
                    theme.warning_border,
                    theme.warning_soft,
                    theme.warning_text,
                    "未定义",
                )
            };
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(6.))
                .border_1()
                .border_color(border)
                .bg(background)
                .px(px(7.))
                .py(px(2.))
                .child(
                    div()
                        .font(mono_font())
                        .text_size(px(10.8))
                        .line_height(px(16.))
                        .text_color(theme.text_secondary)
                        .child(safe_truncate(&reference.name, 36)),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .line_height(px(16.))
                        .text_color(state_color)
                        .child(state_text),
                )
        }))
}

// ----- config sources column (left) ------------------------------------------

fn candidate_item(
    theme: &Theme,
    index: usize,
    location: &DiscoveredMcpLocation,
    is_current: bool,
    enabled: bool,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let element_id = SharedString::from(format!("mcp-candidate-{index}"));
    let display = breakable_display(&location.path);
    let aria = SharedString::from(candidate_aria_label(location));
    let source_text = candidate_source_text(location);
    let border = if is_current {
        theme.accent_border
    } else {
        theme.border_subtle
    };
    let background = if is_current {
        theme.accent_soft
    } else {
        theme.bg_card_alt
    };
    let hover_bg = if is_current {
        theme.accent_soft_hover
    } else {
        theme.nav_hover_bg
    };
    let hover_border = theme.accent_border;
    let icon_color = if is_current {
        theme.accent_text
    } else {
        theme.text_muted
    };
    let base = div()
        .id(element_id.clone())
        .accessibility_id(element_id)
        .role(Role::Button)
        .aria_label(aria)
        .aria_selected(is_current)
        .w_full()
        .min_w(px(0.))
        .p(px(9.))
        .rounded(px(theme.radius_md))
        .border_1()
        .border_color(border)
        .bg(background)
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_start()
                .gap(px(6.))
                .child(div().mt(px(2.)).flex_none().child(icon(
                    IconName::Reports,
                    14.0,
                    icon_color,
                )))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .w_full()
                                .min_w(px(0.))
                                .text_size(px(11.5))
                                .line_height(px(17.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .whitespace_normal()
                                .child(source_text),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w(px(0.))
                                .font(mono_font())
                                .text_size(px(10.6))
                                .line_height(px(16.))
                                .text_color(theme.text_secondary)
                                .whitespace_normal()
                                .child(display),
                        ),
                ),
        )
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(5.))
                .when(is_current, |this| {
                    this.child(badge(
                        theme,
                        "当前",
                        BadgeTone::Accent,
                        Some(IconName::Check),
                    ))
                })
                .child(badge(
                    theme,
                    mcp_format_label(location.format),
                    if location.format == vibecheck_diagnostics::McpConfigFormat::Unsupported {
                        BadgeTone::Warning
                    } else {
                        BadgeTone::Info
                    },
                    None,
                ))
                .child(badge(
                    theme,
                    mcp_existence_label(location.exists),
                    if location.exists {
                        BadgeTone::Accent
                    } else {
                        BadgeTone::Neutral
                    },
                    Some(if location.exists {
                        IconName::Check
                    } else {
                        IconName::Search
                    }),
                )),
        );
    if enabled {
        let path = std::path::PathBuf::from(&location.path);
        let format = location.format;
        base.cursor_pointer()
            .hover(move |style| style.bg(hover_bg).border_color(hover_border))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.mcp_select_candidate(path.clone(), Some(format), cx)
            }))
    } else {
        base.cursor_not_allowed()
    }
}

fn candidate_source_text(location: &DiscoveredMcpLocation) -> String {
    if location.sources.is_empty() {
        return location.label.clone();
    }
    location
        .sources
        .iter()
        .map(|source| source.label.clone())
        .collect::<Vec<_>>()
        .join(" / ")
}

fn candidate_aria_label(location: &DiscoveredMcpLocation) -> String {
    format!(
        "选择候选配置：{}；Agent/来源：{}；格式：{}；{}",
        location.path,
        candidate_source_text(location),
        mcp_format_label(location.format),
        mcp_existence_label(location.exists)
    )
}

fn left_panel(
    theme: &Theme,
    state: &McpState,
    refs: &McpViewRefs,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let busy = state.is_busy();
    let candidate_count = state.candidates().len();
    let existing_count = state
        .candidates()
        .iter()
        .filter(|location| location.exists)
        .count();
    let mut panel = panel_card(theme, "mcp-column-config", "MCP 配置来源")
        .child(panel_title(
            theme,
            IconName::Reports,
            BadgeTone::Accent,
            "配置来源",
            Some(badge(
                theme,
                format!("候选 {candidate_count} 个 · 存在 {existing_count}"),
                BadgeTone::Neutral,
                None,
            )),
        ))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(7.))
                .child(action_button(
                    "mcp-import-button",
                    IMPORT_BUTTON_LABEL,
                    Some(IconName::Reports),
                    ButtonVariant::Primary,
                    theme,
                    Some(refs.import_focus),
                    !busy,
                    cx.listener(|this, _, _, cx| this.mcp_start_import(cx)),
                ))
                .child(action_button(
                    "mcp-refresh-button",
                    REFRESH_BUTTON_LABEL,
                    Some(IconName::Refresh),
                    ButtonVariant::Secondary,
                    theme,
                    Some(refs.refresh_focus),
                    !busy,
                    cx.listener(|this, _, _, cx| this.mcp_refresh_candidates(cx)),
                )),
        )
        .child(div().w_full().h(px(1.)).bg(theme.border_subtle));

    if let Some(activity) = state.active() {
        let detail = match activity {
            McpActivity::RefreshingCandidates { .. } => {
                "只读取已知用户级候选位置的元数据（Agent 来源、格式与是否存在），不读取配置内容。"
                    .to_owned()
            }
            McpActivity::ChoosingFile { .. } => {
                "系统文件选择窗口由后台线程打开（仅 JSON）。取消选择不会更改当前状态。".to_owned()
            }
            McpActivity::Analyzing { path, .. } => format!(
                "只读分析：{}。未执行配置中的 command 或 args。",
                safe_truncate(&path.to_string_lossy(), 52)
            ),
        };
        let mut block = inset_panel(theme)
            .w_full()
            .min_w(px(0.))
            .p(px(11.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(div().mt(px(1.)).flex_none().child(icon(
                        IconName::Clock,
                        15.0,
                        theme.info_text,
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .line_height(px(19.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .whitespace_normal()
                                    .child(activity.label()),
                            )
                            .child(wrapped_text(detail, 11.5, 18.0, theme.text_muted)),
                    ),
            );
        if !matches!(activity, McpActivity::RefreshingCandidates { .. }) {
            if state.is_cancel_requested() {
                block = block.child(action_button(
                    "mcp-cancelling-button",
                    "正在取消…",
                    Some(IconName::Clock),
                    ButtonVariant::Secondary,
                    theme,
                    Some(refs.cancel_focus),
                    false,
                    cx.listener(|_, _, _, _| {}),
                ));
            } else {
                block = block.child(action_button(
                    "mcp-cancel-button",
                    CANCEL_BUTTON_LABEL,
                    Some(IconName::Close),
                    ButtonVariant::Danger,
                    theme,
                    Some(refs.cancel_focus),
                    true,
                    cx.listener(|this, _, _, cx| this.mcp_cancel_active(cx)),
                ));
            }
        }
        panel = panel.child(block);
    }

    if let Some(error) = state.error() {
        let suffix = if state.report().is_some() {
            "当前仍显示上一次有效的静态分析结果。"
        } else {
            "当前尚无有效分析结果，可重新导入或选择候选配置。"
        };
        panel = panel.child(callout(
            theme,
            BadgeTone::Danger,
            IconName::Alert,
            "未能加载所选配置",
            format!("{error} {suffix}"),
        ));
    }

    panel = panel.child(
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .line_height(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_muted)
                            .child("已发现的候选配置"),
                    )
                    .child(code_chip(theme, "已知用户级位置", BadgeTone::Neutral)),
            )
            .when(state.candidates().is_empty(), |this| {
                this.child(
                    inset_panel(theme)
                        .w_full()
                        .min_w(px(0.))
                        .p(px(10.))
                        .child(wrapped_text(
                            "当前没有已知用户级候选位置。可直接导入本地 JSON 文件进行静态分析；没有 MCP 配置不影响其他页面。",
                            11.8,
                            18.0,
                            theme.text_muted,
                        )),
                )
            })
            .children(state.candidates().iter().enumerate().map(
                |(index, location)| {
                    candidate_item(
                        theme,
                        index,
                        location,
                        state.selected_path() == Some(std::path::Path::new(&location.path)),
                        !busy && location.exists,
                        cx,
                    )
                },
            )),
    );

    // Current selection and last analysis time.
    let time_text = state
        .report()
        .map(|report| display_checked_at(&report.analyzed_at))
        .unwrap_or_else(|| "尚未检查".to_owned());
    let mut current = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(
            div()
                .text_size(px(11.5))
                .line_height(px(17.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child("当前配置"),
        );
    match state.selected_path() {
        Some(path) => {
            let display = breakable_display(&path.to_string_lossy());
            current = current.child(
                inset_panel(theme)
                    .w_full()
                    .min_w(px(0.))
                    .p(px(9.))
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .child(div().mt(px(2.)).flex_none().child(icon(
                        IconName::Mcp,
                        14.0,
                        theme.accent_text,
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .font(mono_font())
                            .text_size(px(11.0))
                            .line_height(px(17.))
                            .text_color(theme.text_secondary)
                            .whitespace_normal()
                            .child(display),
                    ),
            );
        }
        None => {
            current = current.child(inset_panel(theme).w_full().min_w(px(0.)).p(px(9.)).child(
                wrapped_text("尚未选择配置文件", 11.8, 18.0, theme.text_muted),
            ));
        }
    }
    current = current.child(inline_field(theme, "最近检查时间", time_text, false));
    panel = panel.child(current);

    panel.child(
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .items_start()
            .gap(px(7.))
            .child(
                div()
                    .mt(px(1.))
                    .flex_none()
                    .child(icon(IconName::Lock, 13.0, theme.text_muted)),
            )
            .child(wrapped_text(
                "仅显示环境变量名称、引用名与是否已定义；不显示变量值或参数原文。",
                11.3,
                17.0,
                theme.text_muted,
            )),
    )
}

// ----- server list column (middle) -------------------------------------------

fn server_item(
    theme: &Theme,
    index: usize,
    server: &McpServerReport,
    selected: bool,
    enabled: bool,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let element_id = SharedString::from(format!("mcp-server-{index}"));
    let aria = SharedString::from(format!(
        "选择服务器 {}：{}",
        server.name,
        static_outcome_label(server.status)
    ));
    let (border, background, hover_bg) = if selected {
        (
            theme.accent_border,
            theme.accent_soft,
            theme.accent_soft_hover,
        )
    } else {
        (theme.border_subtle, theme.bg_card_alt, theme.nav_hover_bg)
    };
    let hover_border = theme.accent_border;
    let command = server
        .command
        .as_deref()
        .map(breakable_display)
        .unwrap_or_else(|| "（缺失或无效）".to_owned());

    let base = div()
        .id(element_id.clone())
        .accessibility_id(element_id)
        .role(Role::Button)
        .aria_label(aria)
        .aria_selected(selected)
        .aria_description(server.summary.clone())
        .w_full()
        .min_w(px(0.))
        .p(px(10.))
        .rounded(px(theme.radius_md))
        .border_1()
        .border_color(border)
        .bg(background)
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_start()
                .gap(px(6.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(13.0))
                        .line_height(px(19.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .whitespace_normal()
                        .child(breakable_display(&server.name)),
                )
                .when(selected, |this| {
                    this.child(div().flex_none().child(badge(
                        theme,
                        "已选",
                        BadgeTone::Accent,
                        None,
                    )))
                }),
        )
        .child(wrapped_status_badge(
            theme,
            static_outcome_label(server.status),
            outcome_tone(server.status),
        ))
        .child(stacked_field(theme, "command", command, true))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(5.))
                .child(code_chip(
                    theme,
                    format!("参数 {} 个", server.argument_count),
                    BadgeTone::Neutral,
                ))
                .child(code_chip(
                    theme,
                    format!("env {} 个", server.environment_variable_names.len()),
                    BadgeTone::Neutral,
                )),
        )
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(10.8))
                        .line_height(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .child("env 名称（不含值）"),
                )
                .child(env_name_chips(theme, &server.environment_variable_names)),
        );
    if enabled {
        base.cursor_pointer()
            .hover(move |style| style.bg(hover_bg).border_color(hover_border))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.mcp_select_server(index, cx);
            }))
            .aria_description(format!(
                "{}；点击查看该服务器的静态检查明细",
                server.summary
            ))
    } else {
        base.cursor_not_allowed()
    }
}

/// Copy for the middle column when a report exists but has no servers.
/// Returns `(tone, icon, title, body)` derived only from real report fields.
fn empty_servers_copy(report: &McpDiagnosticReport) -> (BadgeTone, IconName, &'static str, String) {
    if let Some(check) = report
        .file_checks
        .iter()
        .find(|check| check.outcome == McpCheckOutcome::Failed)
    {
        let title = if check.kind == McpCheckKind::JsonSyntax {
            "配置解析失败"
        } else {
            "配置结构不符合要求"
        };
        let mut body = check.explanation.clone();
        if let Some(recommendation) = &check.recommendation {
            body.push_str(&format!(" 建议：{recommendation}"));
        }
        return (BadgeTone::Danger, IconName::Alert, title, body);
    }
    if let Some(check) = report
        .file_checks
        .iter()
        .find(|check| check.outcome == McpCheckOutcome::Warning)
    {
        let mut body = check.explanation.clone();
        if let Some(recommendation) = &check.recommendation {
            body.push_str(&format!(" 建议：{recommendation}"));
        }
        return (
            BadgeTone::Warning,
            IconName::Alert,
            "配置中没有可检查的服务器",
            body,
        );
    }
    if report.status == McpCheckOutcome::Unknown {
        return (
            BadgeTone::Info,
            IconName::Info,
            "静态检查未完成",
            report.summary.clone(),
        );
    }
    (
        BadgeTone::Info,
        IconName::Info,
        "配置中没有服务器条目",
        "该配置的服务器集合为空；没有可静态检查的服务器。".to_owned(),
    )
}

fn server_panel(theme: &Theme, state: &McpState, cx: &mut Context<RootView>) -> Stateful<Div> {
    let busy = state.is_busy();
    let servers = state.servers();
    let count_badge = if state.report().is_some() {
        badge(
            theme,
            format!("{} 个", servers.len()),
            BadgeTone::Info,
            None,
        )
    } else {
        badge(theme, "等待配置", BadgeTone::Neutral, Some(IconName::Clock))
    };
    let mut panel = panel_card(theme, "mcp-column-servers", "MCP 服务器列表").child(panel_title(
        theme,
        IconName::Mcp,
        BadgeTone::Info,
        "服务器列表",
        Some(count_badge),
    ));

    let body = match state.report() {
        Some(report) if !report.servers.is_empty() => {
            let selected_index = state
                .selected_server_index()
                .min(report.servers.len() - 1);
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(report.servers.iter().enumerate().map(|(index, server)| {
                    server_item(
                        theme,
                        index,
                        server,
                        index == selected_index,
                        !busy,
                        cx,
                    )
                }))
                .child(wrapped_text(
                    "点击一个服务器，在诊断结果栏查看它的静态检查明细。",
                    11.5,
                    18.0,
                    theme.text_muted,
                ))
        }
        Some(report) => {
            let (tone, icon_name, title, body) = empty_servers_copy(report);
            div().w_full().min_w(px(0.)).child(empty_block(
                theme, icon_name, tone, title, body,
            ))
        }
        None if busy => div().w_full().min_w(px(0.)).child(empty_block(
            theme,
            IconName::Clock,
            BadgeTone::Info,
            "正在读取配置",
            "配置在后台线程分析；完成后这里会列出其中的 MCP 服务器。未生成的服务器不会以示例或假数据填充。",
        )),
        None => div().w_full().min_w(px(0.)).child(empty_block(
            theme,
            IconName::Mcp,
            BadgeTone::Neutral,
            "等待选择配置",
            "从左侧导入 JSON 文件或选择已发现的候选配置后，这里会显示服务器名称、command、参数数量、环境变量名称与静态完整性状态。",
        )),
    };
    panel = panel.child(body);
    panel.child(
        div()
            .w_full()
            .min_w(px(0.))
            .text_size(px(11.3))
            .line_height(px(17.))
            .text_color(theme.text_faint)
            .whitespace_normal()
            .child("以上状态仅为静态检查结果，不代表服务器可运行。"),
    )
}

// ----- diagnostics column (right) --------------------------------------------

/// Returns the first failing parse/structure file check, if any. A failed JSON
/// syntax check is the “parse error” summary the right column highlights.
fn failure_summary_check(report: &McpDiagnosticReport) -> Option<&McpCheck> {
    report.file_checks.iter().find(|check| {
        check.outcome == McpCheckOutcome::Failed
            && matches!(
                check.kind,
                McpCheckKind::JsonSyntax
                    | McpCheckKind::RootStructure
                    | McpCheckKind::ServerCollection
            )
    })
}

fn check_card(theme: &Theme, check: &McpCheck) -> Div {
    let mut card = inset_panel(theme)
        .w_full()
        .min_w(px(0.))
        .p(px(11.))
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(6.))
                .child(badge(
                    theme,
                    check.outcome.label_zh(),
                    outcome_tone(check.outcome),
                    Some(outcome_icon(check.outcome)),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(96.))
                        .text_size(px(12.5))
                        .line_height(px(19.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .whitespace_normal()
                        .child(check.title.clone()),
                )
                .when_some(severity_for(check.outcome), |this, (severity, tone)| {
                    this.child(badge(
                        theme,
                        format!("严重度：{}", issue_severity_label(severity)),
                        tone,
                        None,
                    ))
                }),
        )
        .child(wrapped_text(
            check.explanation.clone(),
            12.0,
            19.0,
            theme.text_secondary,
        ));
    if let Some(recommendation) = &check.recommendation {
        card = card.child(
            div()
                .w_full()
                .min_w(px(0.))
                .rounded(px(theme.radius_sm))
                .bg(theme.bg_control)
                .px(px(8.))
                .py(px(5.))
                .text_size(px(11.8))
                .line_height(px(18.))
                .text_color(theme.accent_text)
                .whitespace_normal()
                .child(format!("建议：{recommendation}")),
        );
    }
    card
}

fn failure_panel(theme: &Theme, check: &McpCheck) -> Div {
    let title = if check.kind == McpCheckKind::JsonSyntax {
        "配置解析失败"
    } else {
        "配置结构检查未通过"
    };
    let mut panel = div()
        .w_full()
        .min_w(px(0.))
        .rounded(px(theme.radius_md))
        .border_1()
        .border_color(theme.danger_border)
        .bg(theme.danger_soft)
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(badge(
            theme,
            title,
            BadgeTone::Danger,
            Some(IconName::Alert),
        ))
        .child(wrapped_text(
            check.explanation.clone(),
            12.0,
            19.0,
            theme.text_primary,
        ));
    if let Some(recommendation) = &check.recommendation {
        panel = panel.child(wrapped_text(
            format!("建议：{recommendation}"),
            12.0,
            19.0,
            theme.text_secondary,
        ));
    }
    panel
}

fn section_label(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .w_full()
        .min_w(px(0.))
        .text_size(px(11.5))
        .line_height(px(17.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text_muted)
        .child(text.into())
}

fn report_overview(theme: &Theme, report: &McpDiagnosticReport) -> Div {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(wrapped_status_badge(
            theme,
            static_outcome_label(report.status),
            outcome_tone(report.status),
        ))
        .child(wrapped_text(
            report.summary.clone(),
            12.5,
            20.0,
            theme.text_secondary,
        ))
        .child(section_label(theme, "报告说明"))
        .child(wrapped_text(
            report.explanation.clone(),
            12.0,
            19.0,
            theme.text_muted,
        ))
}

fn server_detail(theme: &Theme, server: &McpServerReport) -> Div {
    let command = server
        .command
        .as_deref()
        .map(breakable_display)
        .unwrap_or_else(|| "（缺失或无效）".to_owned());
    let resolved = server
        .resolved_command_path
        .as_deref()
        .map(breakable_display)
        .unwrap_or_else(|| "未解析到现有文件（仅文件系统解析，未执行命令）".to_owned());
    let working_directory = server
        .working_directory
        .as_deref()
        .map(breakable_display)
        .unwrap_or_else(|| "未配置".to_owned());

    let mut detail = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(divider(theme))
        .child(section_label(theme, "所选服务器"))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .text_size(px(16.0))
                .line_height(px(23.))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.text_primary)
                .whitespace_normal()
                .child(breakable_display(&server.name)),
        )
        .child(wrapped_status_badge(
            theme,
            static_outcome_label(server.status),
            outcome_tone(server.status),
        ))
        .child(wrapped_text(
            server.summary.clone(),
            12.0,
            19.0,
            theme.text_muted,
        ))
        .child(
            inset_panel(theme)
                .w_full()
                .min_w(px(0.))
                .p(px(11.))
                .flex()
                .flex_col()
                .gap(px(7.))
                .child(inline_field(theme, "command", command, true))
                .child(inline_field(theme, "解析到的路径", resolved, true))
                .child(inline_field(
                    theme,
                    "参数数量",
                    format!("{} 个（不显示参数原文）", server.argument_count),
                    false,
                ))
                .child(inline_field(theme, "工作目录 cwd", working_directory, true))
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.))
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .child(
                            div()
                                .w(px(82.))
                                .flex_none()
                                .text_size(px(11.5))
                                .line_height(px(19.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_muted)
                                .child("env 名称"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(env_name_chips(theme, &server.environment_variable_names))
                                .child(wrapped_text(
                                    "仅显示名称；不保存、不显示变量值。",
                                    11.0,
                                    16.5,
                                    theme.text_faint,
                                )),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.))
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .child(
                            div()
                                .w(px(82.))
                                .flex_none()
                                .text_size(px(11.5))
                                .line_height(px(19.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_muted)
                                .child("变量引用"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .child(env_reference_chips(theme, &server.environment_references)),
                        ),
                ),
        )
        .child(section_label(
            theme,
            SharedString::from(format!("静态检查明细（{} 项）", server.checks.len())),
        ));
    for check in &server.checks {
        detail = detail.child(check_card(theme, check));
    }
    detail.child(
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .items_start()
            .gap(px(7.))
            .child(
                div()
                    .mt(px(1.))
                    .flex_none()
                    .child(icon(IconName::Lock, 13.0, theme.text_muted)),
            )
            .child(wrapped_text(
                "问题与建议仅针对静态配置；修复后请重新选择该配置分析。VibeCheck 不会自动修改配置或启动进程。",
                11.5,
                18.0,
                theme.text_muted,
            )),
    )
}

fn diagnostic_panel(theme: &Theme, state: &McpState) -> Stateful<Div> {
    let busy = state.is_busy();
    let mut panel =
        panel_card(theme, "mcp-column-diagnostic", "MCP 静态诊断结果").child(panel_title(
            theme,
            IconName::Shield,
            BadgeTone::Accent,
            "静态诊断结果",
            state.report().map(|report| {
                badge(
                    theme,
                    format!("{} 项服务器检查", server_check_count(report)),
                    BadgeTone::Neutral,
                    None,
                )
            }),
        ));

    let Some(report) = state.report() else {
        let body = if busy {
            empty_block(
                theme,
                IconName::Clock,
                BadgeTone::Info,
                "正在分析配置",
                "分析在后台线程执行；完成后这里会显示文件级检查与所选服务器的诊断明细。",
            )
        } else {
            empty_block(
                theme,
                IconName::Shield,
                BadgeTone::Info,
                "尚未生成静态诊断",
                "选择已知候选位置或导入 MCP 配置后，这里会逐项展示格式语法、command 字段与路径解析、工作目录和环境变量引用的静态检查结果与建议。",
            )
        };
        return panel.child(div().w_full().min_w(px(0.)).child(body));
    };

    panel = panel.child(report_overview(theme, report));

    if let Some(failed) = failure_summary_check(report) {
        panel = panel.child(failure_panel(theme, failed));
    }

    panel = panel.child(
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(7.))
            .child(section_label(
                theme,
                SharedString::from(format!("文件级检查（{} 项）", report.file_checks.len())),
            ))
            .children(
                report
                    .file_checks
                    .iter()
                    .map(|check| check_card(theme, check)),
            ),
    );

    if let Some(server) = state.selected_server_clamped() {
        panel = panel.child(server_detail(theme, server));
    } else {
        panel = panel.child(
            inset_panel(theme)
                .w_full()
                .min_w(px(0.))
                .p(px(12.))
                .child(wrapped_text(
                    "没有可展示的服务器级诊断项。请先根据上方的文件级检查与建议修正配置，然后重新选择该配置进行静态分析。",
                    12.0,
                    19.0,
                    theme.text_muted,
                )),
        );
    }

    panel
}

fn server_check_count(report: &McpDiagnosticReport) -> usize {
    report
        .servers
        .iter()
        .map(|server| server.checks.len())
        .sum()
}

fn footer(theme: &Theme) -> Div {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_start()
        .gap(px(8.))
        .child(
            div()
                .mt(px(2.))
                .flex_none()
                .child(icon(IconName::Lock, 14.0, theme.text_muted)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(12.0))
                .line_height(px(19.))
                .text_color(theme.text_muted)
                .whitespace_normal()
                .child("报告只保留环境变量名称、引用名与是否已定义，不保存或展示变量值，也不展示参数原文；所有格式均为只读静态分析，不访问网络，不修改任何配置。"),
        )
        .child(code_chip(theme, "READ ONLY", BadgeTone::Neutral))
}

pub fn render(
    theme: &Theme,
    compact: bool,
    state: &McpState,
    refs: &McpViewRefs,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let summary = status_summary(state);
    let header = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_start()
        .justify_between()
        .gap(px(16.))
        .child(
            div().flex_1().min_w(px(0.)).child(page_header(
                theme,
                "MCP DIAGNOSTICS",
                "MCP 诊断",
                "只读静态分析本地 MCP 配置（标准 JSON/JSONC、Codex/Grok TOML、OpenCode、ZCode、Crush、Cline、Zed、LiveAgent、oi、fx、OpenClaw 等）的结构、命令与路径；YAML/patch 等专有形状仅登记位置，不自动解析。不启动服务器，不进行协议握手，只展示环境变量名称与是否已定义。",
            )),
        )
        .child(
            div()
                .flex_none()
                .pt(px(4.))
                .child(status_badge(theme, summary.label, summary.tone)),
        );

    let notice = callout(
        theme,
        BadgeTone::Info,
        IconName::Shield,
        STATIC_NOTICE_TITLE,
        STATIC_NOTICE_BODY,
    );

    let columns = if compact {
        // Narrow window (including the 900×620 minimum): keep the same three
        // semantic blocks in order as full-width stacked cards. The page
        // scrolls vertically; nothing needs horizontal scrolling.
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(left_panel(theme, state, refs, cx))
            .child(server_panel(theme, state, cx))
            .child(diagnostic_panel(theme, state))
    } else {
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .items_start()
            .gap(px(12.))
            .child(
                div()
                    .w(px(240.))
                    .min_w(px(0.))
                    .flex_none()
                    .child(left_panel(theme, state, refs, cx)),
            )
            .child(
                div()
                    .w(px(250.))
                    .min_w(px(0.))
                    .flex_none()
                    .child(server_panel(theme, state, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(diagnostic_panel(theme, state)),
            )
    };

    scrollable_page("mcp-page")
        .child(
            page_body(compact)
                .child(header)
                .child(notice)
                .child(columns)
                .child(footer(theme)),
        )
        .into_any_element()
}
