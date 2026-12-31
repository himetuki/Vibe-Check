//! Dashboard route: welcome + real diagnostic run controls, Task-11 health
//! projection, four overview cards and the recent-five persisted history.
//!
//! The view is a pure render of [`DashboardState`], [`DiagnosticsState`] and
//! the precomputed [`DashboardProjection`]. It never calculates a score or
//! reads a database; buttons forward user intent to `RootView`.

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, FocusHandle, FontWeight, Hsla, IntoElement, Role, SharedString, div, px,
    relative,
};

use vibecheck_core::{DiagnosticCategory, HistoryEntry};

use crate::controller::{
    BasicEnvironmentSummary, CodingToolsSummary, DashboardProjection, DashboardState,
    DiagnosticCheckerInfo, DiagnosticPhase, DiagnosticsState, McpOverview, RECENT_HISTORY_LIMIT,
    RecentHistoryStatus, format_local_datetime, scope_display_label,
};
use crate::ui::assets::{IconName, icon};
use crate::ui::components::{
    BadgeTone, ButtonVariant, badge, button, callout, card, icon_well, inset_panel, page_body,
    page_header, scrollable_page, section_title, status_badge, tone_colors,
};
use crate::ui::root::{RootView, diagnostic_phase_tone};
use crate::ui::theme::Theme;

/// Focus handles owned by `RootView` for Dashboard controls.
pub struct DashboardViewRefs<'a> {
    pub run_full_focus: &'a FocusHandle,
    pub cancel_focus: &'a FocusHandle,
    pub history_refresh_focus: &'a FocusHandle,
    pub history_report_focus: &'a [FocusHandle; RECENT_HISTORY_LIMIT],
    pub settings_warning_dismiss_focus: &'a FocusHandle,
}

fn wrapped(text: impl Into<SharedString>, size: f32, line_height: f32, color: Hsla) -> gpui::Div {
    div()
        .w_full()
        .min_w(px(0.))
        .text_size(px(size))
        .line_height(px(line_height))
        .text_color(color)
        .whitespace_normal()
        .child(text.into())
}

fn tone_color(theme: &Theme, tone: BadgeTone) -> Hsla {
    match tone {
        BadgeTone::Accent => theme.accent,
        BadgeTone::Warning => theme.warning,
        BadgeTone::Danger => theme.danger,
        BadgeTone::Info => theme.info,
        BadgeTone::Neutral => theme.text_muted,
    }
}

fn score_tone(score: Option<u8>) -> BadgeTone {
    match score {
        Some(value) if value >= 80 => BadgeTone::Accent,
        Some(value) if value >= 60 => BadgeTone::Warning,
        Some(_) => BadgeTone::Danger,
        None => BadgeTone::Neutral,
    }
}

fn inline_notice(
    theme: &Theme,
    tone: BadgeTone,
    icon_name: IconName,
    text: impl Into<SharedString>,
) -> gpui::Div {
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

fn count_stat(theme: &Theme, label: &'static str, value: usize, color: Hsla) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(18.0))
                .line_height(px(22.))
                .font_weight(FontWeight::BOLD)
                .text_color(color)
                .child(value.to_string()),
        )
        .child(
            div()
                .text_size(px(11.5))
                .line_height(px(16.))
                .text_color(theme.text_muted)
                .child(label),
        )
}

fn health_note(theme: &Theme) -> gpui::Div {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_start()
        .gap(px(6.))
        .child(
            div()
                .mt(px(1.))
                .flex_none()
                .child(icon(IconName::Info, 13.0, theme.text_muted)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(11.3))
                .line_height(px(17.))
                .text_color(theme.text_muted)
                .whitespace_normal()
                .child(
                    "健康度仅代表配置完整性，不代表电脑安全性、性能或软件兼容性。未检测、跳过或可选项不直接扣分，覆盖率单独显示。",
                ),
        )
}

fn metric_card(
    theme: &Theme,
    icon_name: IconName,
    tone: BadgeTone,
    title: &'static str,
    value: impl Into<SharedString>,
    caption: impl Into<SharedString>,
) -> gpui::Div {
    card(theme)
        .flex_1()
        .min_w(px(0.))
        .p(px(14.))
        .flex()
        .items_start()
        .gap(px(12.))
        .child(icon_well(theme, icon_name, tone, 36.0))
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
                        .text_size(px(12.0))
                        .line_height(px(17.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .whitespace_normal()
                        .child(title),
                )
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.))
                        .text_size(px(23.0))
                        .line_height(px(28.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.text_primary)
                        .whitespace_normal()
                        .child(value.into()),
                )
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.))
                        .text_size(px(11.5))
                        .line_height(px(16.5))
                        .text_color(theme.text_muted)
                        .whitespace_normal()
                        .child(caption.into()),
                ),
        )
}

fn category_label(category: DiagnosticCategory) -> &'static str {
    match category {
        DiagnosticCategory::System => "系统基础",
        DiagnosticCategory::Environment => "开发环境",
        DiagnosticCategory::CodingTools => "Coding 工具",
        DiagnosticCategory::Mcp => "MCP 配置",
    }
}

fn health_card(theme: &Theme, compact: bool, projection: &DashboardProjection) -> gpui::Div {
    let header = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.))
        .child(section_title(theme, "环境健康度"))
        .child(if projection.has_snapshot {
            badge(
                theme,
                "配置完整性",
                BadgeTone::Accent,
                Some(IconName::Shield),
            )
        } else {
            badge(theme, "尚未检查", BadgeTone::Neutral, None)
        });

    let mut card_body = card(theme)
        .w_full()
        .min_w(px(0.))
        .p(px(18.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(header);

    let Some(health) = projection.health.as_ref() else {
        return card_body
            .child(
                inset_panel(theme)
                    .w_full()
                    .min_w(px(0.))
                    .p(px(18.))
                    .flex()
                    .items_center()
                    .gap(px(13.))
                    .child(icon_well(theme, IconName::Shield, BadgeTone::Neutral, 40.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child("尚无健康度数据"),
                            )
                            .child(wrapped(
                                "完成首次检查后，这里会显示基于真实结果的配置完整性评分、检查覆盖率与四个分类的得分明细。",
                                12.0,
                                19.0,
                                theme.text_muted,
                            )),
                    ),
            )
            .child(health_note(theme));
    };

    let score = health.score;
    let tone = score_tone(score);
    let score_color = tone_color(theme, tone);
    let score_text = score
        .map(|value| value.to_string())
        .unwrap_or_else(|| "暂无".to_owned());
    let score_font = if score.is_some() { 54.0 } else { 38.0 };
    let score_line = if score.is_some() { 56.0 } else { 44.0 };

    let mut score_block = div().flex().flex_col().gap(px(10.)).min_w(px(0.));
    score_block = if compact {
        score_block.w_full()
    } else {
        score_block.w(px(272.)).flex_none()
    };
    score_block = score_block
        .child(
            div()
                .flex()
                .items_end()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(score_font))
                        .line_height(px(score_line))
                        .font_weight(FontWeight::BOLD)
                        .text_color(score_color)
                        .child(score_text),
                )
                .when(score.is_some(), |this| {
                    this.child(
                        div()
                            .pb(px(8.))
                            .text_size(px(14.0))
                            .line_height(px(20.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .child("/ 100"),
                    )
                }),
        )
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(12.0))
                        .line_height(px(18.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child(format!("检查覆盖率 {:.1}%", health.coverage_percent)),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .line_height(px(16.))
                        .text_color(theme.text_muted)
                        .child(format!(
                            "已评估权重 {:.0} / {:.0}",
                            health.evaluated_weight, health.total_required_weight
                        )),
                ),
        )
        .child(
            div()
                .id("dashboard-coverage-bar")
                .role(Role::ProgressIndicator)
                .accessibility_id("dashboard-coverage-bar")
                .aria_label("检查覆盖率")
                .aria_value(format!("{:.1}%", health.coverage_percent))
                .w_full()
                .h(px(6.))
                .rounded_full()
                .bg(theme.bg_control_disabled)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(
                            (health.coverage_percent as f32 / 100.0).clamp(0.0, 1.0),
                        ))
                        .rounded_full()
                        .bg(theme.accent),
                ),
        )
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(16.))
                .child(count_stat(
                    theme,
                    "通过",
                    health.counts.passed,
                    theme.accent_text,
                ))
                .child(count_stat(
                    theme,
                    "警告",
                    health.counts.warning,
                    theme.warning_text,
                ))
                .child(count_stat(
                    theme,
                    "失败",
                    health.counts.failed,
                    theme.danger_text,
                )),
        );

    let extra_counts = health.counts.not_found + health.counts.skipped + health.counts.unknown;
    if extra_counts > 0 {
        score_block = score_block.child(
            div()
                .w_full()
                .min_w(px(0.))
                .text_size(px(11.0))
                .line_height(px(16.))
                .text_color(theme.text_muted)
                .whitespace_normal()
                .child(format!(
                    "未找到 {} · 跳过 {} · 未知 {}",
                    health.counts.not_found, health.counts.skipped, health.counts.unknown
                )),
        );
    }
    if score.is_none() {
        score_block = score_block.child(
            div()
                .w_full()
                .min_w(px(0.))
                .text_size(px(11.5))
                .line_height(px(18.))
                .text_color(theme.text_muted)
                .whitespace_normal()
                .child("当前没有可评估的必需项，因此不显示分数；跳过或未检测的项目不扣分。"),
        );
    }

    let mut rows: Vec<gpui::Div> = Vec::with_capacity(health.categories.len());
    for (index, category) in health.categories.iter().enumerate() {
        let value = category.score;
        let category_tone = score_tone(value.map(|raw| raw.round().clamp(0.0, 100.0) as u8));
        let color = if value.is_some() {
            tone_color(theme, category_tone)
        } else {
            theme.text_muted
        };
        let fraction = value
            .map(|raw| (raw / 100.0) as f32)
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);
        rows.push(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .w(px(76.))
                        .flex_none()
                        .text_size(px(12.0))
                        .line_height(px(18.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child(category_label(category.category)),
                )
                .child(
                    div()
                        .w(px(48.))
                        .flex_none()
                        .text_size(px(11.0))
                        .line_height(px(16.))
                        .text_color(theme.text_muted)
                        .child(format!("权重 {:.0}", category.weight)),
                )
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "dashboard-category-bar-{index}"
                        )))
                        .role(Role::ProgressIndicator)
                        .aria_label(format!("{} 分类得分", category_label(category.category)))
                        .aria_value(match value {
                            Some(raw) => format!("{raw:.0}"),
                            None => "未评估".to_owned(),
                        })
                        .flex_1()
                        .min_w(px(40.))
                        .h(px(7.))
                        .rounded_full()
                        .bg(theme.bg_control_disabled)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative(fraction))
                                .rounded_full()
                                .bg(color),
                        ),
                )
                .child(
                    div()
                        .w(px(46.))
                        .flex_none()
                        .text_size(px(12.5))
                        .line_height(px(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(match value {
                            Some(raw) => format!("{raw:.0}"),
                            None => "未评估".to_owned(),
                        }),
                ),
        );
    }
    let categories_title = div()
        .w_full()
        .text_size(px(11.0))
        .line_height(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text_muted)
        .child("分类得分（0–100）");

    let body = if compact {
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(score_block)
            .child(div().w_full().h(px(1.)).bg(theme.border_subtle))
            .child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(categories_title)
                    .children(rows),
            )
    } else {
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .items_start()
            .gap(px(24.))
            .child(score_block)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(11.))
                    .child(categories_title)
                    .children(rows),
            )
    };

    card_body = card_body.child(body).child(health_note(theme));
    card_body
}

fn metric_cards(theme: &Theme, compact: bool, projection: &DashboardProjection) -> gpui::Div {
    let basic = &projection.basic_environment;
    let (basic_value, basic_caption, basic_tone) = basic_card_content(basic);
    let (coding_value, coding_caption, coding_tone) = coding_card_content(&projection.coding_tools);
    let (mcp_value, mcp_caption, mcp_tone) = mcp_card_content(&projection.mcp);
    let (issue_value, issue_caption, issue_tone) = issue_card_content(projection);

    let basic_card = metric_card(
        theme,
        IconName::Environment,
        basic_tone,
        "基础环境",
        basic_value,
        basic_caption,
    );
    let coding_card = metric_card(
        theme,
        IconName::Tools,
        coding_tone,
        "Coding 工具",
        coding_value,
        coding_caption,
    );
    let mcp_card = metric_card(
        theme,
        IconName::Mcp,
        mcp_tone,
        "MCP 静态检查",
        mcp_value,
        mcp_caption,
    );
    let issue_card = metric_card(
        theme,
        IconName::Alert,
        issue_tone,
        "待处理问题",
        issue_value,
        issue_caption,
    );

    let cards = if compact {
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_stretch()
                    .gap(px(12.))
                    .child(basic_card)
                    .child(coding_card),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_stretch()
                    .gap(px(12.))
                    .child(mcp_card)
                    .child(issue_card),
            )
    } else {
        div()
            .w_full()
            .flex()
            .items_stretch()
            .gap(px(14.))
            .child(basic_card)
            .child(coding_card)
            .child(mcp_card)
            .child(issue_card)
    };

    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(9.))
        .child(cards)
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_start()
                .gap(px(6.))
                .child(
                    div()
                        .mt(px(1.))
                        .flex_none()
                        .child(icon(IconName::Info, 13.0, theme.text_muted)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(11.0))
                        .line_height(px(17.))
                        .text_color(theme.text_muted)
                        .whitespace_normal()
                        .child(
                            "统计口径：基础环境 = Environment 必需加权项中状态为“正常”的项数 / 全部必需加权项；Coding 工具 = CLI 与 GUI 中状态为“正常”或“警告”的已发现结果数；MCP 为静态服务器结果（未选择或未分析配置记为未检查，不算正常）；待处理问题按 Task-11 严重度投影统计。",
                        ),
                ),
        )
}

fn basic_card_content(basic: &BasicEnvironmentSummary) -> (String, String, BadgeTone) {
    if !basic.has_data() {
        (
            "—".to_owned(),
            "待检查 · 尚无必需的 Environment 结果".to_owned(),
            BadgeTone::Neutral,
        )
    } else {
        let tone = if basic.passed_required == basic.total_required {
            BadgeTone::Accent
        } else if basic.passed_required == 0 {
            BadgeTone::Danger
        } else {
            BadgeTone::Warning
        };
        (
            format!("{}/{}", basic.passed_required, basic.total_required),
            format!("必需项通过 / 共 {} 项", basic.total_required),
            tone,
        )
    }
}

fn coding_card_content(summary: &CodingToolsSummary) -> (String, String, BadgeTone) {
    if !summary.has_data() {
        return (
            "—".to_owned(),
            "尚未扫描 Coding 工具".to_owned(),
            BadgeTone::Neutral,
        );
    }
    let mut caption = format!(
        "已发现（正常或警告）· CLI {} / GUI {}",
        summary.cli_discovered, summary.gui_discovered
    );
    if summary.other_discovered > 0 {
        caption.push_str(&format!(" / 其他 {}", summary.other_discovered));
    }
    let tone = if summary.discovered > 0 {
        BadgeTone::Accent
    } else {
        BadgeTone::Neutral
    };
    (summary.discovered.to_string(), caption, tone)
}

fn mcp_card_content(overview: &McpOverview) -> (String, String, BadgeTone) {
    if !overview.checked {
        return (
            "未检查".to_owned(),
            "尚未选择并静态分析 MCP 配置（不算正常）".to_owned(),
            BadgeTone::Neutral,
        );
    }
    let mut caption = format!("警告 {} · 异常 {}", overview.warning, overview.abnormal);
    if overview.unknown > 0 {
        caption.push_str(&format!(" · 未验证 {}", overview.unknown));
    }
    caption.push_str(" · 仅静态");
    let tone = if overview.abnormal > 0 {
        BadgeTone::Danger
    } else if overview.warning > 0 || overview.unknown > 0 {
        BadgeTone::Warning
    } else {
        BadgeTone::Accent
    };
    (format!("正常 {}", overview.normal), caption, tone)
}

fn issue_card_content(projection: &DashboardProjection) -> (String, String, BadgeTone) {
    if !projection.has_snapshot {
        return ("—".to_owned(), "暂无结果".to_owned(), BadgeTone::Neutral);
    }
    let issues = &projection.issues;
    let total = issues.total();
    if total == 0 {
        return (
            "0".to_owned(),
            "未发现待处理问题".to_owned(),
            BadgeTone::Accent,
        );
    }
    let tone = if issues.critical > 0 || issues.high > 0 {
        BadgeTone::Danger
    } else if issues.medium > 0 {
        BadgeTone::Warning
    } else {
        BadgeTone::Info
    };
    (
        total.to_string(),
        format!(
            "严重 {} · 高 {} · 中 {} · 低 {} · 提示 {}",
            issues.critical, issues.high, issues.medium, issues.low, issues.info
        ),
        tone,
    )
}

fn history_row(
    theme: &Theme,
    entry: &HistoryEntry,
    index: usize,
    checker_catalog: &[DiagnosticCheckerInfo],
    refs: &DashboardViewRefs<'_>,
    cx: &mut Context<RootView>,
) -> gpui::Div {
    let entry_id = entry.id;
    let scope = scope_display_label(&entry.scope, checker_catalog);
    let issue_label = if entry.issue_count == 0 {
        "未发现问题".to_owned()
    } else {
        format!("{} 个问题", entry.issue_count)
    };
    let issue_tone = if entry.issue_count == 0 {
        BadgeTone::Accent
    } else {
        BadgeTone::Warning
    };
    let focus = refs
        .history_report_focus
        .get(index)
        .unwrap_or(&refs.history_report_focus[0]);
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(12.))
        .py(px(10.))
        .child(icon_well(theme, IconName::Clock, BadgeTone::Neutral, 32.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.))
                        .text_size(px(13.0))
                        .line_height(px(19.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .whitespace_normal()
                        .child(format_local_datetime(&entry.saved_at)),
                )
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.))
                        .text_size(px(11.5))
                        .line_height(px(17.))
                        .text_color(theme.text_muted)
                        .whitespace_normal()
                        .child(format!("{scope} · 记录 #{}", entry.id)),
                ),
        )
        .child(
            div()
                .flex_none()
                .child(badge(theme, issue_label, issue_tone, None)),
        )
        .child(
            button(
                SharedString::from(format!("dashboard-history-report-{entry_id}")),
                "查看报告",
                Some(IconName::ArrowRight),
                ButtonVariant::Secondary,
                theme,
                Some(focus),
                true,
                cx.listener(move |this, _, window, cx| {
                    this.open_history_report(entry_id, window, cx);
                }),
            )
            .h(px(32.))
            .px(px(10.))
            .text_size(px(12.0)),
        )
}

fn recent_history_card(
    theme: &Theme,
    dashboard: &DashboardState,
    checker_catalog: &[DiagnosticCheckerInfo],
    can_retry_history: bool,
    refs: &DashboardViewRefs<'_>,
    cx: &mut Context<RootView>,
) -> gpui::Div {
    let mut header = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(section_title(theme, "最近诊断记录"))
                .child(badge(theme, "最近 5 次", BadgeTone::Neutral, None)),
        );
    if can_retry_history {
        header = header.child(
            button(
                "dashboard-history-refresh-button",
                "刷新",
                Some(IconName::Refresh),
                ButtonVariant::Ghost,
                theme,
                Some(refs.history_refresh_focus),
                true,
                cx.listener(|this, _, _, cx| this.refresh_history(cx)),
            )
            .h(px(30.))
            .px(px(9.))
            .text_size(px(12.0)),
        );
    }

    let mut body = div().w_full().min_w(px(0.)).flex().flex_col().gap(px(8.));

    if let Some(warning) = dashboard.save_warning() {
        body = body.child(inline_notice(
            theme,
            BadgeTone::Warning,
            IconName::Alert,
            warning.to_owned(),
        ));
    }
    if let Some(history_id) = dashboard.saved_notice() {
        body = body.child(inline_notice(
            theme,
            BadgeTone::Accent,
            IconName::Check,
            format!("本次检查结果已自动保存到本机历史（记录 #{history_id}）。"),
        ));
    }

    let status = dashboard.recent_status();
    let entries = dashboard.recent();
    if let RecentHistoryStatus::Failed(message) = status {
        if entries.is_empty() {
            body = body.child(
                inset_panel(theme)
                    .w_full()
                    .min_w(px(0.))
                    .p(px(16.))
                    .flex()
                    .items_start()
                    .gap(px(12.))
                    .child(icon_well(theme, IconName::Alert, BadgeTone::Danger, 36.0))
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
                                    .child("无法读取最近记录"),
                            )
                            .child(wrapped(
                                format!("{message} 检查结果不受影响；可稍后点击“刷新”重试。"),
                                12.0,
                                19.0,
                                theme.text_muted,
                            )),
                    ),
            );
        } else {
            body = body.child(inline_notice(
                theme,
                BadgeTone::Warning,
                IconName::Alert,
                format!("最近记录刷新失败：{message}；以下为上次成功读取的内容。"),
            ));
        }
    }

    if entries.is_empty() {
        if matches!(status, RecentHistoryStatus::Loading) {
            body = body.child(
                inset_panel(theme)
                    .w_full()
                    .min_w(px(0.))
                    .p(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(icon_well(theme, IconName::Clock, BadgeTone::Neutral, 36.0))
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
                                    .child("正在读取最近记录…"),
                            )
                            .child(wrapped(
                                "正在从本机历史数据库载入最近五条诊断摘要。",
                                12.0,
                                19.0,
                                theme.text_muted,
                            )),
                    ),
            );
        } else if matches!(status, RecentHistoryStatus::Ready) {
            body = body.child(
                inset_panel(theme)
                    .w_full()
                    .min_w(px(0.))
                    .p(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(icon_well(theme, IconName::Clock, BadgeTone::Neutral, 36.0))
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
                                    .child("尚无诊断记录"),
                            )
                            .child(wrapped(
                                "完成首次诊断并开启自动保存后，最近五次记录会保存在本机。",
                                12.0,
                                19.0,
                                theme.text_muted,
                            )),
                    ),
            );
        }
    } else {
        let mut rows: Vec<AnyElement> = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            if index > 0 {
                rows.push(
                    div()
                        .w_full()
                        .h(px(1.))
                        .bg(theme.border_subtle)
                        .into_any_element(),
                );
            }
            rows.push(
                history_row(theme, entry, index, checker_catalog, refs, cx).into_any_element(),
            );
        }
        body = body.child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .children(rows),
        );
    }

    card(theme)
        .w_full()
        .min_w(px(0.))
        .p(px(18.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(header)
        .child(body)
}

pub fn render(
    theme: &Theme,
    compact: bool,
    dashboard: &DashboardState,
    diagnostics: &DiagnosticsState,
    projection: &DashboardProjection,
    checker_catalog: &[DiagnosticCheckerInfo],
    can_retry_history: bool,
    refs: &DashboardViewRefs<'_>,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let phase = diagnostics.phase();
    let phase_tone = diagnostic_phase_tone(phase);
    let status_label = diagnostics.status_label();

    let windows_text = projection
        .windows_version
        .clone()
        .unwrap_or_else(|| "尚未读取 Windows 版本（完成首次检查后显示）".to_owned());
    let last_checked_text = match projection.last_checked_at.as_deref() {
        Some(timestamp) => format!("最近检查：{}", format_local_datetime(timestamp)),
        None => "最近检查：尚未检查".to_owned(),
    };

    let mut controls = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(8.));
    match phase {
        DiagnosticPhase::Running { .. } => {
            controls = controls.child(button(
                "dashboard-cancel-button",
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
                "dashboard-cancelling-button",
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
                "dashboard-run-full-button",
                "立即全面检查",
                Some(IconName::Refresh),
                ButtonVariant::Primary,
                theme,
                Some(refs.run_full_focus),
                true,
                cx.listener(|this, _, _, cx| this.start_full_diagnostics(cx)),
            ));
        }
    }

    let mut hero_left = div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(8.))
        .child(status_badge(theme, status_label, phase_tone))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .text_size(px(25.0))
                .line_height(px(33.))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.text_primary)
                .whitespace_normal()
                .child("欢迎使用 VibeCheck"),
        )
        .child(
            div()
                .max_w(px(680.))
                .text_size(px(13.0))
                .line_height(px(21.))
                .text_color(theme.text_secondary)
                .whitespace_normal()
                .child("看清 AI 编程环境是否就绪。结果只来自真实诊断。"),
        )
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(icon(IconName::Environment, 14.0, theme.accent_text))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .line_height(px(18.))
                                .text_color(theme.text_secondary)
                                .whitespace_normal()
                                .child(format!("Windows：{windows_text}")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(icon(IconName::Clock, 14.0, theme.text_muted))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .line_height(px(18.))
                                .text_color(theme.text_secondary)
                                .whitespace_normal()
                                .child(last_checked_text),
                        ),
                ),
        )
        .child(div().pt(px(4.)).child(controls));

    if let (Some(fraction), Some(progress_text)) =
        (diagnostics.progress_fraction(), diagnostics.progress_text())
    {
        let cancelling = matches!(phase, DiagnosticPhase::Cancelling { .. });
        let bar_color = if cancelling {
            theme.warning
        } else {
            theme.accent
        };
        hero_left = hero_left.child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.))
                        .text_size(px(12.5))
                        .line_height(px(19.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if cancelling {
                            theme.warning_text
                        } else {
                            theme.accent_text
                        })
                        .whitespace_normal()
                        .child(progress_text),
                )
                .child(
                    div()
                        .id("dashboard-run-progress-bar")
                        .role(Role::ProgressIndicator)
                        .accessibility_id("dashboard-run-progress-bar")
                        .aria_label("全面检查进度")
                        .aria_value(format!("{:.0}%", fraction * 100.0))
                        .w_full()
                        .h(px(6.))
                        .rounded_full()
                        .bg(theme.bg_control_disabled)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative(fraction.clamp(0.0, 1.0)))
                                .rounded_full()
                                .bg(bar_color),
                        ),
                ),
        );
    }

    let hero = div()
        .w_full()
        .min_w(px(0.))
        .rounded(px(theme.radius_xl))
        .border_1()
        .border_color(theme.hero_border)
        .bg(gpui::linear_gradient(
            118.,
            gpui::linear_color_stop(theme.hero_start, 0.0),
            gpui::linear_color_stop(theme.hero_end, 1.0),
        ))
        .shadow(theme.card_shadow())
        .px(px(24.))
        .py(px(20.))
        .flex()
        .items_center()
        .gap(px(20.))
        .child(hero_left)
        .child(
            div()
                .flex_none()
                .relative()
                .size(px(100.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .absolute()
                        .size(px(100.))
                        .rounded_full()
                        .border_1()
                        .border_color(theme.accent_border)
                        .bg(theme.accent.opacity(0.035)),
                )
                .child(
                    div()
                        .absolute()
                        .size(px(74.))
                        .rounded_full()
                        .border_1()
                        .border_color(theme.accent_border)
                        .bg(theme.accent.opacity(0.08)),
                )
                .child(crate::ui::components::brand_mark(46.0, theme))
                .child(
                    div()
                        .absolute()
                        .top(px(0.))
                        .right(px(0.))
                        .size(px(27.))
                        .rounded_full()
                        .bg(theme.bg_card)
                        .border_1()
                        .border_color(theme.border_strong)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(IconName::Lock, 13.0, theme.accent_text)),
                ),
        );

    let mut notices: Vec<AnyElement> = Vec::new();
    if let Some(warning) = dashboard.settings_warning() {
        notices.push(
            div()
                .w_full()
                .flex()
                .items_start()
                .gap(px(8.))
                .child(div().flex_1().min_w(px(0.)).child(callout(
                    theme,
                    BadgeTone::Warning,
                    IconName::Alert,
                    "设置文件读取异常，已使用默认设置",
                    warning.to_owned(),
                )))
                .child(button(
                    "dashboard-settings-warning-dismiss-button",
                    "知道了",
                    None,
                    ButtonVariant::Secondary,
                    theme,
                    Some(refs.settings_warning_dismiss_focus),
                    true,
                    cx.listener(|this, _, window, cx| this.dismiss_settings_warning(window, cx)),
                ))
                .into_any_element(),
        );
    }
    match phase {
        DiagnosticPhase::Failed { message } => {
            notices.push(
                callout(
                    theme,
                    BadgeTone::Danger,
                    IconName::Alert,
                    "本次检查失败",
                    format!("{message} 上次完成的检查结果仍然保留，可稍后重试。"),
                )
                .into_any_element(),
            );
        }
        DiagnosticPhase::Cancelled => {
            notices.push(
                callout(
                    theme,
                    BadgeTone::Warning,
                    IconName::Info,
                    "检查已取消",
                    "本次检查未形成半成品结果，也不会自动保存；上次完成的检查结果仍然保留。",
                )
                .into_any_element(),
            );
        }
        _ => {}
    }

    let mut body = page_body(compact)
        .child(page_header(
            theme,
            "OVERVIEW",
            "总览",
            "本地开发环境的工作台。没有数据时保持空白，不展示示例分数或推断结果。",
        ))
        .child(hero);
    for notice in notices {
        body = body.child(notice);
    }
    body = body
        .child(health_card(theme, compact, projection))
        .child(metric_cards(theme, compact, projection))
        .child(recent_history_card(
            theme,
            dashboard,
            checker_catalog,
            can_retry_history,
            refs,
            cx,
        ));

    scrollable_page("dashboard-page")
        .child(body)
        .into_any_element()
}
