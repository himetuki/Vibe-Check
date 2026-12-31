//! Reports route: source/scope/format/custom selection, redacted preview and
//! copy/export actions. Every action operates on the single [`ReportDocument`]
//! held by [`ReportsState`]; the view never assembles report text itself.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FocusHandle, FontWeight, Hsla, IntoElement, Role,
    SharedString, Stateful, Toggled, Window, div, px,
};

use vibecheck_core::{
    CATEGORY_ORDER, DiagnosticCategory, DiagnosticSnapshot, HistoryEntry, ReportFormat, ReportScope,
};

use crate::controller::{
    DiagnosticCheckerInfo, ExportUiState, PreviewStatus, RECENT_HISTORY_LIMIT, RecentHistoryStatus,
    ReportSourceState, ReportsState, Route, format_local_datetime, scope_display_label,
};
use crate::ui::assets::{IconName, icon};
use crate::ui::components::{
    BadgeTone, ButtonVariant, badge, button, card, code_chip, divider, icon_well, inset_panel,
    page_body, page_header, scrollable_page, section_title, tone_colors,
};
use crate::ui::root::RootView;
use crate::ui::theme::{Theme, mono_font};

/// Focus handles owned by `RootView` for Reports controls.
pub struct ReportsViewRefs<'a> {
    pub scope_focus: &'a [FocusHandle; 5],
    pub format_focus: &'a [FocusHandle; 2],
    pub custom_focus: &'a [FocusHandle; 4],
    pub source_current_focus: &'a FocusHandle,
    pub history_source_focus: &'a [FocusHandle; RECENT_HISTORY_LIMIT],
    pub copy_focus: &'a FocusHandle,
    pub export_markdown_focus: &'a FocusHandle,
    pub export_json_focus: &'a FocusHandle,
    pub retry_history_focus: &'a FocusHandle,
    pub empty_action_focus: &'a FocusHandle,
}

fn wrapped(text: impl Into<SharedString>, size: f32, line_height: f32, color: Hsla) -> Div {
    div()
        .w_full()
        .min_w(px(0.))
        .text_size(px(size))
        .line_height(px(line_height))
        .text_color(color)
        .whitespace_normal()
        .child(text.into())
}

fn inline_notice(
    theme: &Theme,
    tone: BadgeTone,
    icon_name: IconName,
    text: impl Into<SharedString>,
) -> Div {
    let (background, foreground, border) = tone_colors(theme, tone);
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_start()
        .gap(px(8.))
        .rounded(px(theme.radius_sm))
        .border_1()
        .border_color(border)
        .bg(background)
        .px(px(10.))
        .py(px(8.))
        .child(
            div()
                .mt(px(1.))
                .flex_none()
                .child(icon(icon_name, 15.0, foreground)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(12.0))
                .line_height(px(18.))
                .text_color(theme.text_secondary)
                .whitespace_normal()
                .child(text.into()),
        )
}

fn group_label(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.5))
        .line_height(px(18.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text_primary)
        .child(text.into())
}

fn compact_action<F, I>(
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
    .h(px(32.))
    .px(px(10.))
    .text_size(px(12.0))
}

fn category_radio_dot(theme: &Theme, selected: bool) -> Div {
    div()
        .size(px(16.))
        .flex_none()
        .rounded_full()
        .border_1()
        .border_color(if selected {
            theme.accent
        } else {
            theme.border_strong
        })
        .flex()
        .items_center()
        .justify_center()
        .when(selected, |this| {
            this.child(div().size(px(8.)).rounded_full().bg(theme.accent))
        })
}

fn category_checkbox(theme: &Theme, selected: bool) -> Div {
    div()
        .size(px(18.))
        .flex_none()
        .rounded(px(5.))
        .border_1()
        .border_color(if selected {
            theme.accent
        } else {
            theme.border_strong
        })
        .bg(if selected {
            theme.accent
        } else {
            theme.bg_input
        })
        .flex()
        .items_center()
        .justify_center()
        .when(selected, |this| {
            this.child(icon(IconName::Check, 12.0, theme.text_on_accent))
        })
}

/// Clickable single-select row used for the current snapshot and history rows.
fn selectable_row<F>(
    theme: &Theme,
    id: SharedString,
    label: String,
    subtitle: String,
    selected: bool,
    focus: &FocusHandle,
    role: Role,
    on_click: F,
) -> Stateful<Div>
where
    F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
{
    let border = if selected {
        theme.accent_border
    } else {
        theme.border_subtle
    };
    let background = if selected {
        theme.accent_soft
    } else {
        theme.bg_card_alt
    };
    let hover_background = if selected {
        theme.accent_soft_hover
    } else {
        theme.bg_control_hover
    };
    let hover_border = if selected {
        theme.accent_border
    } else {
        theme.border_strong
    };
    let focused_border = theme.border_focus;
    let focus_ring = theme.focus_ring_shadow();
    div()
        .id(id.clone())
        .accessibility_id(id)
        .role(role)
        .aria_label(if selected {
            format!("{label}，已选择")
        } else {
            format!("{label}，未选择")
        })
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(9.))
        .px(px(9.))
        .py(px(7.))
        .rounded(px(theme.radius_sm))
        .border_1()
        .border_color(border)
        .bg(background)
        .cursor_pointer()
        .tab_stop(true)
        .track_focus(focus)
        .focus(move |style| style.border_color(focused_border).shadow(focus_ring))
        .hover(move |style| style.bg(hover_background).border_color(hover_border))
        .on_click(on_click)
        .child(category_radio_dot(theme, selected))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.))
                        .text_size(px(12.3))
                        .line_height(px(17.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .whitespace_nowrap()
                        .child(label),
                )
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.))
                        .text_size(px(10.8))
                        .line_height(px(15.))
                        .text_color(theme.text_muted)
                        .whitespace_normal()
                        .child(subtitle),
                ),
        )
}

fn static_selected_history_row(theme: &Theme, label: String, subtitle: String) -> Div {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(9.))
        .px(px(9.))
        .py(px(7.))
        .rounded(px(theme.radius_sm))
        .border_1()
        .border_color(theme.accent_border)
        .bg(theme.accent_soft)
        .child(category_radio_dot(theme, true))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(
                    div()
                        .text_size(px(12.3))
                        .line_height(px(17.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .whitespace_nowrap()
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(10.8))
                        .line_height(px(15.))
                        .text_color(theme.text_muted)
                        .whitespace_normal()
                        .child(subtitle),
                ),
        )
}

fn custom_category_label(category: DiagnosticCategory) -> &'static str {
    match category {
        DiagnosticCategory::System => "系统基础",
        DiagnosticCategory::Environment => "基础开发环境",
        DiagnosticCategory::CodingTools => "Coding 工具",
        DiagnosticCategory::Mcp => "MCP 配置",
    }
}

fn custom_category_slug(category: DiagnosticCategory) -> &'static str {
    match category {
        DiagnosticCategory::System => "system",
        DiagnosticCategory::Environment => "environment",
        DiagnosticCategory::CodingTools => "coding_tools",
        DiagnosticCategory::Mcp => "mcp",
    }
}

fn preview_badge(theme: &Theme, status: &PreviewStatus) -> Div {
    match status {
        PreviewStatus::Ready => badge(theme, "可预览", BadgeTone::Accent, None),
        PreviewStatus::NoSnapshot => badge(theme, "尚无报告", BadgeTone::Neutral, None),
        PreviewStatus::LoadingHistory { .. } => {
            badge(theme, "读取中", BadgeTone::Info, Some(IconName::Clock))
        }
        PreviewStatus::HistoryMissing { .. } | PreviewStatus::HistoryFailed { .. } => {
            badge(theme, "不可用", BadgeTone::Danger, Some(IconName::Alert))
        }
        PreviewStatus::InvalidSelection(_) => badge(theme, "待选择", BadgeTone::Warning, None),
        PreviewStatus::Error(_) => {
            badge(theme, "生成失败", BadgeTone::Danger, Some(IconName::Alert))
        }
    }
}

fn source_list(
    theme: &Theme,
    reports: &ReportsState,
    current_snapshot: Option<&DiagnosticSnapshot>,
    recent_history: &[HistoryEntry],
    recent_status: &RecentHistoryStatus,
    checker_catalog: &[DiagnosticCheckerInfo],
    refs: &ReportsViewRefs<'_>,
    cx: &mut Context<RootView>,
) -> Div {
    let current_subtitle = match current_snapshot {
        Some(snapshot) => format!(
            "{} · {}",
            format_local_datetime(&snapshot.completed_at),
            scope_display_label(&snapshot.scope, checker_catalog)
        ),
        None => "尚无当前快照 · 请先完成一次检查".to_owned(),
    };
    let mut list = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(selectable_row(
            theme,
            SharedString::from("reports-source-current"),
            "当前最新快照".to_owned(),
            current_subtitle,
            reports.is_current_source(),
            refs.source_current_focus,
            Role::Button,
            cx.listener(|this, _, _, cx| this.reports_select_current(cx)),
        ));

    for (index, entry) in recent_history.iter().take(RECENT_HISTORY_LIMIT).enumerate() {
        let entry_id = entry.id;
        let label = format!("历史记录 #{}", entry.id);
        let subtitle = format!(
            "{} · {}",
            format_local_datetime(&entry.saved_at),
            scope_display_label(&entry.scope, checker_catalog)
        );
        let focus = refs
            .history_source_focus
            .get(index)
            .unwrap_or(&refs.history_source_focus[0]);
        list = list.child(selectable_row(
            theme,
            SharedString::from(format!("reports-source-history-{entry_id}")),
            label,
            subtitle,
            reports.source_history_id() == Some(entry.id),
            focus,
            Role::Button,
            cx.listener(move |this, _, _, cx| {
                this.reports_select_history_source(entry_id, cx);
            }),
        ));
    }

    if let Some(selected_id) = reports.source_history_id()
        && !recent_history.iter().any(|entry| entry.id == selected_id)
    {
        let subtitle = match reports.source() {
            ReportSourceState::HistoryLoaded { snapshot, .. } => format!(
                "{} · {}",
                format_local_datetime(&snapshot.completed_at),
                scope_display_label(&snapshot.scope, checker_catalog)
            ),
            _ => "已选历史记录".to_owned(),
        };
        list = list.child(static_selected_history_row(
            theme,
            format!("历史记录 #{selected_id}"),
            subtitle,
        ));
    }

    if recent_history.is_empty() {
        let message = match recent_status {
            RecentHistoryStatus::Loading => "正在读取最近历史记录…",
            RecentHistoryStatus::Ready => {
                "暂无历史记录。完成检查并开启自动保存后，记录会出现在这里。"
            }
            RecentHistoryStatus::Failed(_) => "最近历史记录读取失败，可在总览页点击“刷新”重试。",
        };
        list = list.child(
            div()
                .pt(px(2.))
                .child(wrapped(message, 11.3, 17.0, theme.text_muted)),
        );
    } else if matches!(recent_status, RecentHistoryStatus::Failed(_)) {
        list = list.child(div().pt(px(2.)).child(wrapped(
            "最近历史列表刷新失败，以下记录可能不是最新。",
            11.3,
            17.0,
            theme.warning_text,
        )));
    }

    list
}

fn custom_panel(
    theme: &Theme,
    reports: &ReportsState,
    refs: &ReportsViewRefs<'_>,
    cx: &mut Context<RootView>,
) -> Div {
    let mut rows: Vec<AnyElement> = Vec::with_capacity(CATEGORY_ORDER.len());
    for (index, category) in CATEGORY_ORDER.into_iter().enumerate() {
        let selected = reports.custom_selected(category);
        let focus = refs
            .custom_focus
            .get(index)
            .unwrap_or(&refs.custom_focus[0]);
        let focused_border = theme.border_focus;
        let focus_ring = theme.focus_ring_shadow();
        let border = if selected {
            theme.accent_border
        } else {
            theme.border_subtle
        };
        let background = if selected {
            theme.accent_soft
        } else {
            theme.bg_card_alt
        };
        let hover_background = if selected {
            theme.accent_soft_hover
        } else {
            theme.bg_control_hover
        };
        rows.push(
            div()
                .id(SharedString::from(format!(
                    "reports-custom-{}",
                    custom_category_slug(category)
                )))
                .accessibility_id(SharedString::from(format!(
                    "reports-custom-{}",
                    custom_category_slug(category)
                )))
                .role(Role::CheckBox)
                .aria_label(format!(
                    "{}：{}",
                    custom_category_label(category),
                    if selected { "已选择" } else { "未选择" }
                ))
                .aria_toggled(if selected {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .py(px(6.))
                .rounded(px(theme.radius_sm))
                .border_1()
                .border_color(border)
                .bg(background)
                .cursor_pointer()
                .tab_stop(true)
                .track_focus(focus)
                .focus(move |style| style.border_color(focused_border).shadow(focus_ring))
                .hover(move |style| style.bg(hover_background))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.reports_toggle_custom(category, cx);
                }))
                .child(category_checkbox(theme, selected))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(12.0))
                        .line_height(px(18.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_primary)
                        .child(custom_category_label(category)),
                )
                .into_any_element(),
        );
    }
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(7.))
        .child(
            div()
                .text_size(px(11.3))
                .line_height(px(17.))
                .text_color(theme.text_muted)
                .child("自定义分类（至少选择一项）"),
        )
        .children(rows)
}

fn preview_placeholder(
    theme: &Theme,
    reports: &ReportsState,
    can_retry_history: bool,
    refs: &ReportsViewRefs<'_>,
    cx: &mut Context<RootView>,
) -> Div {
    match reports.status() {
        PreviewStatus::NoSnapshot => {
            let action = compact_action(
                "reports-go-environment-button",
                "前往环境检测",
                Some(IconName::Environment),
                ButtonVariant::Secondary,
                theme,
                Some(refs.empty_action_focus),
                true,
                cx.listener(|this, _, window, cx| this.navigate(Route::Environment, window, cx)),
            );
            placeholder_block(
                theme,
                IconName::Reports,
                BadgeTone::Neutral,
                "尚未生成报告",
                "还没有可用的诊断结果。请先完成一次检查，再回来查看脱敏报告。",
                Some(action.into_any_element()),
            )
        }
        PreviewStatus::LoadingHistory { id } => placeholder_block(
            theme,
            IconName::Clock,
            BadgeTone::Info,
            "正在读取历史记录",
            &format!("正在载入历史记录 #{id} 的完整快照，请稍候…"),
            None,
        ),
        PreviewStatus::HistoryMissing { id } => placeholder_block(
            theme,
            IconName::Alert,
            BadgeTone::Danger,
            "历史记录已不存在",
            &format!(
                "记录 #{id} 可能已被清理或不在本机历史数据库中。请选择其他历史记录，或切换到当前最新快照。"
            ),
            None,
        ),
        PreviewStatus::HistoryFailed { id, message } => {
            let action = if can_retry_history {
                Some(
                    compact_action(
                        "reports-retry-history-button",
                        "重新读取",
                        Some(IconName::Refresh),
                        ButtonVariant::Secondary,
                        theme,
                        Some(refs.retry_history_focus),
                        true,
                        cx.listener(|this, _, _, cx| this.reports_retry_history(cx)),
                    )
                    .into_any_element(),
                )
            } else {
                None
            };
            placeholder_block(
                theme,
                IconName::Alert,
                BadgeTone::Danger,
                &format!("无法读取历史记录 #{id}"),
                &format!("{message} 本次没有用其他结果显示；可稍后重试。"),
                action,
            )
        }
        PreviewStatus::InvalidSelection(message) => placeholder_block(
            theme,
            IconName::Info,
            BadgeTone::Warning,
            "自定义报告尚未选择分类",
            &format!("{message} 请在“自定义报告”范围下勾选至少一个分类。"),
            None,
        ),
        PreviewStatus::Error(message) => placeholder_block(
            theme,
            IconName::Alert,
            BadgeTone::Danger,
            "报告生成失败",
            message.as_str(),
            None,
        ),
        PreviewStatus::Ready => placeholder_block(
            theme,
            IconName::Reports,
            BadgeTone::Neutral,
            "尚无报告",
            "当前没有可预览的报告内容。",
            None,
        ),
    }
}

fn placeholder_block(
    theme: &Theme,
    icon_name: IconName,
    tone: BadgeTone,
    title: &str,
    body: &str,
    action: Option<AnyElement>,
) -> Div {
    let mut block = inset_panel(theme)
        .w_full()
        .min_w(px(0.))
        .p(px(20.))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(9.))
        .child(icon_well(theme, icon_name, tone, 44.0))
        .child(
            div()
                .text_size(px(16.0))
                .line_height(px(23.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_primary)
                .whitespace_normal()
                .child(title.to_owned()),
        )
        .child(wrapped(body.to_owned(), 12.5, 20.0, theme.text_muted));
    if let Some(action) = action {
        block = block.child(div().pt(px(3.)).child(action));
    }
    block
}

fn report_meta_row(theme: &Theme, reports: &ReportsState) -> Option<Div> {
    let document = reports.document()?;
    let source_label = match reports.source() {
        ReportSourceState::Current => "数据来源：当前最新快照".to_owned(),
        ReportSourceState::HistoryLoaded { id, snapshot } => format!(
            "数据来源：历史记录 #{id}（{}）",
            format_local_datetime(&snapshot.completed_at)
        ),
        _ => "数据来源：历史记录".to_owned(),
    };
    let mut row = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(8.))
        .child(badge(
            theme,
            "已脱敏",
            BadgeTone::Accent,
            Some(IconName::Lock),
        ))
        .child(badge(
            theme,
            document.scope.label_zh().to_owned(),
            BadgeTone::Neutral,
            None,
        ))
        .child(code_chip(
            theme,
            document.format.label_zh().to_owned(),
            BadgeTone::Info,
        ))
        .child(
            div()
                .text_size(px(11.3))
                .line_height(px(17.))
                .text_color(theme.text_muted)
                .whitespace_normal()
                .child(format!(
                    "生成于 {}",
                    format_local_datetime(&document.generated_at)
                )),
        )
        .child(
            div()
                .text_size(px(11.3))
                .line_height(px(17.))
                .text_color(theme.text_muted)
                .whitespace_normal()
                .child(source_label),
        );
    if document.redacted_field_count > 0 {
        row = row.child(
            div()
                .text_size(px(11.3))
                .line_height(px(17.))
                .text_color(theme.accent_text)
                .child(format!(
                    "已清理 {} 处敏感字段",
                    document.redacted_field_count
                )),
        );
    }
    Some(row)
}

pub fn render(
    theme: &Theme,
    compact: bool,
    reports: &ReportsState,
    current_snapshot: Option<&DiagnosticSnapshot>,
    recent_history: &[HistoryEntry],
    recent_status: &RecentHistoryStatus,
    checker_catalog: &[DiagnosticCheckerInfo],
    can_retry_history: bool,
    refs: &ReportsViewRefs<'_>,
    cx: &mut Context<RootView>,
) -> AnyElement {
    // ----- left/top controls ------------------------------------------------
    let mut scope_buttons = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(7.));
    for (index, scope) in ReportScope::ALL.into_iter().enumerate() {
        let selected = reports.scope() == scope;
        let variant = if selected {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        };
        let focus = refs.scope_focus.get(index).unwrap_or(&refs.scope_focus[0]);
        scope_buttons = scope_buttons.child(
            compact_action(
                SharedString::from(format!("reports-scope-{}", scope.slug())),
                scope.label_zh(),
                None,
                variant,
                theme,
                Some(focus),
                true,
                cx.listener(move |this, _, _, cx| this.reports_select_scope(scope, cx)),
            )
            .h(px(30.))
            .px(px(9.))
            .text_size(px(11.8)),
        );
    }

    let mut format_buttons = div().w_full().flex().items_center().gap(px(7.));
    for (index, format) in [ReportFormat::Markdown, ReportFormat::Json]
        .into_iter()
        .enumerate()
    {
        let selected = reports.format() == format;
        let variant = if selected {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        };
        let focus = refs
            .format_focus
            .get(index)
            .unwrap_or(&refs.format_focus[0]);
        format_buttons = format_buttons.child(
            compact_action(
                SharedString::from(format!("reports-format-{}", format.extension())),
                format.label_zh(),
                None,
                variant,
                theme,
                Some(focus),
                true,
                cx.listener(move |this, _, _, cx| this.reports_select_format(format, cx)),
            )
            .h(px(30.))
            .px(px(12.))
            .text_size(px(11.8)),
        );
    }

    let mut controls = card(theme)
        .w_full()
        .min_w(px(0.))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(group_label(theme, "数据来源"))
        .child(source_list(
            theme,
            reports,
            current_snapshot,
            recent_history,
            recent_status,
            checker_catalog,
            refs,
            cx,
        ))
        .child(divider(theme))
        .child(group_label(theme, "报告范围"))
        .child(scope_buttons);
    if reports.scope() == ReportScope::Custom {
        controls = controls.child(custom_panel(theme, reports, refs, cx));
    }
    controls = controls
        .child(divider(theme))
        .child(group_label(theme, "输出格式"))
        .child(format_buttons);

    // ----- preview / actions -------------------------------------------------
    let ready = reports.is_ready();
    let export_busy = reports.export_busy();
    let can_export = ready && !export_busy;

    let actions = div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(7.))
        .child(compact_action(
            "reports-copy-button",
            "复制报告",
            Some(IconName::Copy),
            ButtonVariant::Primary,
            theme,
            Some(refs.copy_focus),
            ready,
            cx.listener(|this, _, _, cx| this.reports_copy(cx)),
        ))
        .child(compact_action(
            "reports-export-markdown-button",
            "导出 Markdown",
            None,
            ButtonVariant::Secondary,
            theme,
            Some(refs.export_markdown_focus),
            can_export,
            cx.listener(|this, _, _, cx| this.reports_export(ReportFormat::Markdown, cx)),
        ))
        .child(compact_action(
            "reports-export-json-button",
            "导出 JSON",
            None,
            ButtonVariant::Secondary,
            theme,
            Some(refs.export_json_focus),
            can_export,
            cx.listener(|this, _, _, cx| this.reports_export(ReportFormat::Json, cx)),
        ));

    let mut preview = card(theme)
        .w_full()
        .min_w(px(0.))
        .p(px(18.))
        .flex()
        .flex_col()
        .gap(px(11.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(section_title(theme, "报告预览"))
                        .child(preview_badge(theme, reports.status())),
                )
                .child(actions),
        );
    if let Some(meta) = report_meta_row(theme, reports) {
        preview = preview.child(meta);
    }
    if let Some(format) = reports.copy_feedback() {
        preview = preview.child(inline_notice(
            theme,
            BadgeTone::Accent,
            IconName::Check,
            format!(
                "已复制 {} 报告到剪贴板，内容与预览一致。",
                format.label_zh()
            ),
        ));
    }
    match reports.export_state() {
        ExportUiState::Idle => {}
        ExportUiState::Working { format } => {
            preview = preview.child(inline_notice(
                theme,
                BadgeTone::Info,
                IconName::Clock,
                format!("正在打开保存窗口并导出 {} 报告…", format.label_zh()),
            ));
        }
        ExportUiState::Succeeded { format, path } => {
            preview = preview.child(inline_notice(
                theme,
                BadgeTone::Accent,
                IconName::Check,
                format!("已导出 {} 报告：{}", format.label_zh(), path.display()),
            ));
        }
        ExportUiState::Cancelled { format } => {
            preview = preview.child(inline_notice(
                theme,
                BadgeTone::Neutral,
                IconName::Info,
                format!("已取消导出 {} 报告，未写入任何文件。", format.label_zh()),
            ));
        }
        ExportUiState::Failed { format, message } => {
            preview = preview.child(inline_notice(
                theme,
                BadgeTone::Danger,
                IconName::Alert,
                format!("导出 {} 报告失败：{message}", format.label_zh()),
            ));
        }
    }

    if ready && let Some(document) = reports.document() {
        let body_height = if compact { 420.0 } else { 552.0 };
        preview = preview.child(
            inset_panel(theme)
                .w_full()
                .min_w(px(0.))
                .h(px(body_height))
                .overflow_hidden()
                .child(
                    div()
                        .id("report-preview-scroll")
                        .accessibility_id("report-preview-scroll")
                        .role(Role::Group)
                        .aria_label("脱敏报告预览")
                        .size_full()
                        .min_w(px(0.))
                        .overflow_y_scroll()
                        .scrollbar_width(px(8.))
                        .child(
                            div()
                                .w_full()
                                .min_w(px(0.))
                                .p(px(16.))
                                .font(mono_font())
                                .text_size(px(11.8))
                                .line_height(px(18.5))
                                .text_color(theme.text_secondary)
                                .whitespace_normal()
                                .child(document.content.clone()),
                        ),
                ),
        );
    } else {
        preview = preview.child(preview_placeholder(
            theme,
            reports,
            can_retry_history,
            refs,
            cx,
        ));
    }

    let workspace = if compact {
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(controls)
            .child(preview)
    } else {
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .items_start()
            .gap(px(16.))
            .child(div().w(px(312.)).flex_none().child(controls))
            .child(div().flex_1().min_w(px(0.)).child(preview))
    };

    scrollable_page("reports-page")
        .child(
            page_body(compact)
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_start()
                        .justify_between()
                        .gap(px(16.))
                        .child(
                            div().flex_1().min_w(px(0.)).child(page_header(
                                theme,
                                "REPORTS",
                                "诊断报告",
                                "把真实检查结果整理成可交给 AI 继续分析的本地材料。预览、复制与导出共用同一份已脱敏报告。",
                            )),
                        )
                        .child(
                            div()
                                .flex_none()
                                .pt(px(4.))
                                .child(badge(
                                    theme,
                                    "自动脱敏 · 固定开启",
                                    BadgeTone::Accent,
                                    Some(IconName::Lock),
                                )),
                        ),
                )
                .child(workspace),
        )
        .into_any_element()
}
