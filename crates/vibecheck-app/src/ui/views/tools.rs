//! Coding Tools route: built-in tool cards backed by the shared diagnostic
//! snapshot, persisted custom tools, and the per-check confirmation layer.
//!
//! The view is a pure projection of [`ToolsState`] and [`DiagnosticsState`].
//! It never starts a process or blocks the UI thread; buttons forward user
//! intent to `RootView`, which talks to the background controllers.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, FocusHandle, FontWeight, IntoElement, Role,
    SharedString, Stateful, Window, div, px, relative,
};

use vibecheck_core::{CustomToolPlanStatus, DiagnosticIssue, IssueSeverity};
use vibecheck_diagnostics::tokenize_version_arguments;

use crate::controller::tools::{
    BuiltinToolView, CustomToolConfirmation, CustomToolEntry, CustomToolRunState, StatusTone,
    ToolKind, ToolStatus, ToolsState, breakable_display, builtin_tool_views, display_checked_at,
    extended_agent_tool_views, issue_severity_label, safe_truncate,
};
use crate::controller::{DiagnosticPhase, DiagnosticsState};
use crate::ui::assets::{IconName, icon};
use crate::ui::components::{
    BadgeTone, ButtonVariant, badge, button, callout, card, code_chip, field_label, icon_well,
    inset_panel, page_body, page_header, scrollable_page, section_title, status_badge,
};
use crate::ui::input::TextInput;
use crate::ui::root::{RootView, diagnostic_phase_tone};
use crate::ui::theme::{Theme, mono_font};

const CUSTOM_TOOL_STATIC_CHECK_METHOD: &str = "添加与启动只读取本机 JSON 定义；点击“检查”后先静态解析命令并显示确认层，只有点击“确认并检查”才会在后台启动一次有界版本检查。";
const CUSTOM_TOOL_STATIC_EXPLANATION: &str = "自定义工具属于可选检查，权重为 0，不计入核心评分或覆盖率。每次检查都会重新确认；程序与参数逐个传递，不经过 shell 或管道；不保存原始输出。";

/// Focus handles and text inputs owned by `RootView` and lent to the page.
pub struct ToolsViewRefs<'a> {
    pub name_input: &'a Entity<TextInput>,
    pub command_input: &'a Entity<TextInput>,
    pub arguments_input: &'a Entity<TextInput>,
    pub run_all_focus: &'a FocusHandle,
    pub cancel_focus: &'a FocusHandle,
    pub add_focus: &'a FocusHandle,
    pub save_focus: &'a FocusHandle,
    pub form_cancel_focus: &'a FocusHandle,
    pub reload_focus: &'a FocusHandle,
    pub custom_cancel_focus: &'a FocusHandle,
}

fn tone_badge(tone: StatusTone) -> BadgeTone {
    match tone {
        StatusTone::Neutral => BadgeTone::Neutral,
        StatusTone::Accent => BadgeTone::Accent,
        StatusTone::Warning => BadgeTone::Warning,
        StatusTone::Danger => BadgeTone::Danger,
        StatusTone::Info => BadgeTone::Info,
    }
}

fn status_icon(status: ToolStatus) -> IconName {
    match status {
        ToolStatus::Waiting | ToolStatus::PendingConfirmation | ToolStatus::Skipped => {
            IconName::Clock
        }
        ToolStatus::Discovered => IconName::Check,
        ToolStatus::NeedsAttention | ToolStatus::Cancelled => IconName::Alert,
        ToolStatus::Unverifiable | ToolStatus::GuiUnconfirmed | ToolStatus::Checking => {
            IconName::Info
        }
        ToolStatus::NotFound | ToolStatus::OptionalMissing => IconName::Search,
        ToolStatus::CheckFailed => IconName::Close,
    }
}

fn kind_icon(kind: ToolKind) -> IconName {
    match kind {
        ToolKind::Cli => IconName::Tools,
        ToolKind::Gui => IconName::Dashboard,
    }
}

fn kind_tone(kind: ToolKind) -> BadgeTone {
    match kind {
        ToolKind::Cli => BadgeTone::Accent,
        ToolKind::Gui => BadgeTone::Info,
    }
}

fn severity_tone(severity: IssueSeverity) -> BadgeTone {
    match severity {
        IssueSeverity::Info | IssueSeverity::Low => BadgeTone::Info,
        IssueSeverity::Medium => BadgeTone::Warning,
        IssueSeverity::High | IssueSeverity::Critical => BadgeTone::Danger,
    }
}

fn wrapped_text(
    text: impl Into<SharedString>,
    size: f32,
    line_height: f32,
    color: gpui::Hsla,
) -> Div {
    div()
        .w_full()
        .min_w(px(0.))
        .text_size(px(size))
        .line_height(px(line_height))
        .text_color(color)
        .whitespace_normal()
        .child(text.into())
}

fn action_button<F, I>(
    id: I,
    label: impl Into<SharedString>,
    icon_name: Option<IconName>,
    variant: ButtonVariant,
    theme: &Theme,
    enabled: bool,
    on_click: F,
) -> Stateful<Div>
where
    F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    I: Into<SharedString> + Clone,
{
    button(
        id, label, icon_name, variant, theme, None, enabled, on_click,
    )
    .h(px(32.))
    .px(px(10.))
    .text_size(px(11.5))
}

fn info_line(
    theme: &Theme,
    label: &'static str,
    value: impl Into<String>,
    mono: bool,
    breakable: bool,
) -> Div {
    let value = value.into();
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
    let text = if breakable {
        breakable_display(&value)
    } else {
        value
    };
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_start()
        .gap(px(8.))
        .child(
            div()
                .w(px(88.))
                .flex_none()
                .text_size(px(11.5))
                .line_height(px(19.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(label),
        )
        .child(value_style.child(text))
}

fn detail_panel(theme: &Theme) -> Div {
    inset_panel(theme)
        .w_full()
        .min_w(px(0.))
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(7.))
}

fn issue_panels(theme: &Theme, issues: &[DiagnosticIssue]) -> Vec<Div> {
    issues
        .iter()
        .map(|issue| {
            let mut panel = inset_panel(theme)
                .w_full()
                .min_w(px(0.))
                .p(px(11.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.))
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(badge(
                            theme,
                            format!("严重度：{}", issue_severity_label(issue.severity)),
                            severity_tone(issue.severity),
                            Some(IconName::Alert),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(12.3))
                                .line_height(px(19.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .whitespace_normal()
                                .child(issue.title.clone()),
                        ),
                )
                .child(wrapped_text(
                    issue.message.clone(),
                    12.0,
                    19.0,
                    theme.text_secondary,
                ));
            if let Some(recommendation) = &issue.recommendation {
                panel = panel.child(wrapped_text(
                    format!("建议：{recommendation}"),
                    12.0,
                    19.0,
                    theme.text_muted,
                ));
            }
            panel
        })
        .collect()
}

fn version_chip(theme: &Theme, version: &str) -> Div {
    inset_panel(theme)
        .flex_none()
        .px(px(10.))
        .py(px(7.))
        .flex()
        .items_center()
        .gap(px(7.))
        .child(
            div()
                .text_size(px(11.0))
                .line_height(px(17.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child("版本"),
        )
        .child(
            div()
                .font(mono_font())
                .text_size(px(12.5))
                .line_height(px(18.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.accent_text)
                .child(version.to_owned()),
        )
}

fn path_chip(theme: &Theme, path: &str) -> Div {
    inset_panel(theme)
        .flex_1()
        .min_w(px(180.))
        .px(px(10.))
        .py(px(7.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .flex_none()
                .text_size(px(11.0))
                .line_height(px(17.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child("路径"),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .font(mono_font())
                .text_size(px(11.5))
                .line_height(px(18.))
                .text_color(theme.text_secondary)
                .truncate()
                .child(path.to_owned()),
        )
}

fn definition_summary_row(theme: &Theme, label: &'static str, value: String) -> Div {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .w(px(66.))
                .flex_none()
                .text_size(px(11.3))
                .line_height(px(18.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .font(mono_font())
                .text_size(px(11.5))
                .line_height(px(18.))
                .text_color(theme.text_secondary)
                .truncate()
                .child(value),
        )
}

fn builtin_type_line(view: &BuiltinToolView) -> String {
    match view.kind {
        ToolKind::Cli => format!("CLI · 必需检查 · 权重 {}", view.weight.round() as i64),
        ToolKind::Gui => "GUI · 可选桌面应用 · 不计入核心评分".to_owned(),
    }
}

fn builtin_details_panel(theme: &Theme, view: &BuiltinToolView) -> Div {
    let mut panel = detail_panel(theme).child(
        div()
            .text_size(px(12.0))
            .line_height(px(18.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text_primary)
            .child("检查详情"),
    );
    panel = panel
        .child(info_line(
            theme,
            "类型",
            builtin_type_line(view),
            false,
            false,
        ))
        .child(info_line(
            theme,
            "检查定义",
            view.definition.clone(),
            false,
            false,
        ))
        .child(info_line(
            theme,
            "检查方式",
            view.check_method.clone(),
            false,
            false,
        ))
        .child(info_line(
            theme,
            "说明",
            view.explanation.clone(),
            false,
            false,
        ));
    if let Some(version) = &view.version {
        panel = panel.child(info_line(theme, "版本", version.clone(), true, false));
    }
    if let Some(path) = &view.path {
        panel = panel.child(info_line(theme, "完整路径", path.clone(), true, true));
    }
    let checked = view
        .checked_at
        .as_deref()
        .map(display_checked_at)
        .map(|value| format!("{value}（本地时间）"))
        .unwrap_or_else(|| "尚未检查".to_owned());
    panel = panel.child(info_line(theme, "最近检查时间", checked, false, false));
    if let Some(details) = &view.details {
        panel = panel.child(info_line(theme, "详细信息", details.clone(), false, false));
    }
    let mut panel = panel;
    for issue in issue_panels(theme, &view.issues) {
        panel = panel.child(issue);
    }
    panel
}

fn builtin_card(
    theme: &Theme,
    view: &BuiltinToolView,
    expanded: bool,
    busy: bool,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let tone = view.status.tone();
    let mut card = card(theme)
        .id(SharedString::from(format!(
            "tools-builtin-card-{}",
            view.id
        )))
        .role(Role::Group)
        .aria_label(format!(
            "{}，{}，{}",
            view.name,
            view.kind.label(),
            view.status.label()
        ))
        .aria_description(view.summary.clone())
        .w_full()
        .min_w(px(0.))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_start()
                .gap(px(12.))
                .child(icon_well(
                    theme,
                    kind_icon(view.kind),
                    tone_badge(tone),
                    40.0,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .w_full()
                                .min_w(px(0.))
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(7.))
                                .child(
                                    div()
                                        .text_size(px(15.5))
                                        .line_height(px(22.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child(view.name.clone()),
                                )
                                .child(badge(theme, view.kind.label(), kind_tone(view.kind), None))
                                .child(badge(
                                    theme,
                                    if view.required { "必需" } else { "可选" },
                                    BadgeTone::Neutral,
                                    None,
                                ))
                                .child(badge(
                                    theme,
                                    view.status.label(),
                                    tone_badge(tone),
                                    Some(status_icon(view.status)),
                                )),
                        )
                        .child(wrapped_text(
                            view.summary.clone(),
                            12.5,
                            19.5,
                            theme.text_secondary,
                        )),
                ),
        );

    let mut chips: Vec<Div> = Vec::new();
    if let Some(version) = &view.version {
        chips.push(version_chip(theme, version));
    }
    if let Some(path) = &view.path {
        chips.push(path_chip(theme, path));
    }
    if !chips.is_empty() {
        card = card.child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .children(chips),
        );
    }

    let id_for_rerun = view.id.clone();
    let id_for_details = view.id.clone();
    let action_row = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(6.))
        .child(action_button(
            SharedString::from(format!("tools-rerun-{}", view.id)),
            "重新检查",
            Some(IconName::Refresh),
            ButtonVariant::Secondary,
            theme,
            !busy,
            cx.listener(move |this, _, _, cx| {
                this.start_single_diagnostic(id_for_rerun.clone(), cx);
            }),
        ))
        .child(action_button(
            SharedString::from(format!("tools-details-{}", view.id)),
            if expanded {
                "收起详情"
            } else {
                "查看详情"
            },
            Some(IconName::ArrowRight),
            ButtonVariant::Ghost,
            theme,
            true,
            cx.listener(move |this, _, _, cx| {
                this.toggle_tool_details(&id_for_details, cx);
            }),
        ));
    card = card.child(action_row);
    if expanded {
        card = card.child(builtin_details_panel(theme, view));
    }
    card
}

fn extended_agent_details_panel(theme: &Theme, view: &BuiltinToolView) -> Div {
    let mut panel = detail_panel(theme).child(
        div()
            .text_size(px(12.0))
            .line_height(px(18.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text_primary)
            .child("检查详情"),
    );
    panel = panel
        .child(info_line(
            theme,
            "类型",
            "CLI · 扩展可选 Agent · 权重 0（不计入核心评分）".to_owned(),
            false,
            false,
        ))
        .child(info_line(
            theme,
            "CLI 命令",
            view.command.clone().unwrap_or_else(|| "—".to_owned()),
            true,
            false,
        ))
        .child(info_line(
            theme,
            "检查定义",
            view.definition.clone(),
            false,
            false,
        ))
        .child(info_line(
            theme,
            "检查方式",
            view.check_method.clone(),
            false,
            false,
        ))
        .child(info_line(
            theme,
            "说明",
            view.explanation.clone(),
            false,
            false,
        ));
    if let Some(version) = &view.version {
        panel = panel.child(info_line(theme, "版本", version.clone(), true, false));
    }
    if let Some(path) = &view.path {
        panel = panel.child(info_line(theme, "完整路径", path.clone(), true, true));
    }
    let checked = view
        .checked_at
        .as_deref()
        .map(display_checked_at)
        .map(|value| format!("{value}（本地时间）"))
        .unwrap_or_else(|| "尚未检查".to_owned());
    panel = panel.child(info_line(theme, "最近检查时间", checked, false, false));
    if let Some(details) = &view.details {
        panel = panel.child(info_line(theme, "详细信息", details.clone(), false, false));
    }
    for issue in issue_panels(theme, &view.issues) {
        panel = panel.child(issue);
    }
    panel
}

fn extended_agent_card(
    theme: &Theme,
    view: &BuiltinToolView,
    expanded: bool,
    busy: bool,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let tone = view.status.tone();
    let mut card = card(theme)
        .id(SharedString::from(format!(
            "tools-extended-card-{}",
            view.id
        )))
        .role(Role::Group)
        .aria_label(format!(
            "{}，可选扩展 Agent CLI，{}",
            view.name,
            view.status.label()
        ))
        .aria_description(view.summary.clone())
        .w_full()
        .min_w(px(0.))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_start()
                .gap(px(12.))
                .child(icon_well(theme, IconName::Tools, tone_badge(tone), 40.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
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
                                .gap(px(7.))
                                .child(
                                    div()
                                        .text_size(px(15.5))
                                        .line_height(px(22.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child(view.name.clone()),
                                )
                                .child(badge(theme, "扩展 Agent CLI", BadgeTone::Info, None))
                                .child(badge(theme, "可选 · 权重 0", BadgeTone::Neutral, None))
                                .child(badge(
                                    theme,
                                    view.status.label(),
                                    tone_badge(tone),
                                    Some(status_icon(view.status)),
                                )),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .line_height(px(17.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_muted)
                                        .child("CLI 命令"),
                                )
                                .child(code_chip(
                                    theme,
                                    view.command.clone().unwrap_or_else(|| "—".to_owned()),
                                    BadgeTone::Neutral,
                                )),
                        )
                        .child(wrapped_text(
                            view.summary.clone(),
                            12.5,
                            19.5,
                            theme.text_secondary,
                        )),
                ),
        );

    let mut chips: Vec<Div> = Vec::new();
    if let Some(version) = &view.version {
        chips.push(version_chip(theme, version));
    }
    if let Some(path) = &view.path {
        chips.push(path_chip(theme, path));
    }
    if !chips.is_empty() {
        card = card.child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .children(chips),
        );
    }

    let id_for_rerun = view.id.clone();
    let id_for_details = view.id.clone();
    card = card.child(
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(6.))
            .child(action_button(
                SharedString::from(format!("tools-extended-rerun-{}", view.id)),
                "重新检查",
                Some(IconName::Refresh),
                ButtonVariant::Secondary,
                theme,
                !busy,
                cx.listener(move |this, _, _, cx| {
                    this.start_single_diagnostic(id_for_rerun.clone(), cx);
                }),
            ))
            .child(action_button(
                SharedString::from(format!("tools-extended-details-{}", view.id)),
                if expanded {
                    "收起详情"
                } else {
                    "查看详情"
                },
                Some(IconName::ArrowRight),
                ButtonVariant::Ghost,
                theme,
                true,
                cx.listener(move |this, _, _, cx| {
                    this.toggle_tool_details(&id_for_details, cx);
                }),
            )),
    );
    if expanded {
        card = card.child(extended_agent_details_panel(theme, view));
    }
    card
}

fn custom_token_preview(entry: &CustomToolEntry) -> String {
    match tokenize_version_arguments(&entry.definition.version_arguments) {
        Ok(arguments) if arguments.is_empty() => "（无参数）".to_owned(),
        Ok(arguments) => arguments
            .iter()
            .enumerate()
            .map(|(index, argument)| format!("#{} {}", index + 1, argument))
            .collect::<Vec<_>>()
            .join("\n"),
        Err(error) => format!("参数格式无效：{error}"),
    }
}

fn custom_details_panel(theme: &Theme, entry: &CustomToolEntry) -> Div {
    let definition = &entry.definition;
    let mut panel = detail_panel(theme).child(
        div()
            .text_size(px(12.0))
            .line_height(px(18.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.text_primary)
            .child("自定义工具详情"),
    );
    panel = panel
        .child(info_line(
            theme,
            "类型",
            "自定义 CLI · 可选检查（权重 0，不计入核心评分）",
            false,
            false,
        ))
        .child(info_line(
            theme,
            "工具名称",
            definition.name.clone(),
            false,
            false,
        ))
        .child(info_line(
            theme,
            "命令",
            definition.command.clone(),
            true,
            true,
        ))
        .child(info_line(
            theme,
            "版本参数原文",
            if definition.version_arguments.is_empty() {
                "（未填写，将不带参数运行）".to_owned()
            } else {
                definition.version_arguments.clone()
            },
            true,
            true,
        ))
        .child(info_line(
            theme,
            "独立参数",
            breakable_display(&custom_token_preview(entry)),
            true,
            false,
        ));
    let (check_method, explanation) = match entry.result() {
        Some(result) if !result.check_method.trim().is_empty() => (
            result.check_method.clone(),
            if result.explanation.trim().is_empty() {
                CUSTOM_TOOL_STATIC_EXPLANATION.to_owned()
            } else {
                result.explanation.clone()
            },
        ),
        Some(result) => (
            CUSTOM_TOOL_STATIC_CHECK_METHOD.to_owned(),
            if result.explanation.trim().is_empty() {
                CUSTOM_TOOL_STATIC_EXPLANATION.to_owned()
            } else {
                result.explanation.clone()
            },
        ),
        None => (
            CUSTOM_TOOL_STATIC_CHECK_METHOD.to_owned(),
            CUSTOM_TOOL_STATIC_EXPLANATION.to_owned(),
        ),
    };
    panel = panel
        .child(info_line(theme, "检查方式", check_method, false, false))
        .child(info_line(theme, "说明", explanation, false, false));
    if let Some(version) = entry.version() {
        panel = panel.child(info_line(theme, "版本", version, true, false));
    }
    if let Some(path) = entry.path() {
        panel = panel.child(info_line(theme, "完整路径", path, true, true));
    }
    let checked = entry
        .checked_at()
        .map(display_checked_at)
        .map(|value| format!("{value}（本地时间）"))
        .unwrap_or_else(|| "尚未检查".to_owned());
    panel = panel.child(info_line(theme, "最近检查时间", checked, false, false));
    if let Some(error) = entry.error_message() {
        panel = panel.child(info_line(theme, "错误", error.to_owned(), false, false));
    }
    if let Some(details) = entry.details() {
        panel = panel.child(info_line(
            theme,
            "详细信息",
            details.to_owned(),
            false,
            false,
        ));
    }
    let mut panel = panel;
    for issue in issue_panels(theme, entry.issues()) {
        panel = panel.child(issue);
    }
    panel
}

fn custom_card(
    theme: &Theme,
    entry: &CustomToolEntry,
    expanded: bool,
    any_busy: bool,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let status = entry.status();
    let tone = status.tone();
    let definition = &entry.definition;
    let mut card = card(theme)
        .id(SharedString::from(format!(
            "tools-custom-card-{}",
            definition.id
        )))
        .role(Role::Group)
        .aria_label(format!(
            "{}，自定义 CLI，{}",
            definition.name,
            status.label()
        ))
        .aria_description(entry.summary())
        .w_full()
        .min_w(px(0.))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_start()
                .gap(px(12.))
                .child(icon_well(theme, IconName::Tools, tone_badge(tone), 40.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .w_full()
                                .min_w(px(0.))
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(7.))
                                .child(
                                    div()
                                        .text_size(px(15.5))
                                        .line_height(px(22.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child(definition.name.clone()),
                                )
                                .child(badge(theme, "自定义", BadgeTone::Neutral, None))
                                .child(badge(theme, "CLI", BadgeTone::Info, None))
                                .child(badge(
                                    theme,
                                    status.label(),
                                    tone_badge(tone),
                                    Some(status_icon(status)),
                                )),
                        )
                        .child(wrapped_text(
                            entry.summary(),
                            12.5,
                            19.5,
                            theme.text_secondary,
                        )),
                ),
        );

    let mut chips: Vec<Div> = Vec::new();
    if let Some(version) = entry.version() {
        chips.push(version_chip(theme, &version));
    }
    if let Some(path) = entry.path() {
        chips.push(path_chip(theme, &path));
    }
    if !chips.is_empty() {
        card = card.child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .children(chips),
        );
    }

    let command_summary = safe_truncate(definition.command.trim(), 72);
    let arguments_summary = if definition.version_arguments.trim().is_empty() {
        "（无参数）".to_owned()
    } else {
        safe_truncate(definition.version_arguments.trim(), 96)
    };
    card = card.child(
        inset_panel(theme)
            .w_full()
            .min_w(px(0.))
            .px(px(11.))
            .py(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(definition_summary_row(theme, "命令", command_summary))
            .child(definition_summary_row(theme, "版本参数", arguments_summary)),
    );

    let check_label = match entry.state {
        CustomToolRunState::Pending => "检查",
        CustomToolRunState::Checking => "检查中…",
        CustomToolRunState::Completed(_) | CustomToolRunState::Error { .. } => "重新检查",
    };
    let id_for_check = definition.id.clone();
    let id_for_details = definition.id.clone();
    let action_row = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(6.))
        .child(action_button(
            SharedString::from(format!("tools-custom-check-{}", definition.id)),
            check_label,
            Some(IconName::Shield),
            ButtonVariant::Secondary,
            theme,
            !any_busy,
            cx.listener(move |this, _, window, cx| {
                this.request_custom_check(id_for_check.clone(), window, cx);
            }),
        ))
        .child(action_button(
            SharedString::from(format!("tools-custom-details-{}", definition.id)),
            if expanded {
                "收起详情"
            } else {
                "查看详情"
            },
            Some(IconName::ArrowRight),
            ButtonVariant::Ghost,
            theme,
            true,
            cx.listener(move |this, _, _, cx| {
                this.toggle_tool_details(&id_for_details, cx);
            }),
        ));
    card = card.child(action_row);
    if expanded {
        card = card.child(custom_details_panel(theme, entry));
    }
    card
}

fn field_error(theme: &Theme, error: &str) -> Div {
    wrapped_text(error.to_owned(), 11.8, 18.0, theme.danger_text)
}

fn form_field(
    theme: &Theme,
    label: &'static str,
    hint: Option<&'static str>,
    input: &Entity<TextInput>,
    error: Option<&str>,
) -> Div {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(field_label(theme, label, hint))
        .child(input.clone())
        .when_some(error.map(str::to_owned), |this, message| {
            this.child(field_error(theme, &message))
        })
}

fn add_tool_form(
    theme: &Theme,
    state: &ToolsState,
    refs: &ToolsViewRefs,
    cx: &mut Context<RootView>,
) -> Div {
    let form = state.form();
    let mut body = card(theme)
        .w_full()
        .min_w(px(0.))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .child(section_title(theme, "添加自定义工具"))
                .child(badge(theme, "保存不执行", BadgeTone::Info, Some(IconName::Shield))),
        )
        .child(wrapped_text(
            "填写名称、命令与版本参数。保存只会把定义写入本机 JSON 配置文件；添加、保存和重启加载都不会解析命令或启动进程。",
            12.0,
            19.0,
            theme.text_muted,
        ))
        .child(form_field(
            theme,
            "工具名称",
            Some("显示在清单中，可输入中文"),
            refs.name_input,
            form.name_error.as_deref(),
        ))
        .child(form_field(
            theme,
            "命令或可执行文件路径",
            Some("例如 where.exe 或完整路径"),
            refs.command_input,
            form.command_error.as_deref(),
        ))
        .child(form_field(
            theme,
            "版本参数",
            Some("可选；空白分隔，双引号保留空格"),
            refs.arguments_input,
            form.arguments_error.as_deref(),
        ));
    if let Some(form_error) = &form.form_error {
        body = body.child(callout(
            theme,
            BadgeTone::Danger,
            IconName::Alert,
            "保存失败",
            form_error.clone(),
        ));
    }
    body = body
        .child(
            inset_panel(theme)
                .w_full()
                .min_w(px(0.))
                .px(px(11.))
                .py(px(8.))
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    div()
                        .mt(px(1.))
                        .flex_none()
                        .child(icon_well(theme, IconName::Shield, BadgeTone::Info, 24.0)),
                )
                .child(wrapped_text(
                    "参数会逐个作为独立 argv 传递，不经过 shell、管道或变量展开；双引号内可用 \\\" 表示字面引号、\\\\ 表示反斜杠。批处理脚本参数仍受安全白名单限制。",
                    11.8,
                    18.5,
                    theme.text_muted,
                )),
        )
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .child(button(
                    "tools-save-custom-button",
                    "保存自定义工具",
                    Some(IconName::Check),
                    ButtonVariant::Primary,
                    theme,
                    Some(refs.save_focus),
                    true,
                    cx.listener(|this, _, window, cx| {
                        this.submit_custom_tool(window, cx);
                    }),
                ))
                .child(button(
                    "tools-cancel-form-button",
                    "取消",
                    Some(IconName::Close),
                    ButtonVariant::Secondary,
                    theme,
                    Some(refs.form_cancel_focus),
                    true,
                    cx.listener(|this, _, window, cx| {
                        this.close_tools_form(window, cx);
                    }),
                )),
        );
    body
}

fn render_custom_section(
    theme: &Theme,
    state: &ToolsState,
    refs: &ToolsViewRefs,
    any_busy: bool,
    cx: &mut Context<RootView>,
) -> Div {
    let form_open = state.form().open;
    let mut section = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_start()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .flex_wrap()
                                .child(section_title(theme, "自定义工具"))
                                .child(badge(
                                    theme,
                                    format!("{} 项", state.custom_entries().len()),
                                    BadgeTone::Neutral,
                                    None,
                                )),
                        )
                        .child(wrapped_text(
                            "保存定义不会执行；每次点击“检查”都会先弹出确认层，展示解析路径与逐个参数，只有明确确认后才在后台启动本机进程。",
                            12.2,
                            19.0,
                            theme.text_muted,
                        )),
                )
                .child(
                    div().flex_none().child(button(
                        "tools-add-custom-button",
                        if form_open {
                            "收起表单"
                        } else {
                            "添加自定义工具"
                        },
                        Some(if form_open {
                            IconName::Close
                        } else {
                            IconName::Tools
                        }),
                        ButtonVariant::Secondary,
                        theme,
                        Some(refs.add_focus),
                        true,
                        cx.listener(|this, _, window, cx| {
                            this.toggle_tools_form(window, cx);
                        }),
                    )),
                ),
        );

    if let Some(error) = state.load_error() {
        section = section.child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(callout(
                    theme,
                    BadgeTone::Danger,
                    IconName::Alert,
                    "自定义工具加载失败",
                    error.to_owned(),
                ))
                .child(div().flex().items_center().gap(px(8.)).child(button(
                    "tools-reload-custom-button",
                    "重试加载",
                    Some(IconName::Refresh),
                    ButtonVariant::Secondary,
                    theme,
                    Some(refs.reload_focus),
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.reload_custom_tools(cx);
                    }),
                ))),
        );
    }
    if let Some(notice) = state.saved_notice() {
        section = section.child(callout(
            theme,
            BadgeTone::Accent,
            IconName::Check,
            "已保存，尚未执行",
            notice.to_owned(),
        ));
    }
    if form_open {
        section = section.child(add_tool_form(theme, state, refs, cx));
    }

    if state.custom_entries().is_empty() {
        if state.load_error().is_none() {
            section = section.child(
                inset_panel(theme)
                    .w_full()
                    .min_w(px(0.))
                    .p(px(15.))
                    .flex()
                    .items_start()
                    .gap(px(12.))
                    .child(icon_well(theme, IconName::Info, BadgeTone::Info, 36.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child("还没有自定义工具"),
                            )
                            .child(wrapped_text(
                                "如果某个本机 AI Coding 工具不在内置清单中，可以点击右上方“添加自定义工具”。保存只写入本机定义；检查前会要求你确认将要运行的程序和参数。",
                                12.0,
                                19.0,
                                theme.text_muted,
                            )),
                    ),
            );
        }
    } else {
        let cards = state
            .custom_entries()
            .iter()
            .map(|entry| {
                let key = entry.definition.id.clone();
                custom_card(theme, entry, state.is_details_open(&key), any_busy, cx)
            })
            .collect::<Vec<_>>();
        section = section.child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .children(cards),
        );
    }
    section.child(wrapped_text(
        "自定义工具是可选检查，权重为 0，不计入核心评分；其结果只在本会话展示，不写入环境检测快照。",
        11.5,
        18.0,
        theme.text_faint,
    ))
}

fn completed_tools_text(views: &[BuiltinToolView]) -> String {
    let mut discovered = 0usize;
    let mut attention = 0usize;
    let mut unverifiable = 0usize;
    let mut gui_unconfirmed = 0usize;
    let mut not_found = 0usize;
    let mut failed = 0usize;
    let mut waiting = 0usize;
    let mut skipped = 0usize;
    for view in views {
        match view.status {
            ToolStatus::Discovered => discovered += 1,
            ToolStatus::NeedsAttention => attention += 1,
            ToolStatus::Unverifiable => unverifiable += 1,
            ToolStatus::GuiUnconfirmed => gui_unconfirmed += 1,
            ToolStatus::NotFound => not_found += 1,
            ToolStatus::OptionalMissing => skipped += 1,
            ToolStatus::CheckFailed => failed += 1,
            ToolStatus::Waiting | ToolStatus::PendingConfirmation | ToolStatus::Checking => {
                waiting += 1
            }
            ToolStatus::Skipped | ToolStatus::Cancelled => skipped += 1,
        }
    }
    format!(
        "共检查内置工具 {} 项：已发现 {discovered} · 需注意 {attention} · 已安装但无法验证 {unverifiable} · GUI 无法确认 {gui_unconfirmed} · 未发现 {not_found} · 检查失败 {failed} · 已跳过 {skipped} · 等待检查 {waiting}。这里只展示原始结论，不计算健康分。",
        views.len()
    )
}

fn completed_extended_text(views: &[BuiltinToolView]) -> String {
    let mut discovered = 0usize;
    let mut attention = 0usize;
    let mut unverifiable = 0usize;
    let mut optional_missing = 0usize;
    let mut failed = 0usize;
    let mut cancelled = 0usize;
    let mut skipped = 0usize;
    let mut waiting = 0usize;
    for view in views {
        match view.status {
            ToolStatus::Discovered => discovered += 1,
            ToolStatus::NeedsAttention => attention += 1,
            ToolStatus::Unverifiable => unverifiable += 1,
            ToolStatus::OptionalMissing => optional_missing += 1,
            ToolStatus::CheckFailed => failed += 1,
            ToolStatus::Cancelled => cancelled += 1,
            ToolStatus::Skipped => skipped += 1,
            ToolStatus::Waiting
            | ToolStatus::PendingConfirmation
            | ToolStatus::Checking
            | ToolStatus::NotFound
            | ToolStatus::GuiUnconfirmed => waiting += 1,
        }
    }
    format!(
        "扩展可选 Agent {} 项：已发现 {discovered} · 需注意 {attention} · 已安装但无法验证 {unverifiable} · 未发现（可选） {optional_missing} · 检查失败 {failed} · 已取消 {cancelled} · 已跳过 {skipped} · 等待检查 {waiting}。这些是权重 0 的可选扩展，不计入核心评分或覆盖率。",
        views.len()
    )
}

fn tools_control_copy(
    diagnostics: &DiagnosticsState,
    views: &[BuiltinToolView],
    extended_views: &[BuiltinToolView],
) -> (String, String) {
    match diagnostics.phase() {
        DiagnosticPhase::Idle => (
            "尚未检查 Coding 工具".to_owned(),
            "点击“检查全部工具”，将在后台通过共享诊断编排器检查 6 项内置工具（4 个必需 CLI + 2 个可选 GUI），以及 5 项扩展可选 Agent CLI（权重 0，不计入健康分）；未检测的卡片保持等待态，不会显示成通过或失败。自定义工具不会随此操作运行。"
                .to_owned(),
        ),
        DiagnosticPhase::Running { kind, .. } => {
            let title = if kind.is_tools() {
                "正在检查全部工具（含扩展可选 Agent）"
            } else if kind.is_single() {
                "正在重新检查单个项目"
            } else {
                "正在检查环境（包含 Coding 工具）"
            };
            (
                title.to_owned(),
                "检测在后台线程执行，可继续浏览或滚动页面；与“环境检测”共享同一运行通道，同一时间只允许一个检查运行。取消后不会发布半成品，并保留上一份完整快照。"
                    .to_owned(),
            )
        }
        DiagnosticPhase::Cancelling { .. } => (
            "正在取消检查".to_owned(),
            "正在等待当前检查安全停止，本次半成品不会发布；上一份完整结果保持不变。".to_owned(),
        ),
        DiagnosticPhase::Completed => (
            "检查完成".to_owned(),
            match diagnostics.snapshot() {
                Some(_) => format!(
                    "{} {}",
                    completed_tools_text(views),
                    completed_extended_text(extended_views)
                ),
                None => "检查完成，但当前没有可显示的结果。".to_owned(),
            },
        ),
        DiagnosticPhase::Cancelled => (
            "已取消本次检查".to_owned(),
            if diagnostics.snapshot().is_some() {
                "本次运行已取消，没有发布半成品；上一份完整快照仍然有效，可继续查看或稍后重新检查。".to_owned()
            } else {
                "本次运行已取消，尚未生成完整结果；可稍后重新检查内置工具。".to_owned()
            },
        ),
        DiagnosticPhase::Failed { message } => (
            "检查未能完成".to_owned(),
            if diagnostics.snapshot().is_some() {
                format!("{message} 已保留上一份完整快照；请稍后重试。")
            } else {
                format!("{message} 当前尚无完整结果；请稍后重试。")
            },
        ),
    }
}

pub fn render(
    theme: &Theme,
    compact: bool,
    state: &ToolsState,
    diagnostics: &DiagnosticsState,
    refs: &ToolsViewRefs,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let views = builtin_tool_views(diagnostics.snapshot());
    let extended_views = extended_agent_tool_views(diagnostics.snapshot());
    let diagnostics_busy = diagnostics.is_busy();
    let custom_busy = state.is_custom_busy();
    let any_busy = diagnostics_busy || custom_busy;
    let phase_tone = diagnostic_phase_tone(diagnostics.phase());
    let (control_title, control_description) =
        tools_control_copy(diagnostics, &views, &extended_views);
    let progress_text = diagnostics.progress_text();
    let progress_fraction = diagnostics.progress_fraction();
    let custom_checking_name = state
        .custom_checking_entry()
        .map(|entry| entry.definition.name.clone());
    let custom_cancel_requested = state.custom_cancel_requested();

    let icon_tone = match diagnostics.phase() {
        DiagnosticPhase::Idle | DiagnosticPhase::Completed => BadgeTone::Accent,
        DiagnosticPhase::Failed { .. } => BadgeTone::Danger,
        DiagnosticPhase::Cancelling { .. } | DiagnosticPhase::Cancelled => BadgeTone::Warning,
        DiagnosticPhase::Running { .. } => BadgeTone::Info,
    };

    let mut controls = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(8.));
    match diagnostics.phase() {
        DiagnosticPhase::Running { .. } => {
            controls = controls.child(button(
                "tools-cancel-button",
                "取消检查",
                Some(IconName::Close),
                ButtonVariant::Danger,
                theme,
                Some(refs.cancel_focus),
                true,
                cx.listener(|this, _, _, cx| this.cancel_diagnostics(cx)),
            ));
        }
        DiagnosticPhase::Cancelling { .. } => {
            controls = controls.child(button(
                "tools-cancelling-button",
                "正在取消…",
                Some(IconName::Clock),
                ButtonVariant::Secondary,
                theme,
                None,
                false,
                cx.listener(|_, _, _, _| {}),
            ));
        }
        _ => {
            controls = controls.child(button(
                "tools-run-all-button",
                "检查全部工具",
                Some(IconName::Refresh),
                ButtonVariant::Primary,
                theme,
                Some(refs.run_all_focus),
                !any_busy,
                cx.listener(|this, _, _, cx| this.start_tools_check(cx)),
            ));
        }
    }

    let mut control_card = card(theme)
        .id("tools-control-card")
        .w_full()
        .min_w(px(0.))
        .p(px(20.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_start()
                .gap(px(14.))
                .child(icon_well(theme, IconName::Tools, icon_tone, 48.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .child(
                            div()
                                .w_full()
                                .min_w(px(0.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(status_badge(theme, diagnostics.status_label(), phase_tone)),
                        )
                        .child(
                            div()
                                .text_size(px(18.0))
                                .line_height(px(25.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .whitespace_normal()
                                .child(control_title),
                        )
                        .when_some(progress_text, |this, line| {
                            this.child(
                                div()
                                    .w_full()
                                    .min_w(px(0.))
                                    .text_size(px(13.0))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(
                                        if matches!(
                                            diagnostics.phase(),
                                            DiagnosticPhase::Cancelling { .. }
                                        ) {
                                            theme.warning_text
                                        } else {
                                            theme.accent_text
                                        },
                                    )
                                    .whitespace_normal()
                                    .child(line),
                            )
                        })
                        .child(wrapped_text(
                            control_description,
                            12.5,
                            20.0,
                            theme.text_secondary,
                        )),
                ),
        );
    if let Some(fraction) = progress_fraction {
        let bar_color = if matches!(diagnostics.phase(), DiagnosticPhase::Cancelling { .. }) {
            theme.warning
        } else {
            theme.accent
        };
        control_card = control_card.child(
            div()
                .id("tools-progress-bar")
                .role(Role::ProgressIndicator)
                .aria_label("工具检查进度")
                .aria_value(format!("{:.0}%", fraction * 100.0))
                .w_full()
                .h(px(6.))
                .rounded_full()
                .bg(theme.bg_control_disabled)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(fraction))
                        .rounded_full()
                        .bg(bar_color),
                ),
        );
    }
    if let Some(name) = custom_checking_name {
        let mut row = div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(8.))
            .rounded(px(theme.radius_md))
            .border_1()
            .border_color(theme.info_border)
            .bg(theme.info_soft)
            .px(px(12.))
            .py(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(140.))
                    .text_size(px(12.0))
                    .line_height(px(19.))
                    .text_color(theme.info_text)
                    .whitespace_normal()
                    .child(format!(
                        "自定义工具「{}」正在后台执行已确认的检查…",
                        safe_truncate(&name, 40)
                    )),
            );
        if custom_cancel_requested {
            row = row.child(button(
                "tools-custom-cancelling-button",
                "正在取消…",
                Some(IconName::Clock),
                ButtonVariant::Secondary,
                theme,
                None,
                false,
                cx.listener(|_, _, _, _| {}),
            ));
        } else {
            row = row.child(
                button(
                    "tools-cancel-custom-button",
                    "取消自定义检查",
                    Some(IconName::Close),
                    ButtonVariant::Danger,
                    theme,
                    Some(refs.custom_cancel_focus),
                    true,
                    cx.listener(|this, _, _, cx| this.cancel_custom_check(cx)),
                )
                .h(px(32.))
                .px(px(10.))
                .text_size(px(11.5)),
            );
        }
        control_card = control_card.child(row);
    }
    control_card = control_card.child(controls);
    if let Some(snapshot) = diagnostics.snapshot() {
        control_card = control_card.child(
            div()
                .w_full()
                .min_w(px(0.))
                .text_size(px(11.0))
                .line_height(px(17.))
                .text_color(theme.text_faint)
                .whitespace_normal()
                .child(format!(
                    "当前共享快照：{} · 范围 {} · {} 项结果（其中环境检测项也会在“环境检测”页展示）",
                    snapshot.completed_at,
                    snapshot.scope,
                    snapshot.results.len()
                )),
        );
    }

    let cli_views: Vec<&BuiltinToolView> = views
        .iter()
        .filter(|view| view.kind == ToolKind::Cli)
        .collect();
    let gui_views: Vec<&BuiltinToolView> = views
        .iter()
        .filter(|view| view.kind == ToolKind::Gui)
        .collect();
    let cli_cards: Vec<Stateful<Div>> = cli_views
        .iter()
        .map(|view| builtin_card(theme, view, state.is_details_open(&view.id), any_busy, cx))
        .collect();
    let gui_cards: Vec<Stateful<Div>> = gui_views
        .iter()
        .map(|view| builtin_card(theme, view, state.is_details_open(&view.id), any_busy, cx))
        .collect();
    let extended_cards: Vec<Stateful<Div>> = extended_views
        .iter()
        .map(|view| extended_agent_card(theme, view, state.is_details_open(&view.id), any_busy, cx))
        .collect();

    let page = scrollable_page("tools-page").child(
        page_body(compact)
            .child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(16.))
                    .child(
                        div().flex_1().min_w(px(0.)).child(page_header(
                            theme,
                            "CODING TOOLS",
                            "Coding 工具",
                            "本机 AI 开发工具清单：始终列出 4 个必需 CLI 与 2 个可选 GUI；下方另列 5 项扩展可选 Agent CLI（权重 0，不计入核心评分）。只报告可验证的发现，GUI 被找到不代表 CLI 可用。",
                        )),
                    )
                    .child(
                        div()
                            .flex_none()
                            .pt(px(4.))
                            .child(status_badge(
                                theme,
                                diagnostics.status_label(),
                                phase_tone,
                            )),
                    ),
            )
            .child(control_card)
            .child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .flex_wrap()
                            .child(section_title(theme, "内置工具"))
                            .child(badge(theme, "4 必需 CLI", BadgeTone::Accent, None))
                            .child(badge(theme, "2 可选 GUI", BadgeTone::Info, None)),
                    )
                    .child(wrapped_text(
                        "命令行工具与桌面应用分组独立判断。等待检查的卡片不显示版本或路径；结果只来自共享编排器的真实快照。",
                        12.2,
                        19.0,
                        theme.text_muted,
                    )),
            )
            .child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .flex_wrap()
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child("命令行工具 · 必需"),
                            )
                            .child(badge(theme, "PATH + 固定 --version", BadgeTone::Neutral, None)),
                    )
                    .child(wrapped_text(
                        "检查会静态解析命令入口，并经安全进程运行器执行唯一的固定参数 --version；不进入交互模式，不读取账号或项目。",
                        12.0,
                        19.0,
                        theme.text_muted,
                    ))
                    .children(cli_cards),
            )
            .child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .flex_wrap()
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child("桌面应用 · 可选 GUI"),
                            )
                            .child(badge(theme, "只读位置检查", BadgeTone::Neutral, None)),
                    )
                    .child(wrapped_text(
                        "只读检查有限的常见安装目录与 App Paths 登记；不启动 GUI、不查询版本、不递归扫描磁盘，也绝不作为任何 CLI 可用的证据。",
                        12.0,
                        19.0,
                        theme.text_muted,
                    ))
                    .children(gui_cards),
            )
            .child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(section_title(theme, "更多 Agent 生态（可选）"))
                            .child(badge(theme, "5 个可选 CLI", BadgeTone::Info, None))
                            .child(badge(
                                theme,
                                "权重 0 · 不计入核心评分",
                                BadgeTone::Neutral,
                                None,
                            )),
                    )
                    .child(wrapped_text(
                        "以下为扩展可选 Agent CLI 检测：只解析 PATH 中的可执行入口并执行固定参数 --version，不进入交互模式，不检查编辑器 GUI、账号或模型配置。未发现时显示“未发现（可选）”，不计分、不降低覆盖率；检查全部工具、进度、取消与互斥仍共享同一后台运行通道。",
                        12.0,
                        19.0,
                        theme.text_muted,
                    ))
                    .children(extended_cards),
            )
            .child(render_custom_section(
                theme,
                state,
                refs,
                any_busy,
                cx,
            ))
            .child(callout(
                theme,
                BadgeTone::Info,
                IconName::Shield,
                "只读探测与逐次确认",
                "内置检查只运行固定版本参数或读取有限安装位置；自定义工具每次检查都需重新确认，确认后才会在后台启动本机进程，超时后终止整个进程树，不保存原始输出，也不修改系统环境。",
            )),
    );
    page.into_any_element()
}

fn plan_tone(status: CustomToolPlanStatus) -> (BadgeTone, IconName, &'static str) {
    match status {
        CustomToolPlanStatus::Ready => (BadgeTone::Info, IconName::Check, "已解析到可执行文件"),
        CustomToolPlanStatus::NotFound => {
            (BadgeTone::Warning, IconName::Alert, "当前未找到，不会执行")
        }
        CustomToolPlanStatus::InvalidArguments => {
            (BadgeTone::Danger, IconName::Alert, "版本参数无效，不会执行")
        }
        CustomToolPlanStatus::LookupFailed => (
            BadgeTone::Danger,
            IconName::Alert,
            "无法解析可执行文件，不会执行",
        ),
    }
}

fn compact_notice(
    theme: &Theme,
    tone: BadgeTone,
    icon_name: IconName,
    title: &'static str,
    body: String,
) -> Div {
    let (background, foreground, border) = match tone {
        BadgeTone::Neutral => (theme.bg_badge_neutral, theme.text_secondary, theme.border),
        BadgeTone::Accent => (theme.accent_soft, theme.accent_text, theme.accent_border),
        BadgeTone::Warning => (theme.warning_soft, theme.warning_text, theme.warning_border),
        BadgeTone::Danger => (theme.danger_soft, theme.danger_text, theme.danger_border),
        BadgeTone::Info => (theme.info_soft, theme.info_text, theme.info_border),
    };
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_start()
        .gap(px(9.))
        .rounded(px(theme.radius_md))
        .border_1()
        .border_color(border)
        .bg(background)
        .px(px(11.))
        .py(px(9.))
        .child(
            div()
                .mt(px(1.))
                .flex_none()
                .child(icon(icon_name, 16.0, foreground)),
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
                        .text_size(px(12.5))
                        .line_height(px(19.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(foreground)
                        .child(title),
                )
                .child(wrapped_text(body, 12.0, 18.5, theme.text_secondary)),
        )
}

fn resolved_path_text(plan: &vibecheck_core::CustomToolProbePlan) -> String {
    match plan.status {
        CustomToolPlanStatus::Ready => plan
            .executable_path
            .as_deref()
            .map(breakable_display)
            .unwrap_or_else(|| "当前未找到，不会执行。".to_owned()),
        CustomToolPlanStatus::NotFound => "当前未找到，不会执行。".to_owned(),
        CustomToolPlanStatus::InvalidArguments => "版本参数无效，未解析路径，不会执行。".to_owned(),
        CustomToolPlanStatus::LookupFailed => {
            "静态解析时发生内部异常，未解析路径，不会执行。".to_owned()
        }
    }
}

/// Per-check confirmation layer. Only the explicit "确认并检查" button calls
/// back into `RootView::confirm_custom_check`; backdrop, Escape and "取消"
/// discard the layer without probing.
pub fn render_custom_confirmation(
    theme: &Theme,
    confirmation: &CustomToolConfirmation,
    cancel_focus: &FocusHandle,
    confirm_focus: &FocusHandle,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let plan = &confirmation.plan;
    let definition = &confirmation.definition;
    let (banner_tone, banner_icon, banner_title) = plan_tone(plan.status);
    let (icon_tone, banner_icon) = match banner_tone {
        BadgeTone::Warning => (BadgeTone::Warning, banner_icon),
        BadgeTone::Danger => (BadgeTone::Danger, banner_icon),
        _ => (BadgeTone::Info, banner_icon),
    };
    let path_text = resolved_path_text(plan);
    let path_color = match plan.status {
        CustomToolPlanStatus::Ready => theme.accent_text,
        CustomToolPlanStatus::NotFound
        | CustomToolPlanStatus::InvalidArguments
        | CustomToolPlanStatus::LookupFailed => theme.warning_text,
    };

    let program_text = match plan.executable_path.as_deref() {
        Some(path) => breakable_display(path),
        None => format!("{}（未解析到可执行文件）", definition.command),
    };
    let mut argv_panel = inset_panel(theme)
        .w_full()
        .min_w(px(0.))
        .px(px(10.))
        .py(px(7.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    div()
                        .w(px(46.))
                        .flex_none()
                        .font(mono_font())
                        .text_size(px(10.5))
                        .line_height(px(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.accent_text)
                        .child("程序"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .font(mono_font())
                        .text_size(px(11.8))
                        .line_height(px(18.))
                        .text_color(theme.text_primary)
                        .whitespace_normal()
                        .child(program_text),
                ),
        );
    if plan.arguments.is_empty() {
        let empty_label = match plan.status {
            CustomToolPlanStatus::InvalidArguments => "（版本参数无效，未生成任何参数）",
            CustomToolPlanStatus::Ready => "（无版本参数，将不带参数启动）",
            CustomToolPlanStatus::NotFound | CustomToolPlanStatus::LookupFailed => {
                "（无版本参数；当前未解析到可执行文件）"
            }
        };
        argv_panel = argv_panel.child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .w(px(46.))
                        .flex_none()
                        .font(mono_font())
                        .text_size(px(10.5))
                        .line_height(px(18.))
                        .text_color(theme.text_muted)
                        .child("参数"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(12.0))
                        .line_height(px(18.))
                        .text_color(theme.text_secondary)
                        .child(empty_label),
                ),
        );
    } else {
        for (index, argument) in plan.arguments.iter().enumerate() {
            argv_panel = argv_panel.child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(
                        div()
                            .w(px(46.))
                            .flex_none()
                            .font(mono_font())
                            .text_size(px(10.5))
                            .line_height(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.info_text)
                            .child(format!("#{}", index + 1)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .font(mono_font())
                            .text_size(px(11.8))
                            .line_height(px(18.))
                            .text_color(theme.text_primary)
                            .whitespace_normal()
                            .child(breakable_display(argument)),
                    ),
            );
        }
    }

    let seconds = (confirmation.timeout_ms as f32 / 1000.0).round();
    let explain = match plan.status {
        CustomToolPlanStatus::Ready => format!(
            "点击“确认并检查”后，将在本机后台启动上述程序，并把每个参数作为独立 argv 传入（不经过 shell 或管道）。超时 {} 毫秒（约 {} 秒）后终止整个进程树；只保留识别出的版本号，不保存原始输出。每次检查都必须重新确认。",
            confirmation.timeout_ms, seconds
        ),
        CustomToolPlanStatus::NotFound => format!(
            "当前未找到对应的可执行文件，不会启动任何进程。点击“确认并检查”后会再次静态解析并记录“未发现”；超时为 {} 毫秒。",
            confirmation.timeout_ms
        ),
        CustomToolPlanStatus::InvalidArguments => format!(
            "版本参数无法拆分为独立 argv，不会启动任何进程。点击“确认并检查”只会记录参数无效的失败结果（超时上限 {} 毫秒）；建议取消并修正参数。",
            confirmation.timeout_ms
        ),
        CustomToolPlanStatus::LookupFailed => format!(
            "静态解析时发生内部异常，不会启动任何进程。点击“确认并检查”只会记录失败结果（超时上限 {} 毫秒）。",
            confirmation.timeout_ms
        ),
    };

    div()
        .id("tools-confirm-backdrop")
        .absolute()
        .top(px(0.))
        .left(px(0.))
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.))
        .bg(theme.overlay_scrim)
        .occlude()
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, window, cx| this.cancel_custom_confirmation(window, cx)),
        )
        .child(
            div()
                .id("tools-confirm-dialog")
                .accessibility_id("tools-confirm-dialog")
                .role(Role::Dialog)
                .aria_label("确认检查自定义工具")
                .aria_description(format!(
                    "确认检查 {}？将显示解析路径和逐个参数，只有明确确认才会在本机启动进程。",
                    definition.name
                ))
                .w(px(580.))
                .max_w(relative(1.0))
                .overflow_hidden()
                .rounded(px(theme.radius_xl))
                .border_1()
                .border_color(theme.border_strong)
                .bg(theme.bg_card)
                .shadow(theme.modal_shadow())
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|_, _, _, cx| cx.stop_propagation()),
                )
                .child(
                    div()
                        .px(px(20.))
                        .py(px(16.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(icon_well(
                            theme,
                            IconName::Shield,
                            icon_tone,
                            42.0,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(
                                    div()
                                        .text_size(px(17.5))
                                        .line_height(px(24.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme.text_primary)
                                        .whitespace_normal()
                                        .child("确认检查自定义工具"),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .min_w(px(0.))
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap(px(7.))
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .line_height(px(19.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_secondary)
                                                .whitespace_normal()
                                                .child(safe_truncate(&definition.name, 64)),
                                        )
                                        .child(badge(
                                            theme,
                                            "自定义 CLI",
                                            BadgeTone::Info,
                                            None,
                                        )),
                                ),
                        ),
                )
                .child(div().w_full().h(px(1.)).bg(theme.border_subtle))
                .child(
                    div()
                        .id("tools-confirm-body")
                        .w_full()
                        .min_w(px(0.))
                        .max_h(px(392.))
                        .overflow_hidden()
                        .overflow_y_scroll()
                        .scrollbar_width(px(8.))
                        .px(px(20.))
                        .py(px(14.))
                        .child(
                            div()
                                .w_full()
                                .min_w(px(0.))
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .child(compact_notice(
                                    theme,
                                    banner_tone,
                                    banner_icon,
                                    banner_title,
                                    plan.message.clone(),
                                ))
                                .child(
                                    div()
                                        .w_full()
                                        .min_w(px(0.))
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .line_height(px(18.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.text_muted)
                                                .child("解析到的完整路径"),
                                        )
                                        .child(
                                            inset_panel(theme)
                                                .w_full()
                                                .min_w(px(0.))
                                                .px(px(10.))
                                                .py(px(7.))
                                                .font(mono_font())
                                                .text_size(px(12.0))
                                                .line_height(px(19.))
                                                .text_color(path_color)
                                                .whitespace_normal()
                                                .child(path_text),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .min_w(px(0.))
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .line_height(px(18.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.text_muted)
                                                .child("将要使用的程序与参数（逐个独立 argv，只读预览）"),
                                        )
                                        .child(argv_panel),
                                )
                                .child(compact_notice(
                                    theme,
                                    BadgeTone::Warning,
                                    IconName::Info,
                                    "执行边界",
                                    explain,
                                )),
                        ),
                )
                .child(div().w_full().h(px(1.)).bg(theme.border_subtle))
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.))
                        .bg(theme.bg_card_alt)
                        .px(px(20.))
                        .py(px(13.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(11.3))
                                .line_height(px(17.))
                                .text_color(theme.text_faint)
                                .whitespace_normal()
                                .child("仅本次确认有效，不提供“总是允许”；取消、关闭或点击遮罩都不会执行。"),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(button(
                                    "tools-confirm-cancel-button",
                                    "取消",
                                    Some(IconName::Close),
                                    ButtonVariant::Secondary,
                                    theme,
                                    Some(cancel_focus),
                                    true,
                                    cx.listener(|this, _, window, cx| {
                                        this.cancel_custom_confirmation(window, cx);
                                    }),
                                ))
                                .child(button(
                                    "tools-confirm-accept-button",
                                    "确认并检查",
                                    Some(IconName::Check),
                                    ButtonVariant::Primary,
                                    theme,
                                    Some(confirm_focus),
                                    true,
                                    cx.listener(|this, _, window, cx| {
                                        this.confirm_custom_check(window, cx);
                                    }),
                                )),
                        ),
                ),
        )
}
