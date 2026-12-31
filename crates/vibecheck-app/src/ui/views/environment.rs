//! Environment diagnostics route: live run controls and all four result groups.
//!
//! The view is a pure projection of [`DiagnosticsState`]. It never runs a
//! checker or blocks the event loop; buttons forward user intent to `RootView`,
//! which mutates state and talks to the background controller.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, IntoElement, Role, SharedString,
    Stateful, Window, div, px, relative,
};

use vibecheck_core::{DiagnosticResult, DiagnosticStatus, IssueSeverity};

use crate::controller::{
    DiagnosticPhase, DiagnosticStatusCounts, DiagnosticsState, diagnostic_status_label,
    group_environment_results, issue_severity_label, status_counts,
};
use crate::ui::assets::IconName;
use crate::ui::components::{
    BadgeTone, ButtonVariant, badge, button, callout, card, code_chip, icon_well, inset_panel,
    page_body, page_header, scrollable_page, section_title, status_badge,
};
use crate::ui::root::{RootView, diagnostic_phase_tone};
use crate::ui::theme::{Theme, mono_font};

struct GroupMeta {
    element_id: &'static str,
    letter: &'static str,
    title: &'static str,
    description: &'static str,
    note: Option<&'static str>,
    tone: BadgeTone,
    empty_title: &'static str,
    empty_body: &'static str,
    coding_tools: bool,
}

const GROUP_SYSTEM: GroupMeta = GroupMeta {
    element_id: "environment-group-a",
    letter: "A",
    title: "系统基础",
    description: "操作系统、架构、PowerShell、系统路径与磁盘空间。",
    note: None,
    tone: BadgeTone::Accent,
    empty_title: "等待检查结果",
    empty_body: "点击“立即全面检查”后，这里会显示 Windows、架构、PowerShell、系统路径和磁盘空间的真实检查结果。",
    coding_tools: false,
};

const GROUP_DEVELOPMENT: GroupMeta = GroupMeta {
    element_id: "environment-group-b",
    letter: "B",
    title: "开发基础",
    description: "AI 编程常用的运行时、版本工具与包管理器。",
    note: Some("Git、Node.js、npm、pnpm、Python、uv 为必备项；Java 为可选检查。"),
    tone: BadgeTone::Info,
    empty_title: "等待检查结果",
    empty_body: "开始全面检查后，这里会显示开发基础工具的真实版本、路径与检查结论；尚未检测时不会标记为通过或失败。",
    coding_tools: false,
};

const GROUP_AI_CODING: GroupMeta = GroupMeta {
    element_id: "environment-group-c",
    letter: "C",
    title: "AI Coding 环境",
    description: "动态读取当前快照中的 Coding 工具结果；CLI 与 GUI 分开判断。",
    note: Some("只展示快照中真实存在的工具结果，不使用示例工具或虚假检测数据。"),
    tone: BadgeTone::Accent,
    empty_title: "等待工具检测",
    empty_body: "当前快照尚无 AI Coding 工具检测结果。工具检测能力接入并完成检查后，本组会自动显示结果，无需修改过滤逻辑。",
    coding_tools: true,
};

const GROUP_AUXILIARY: GroupMeta = GroupMeta {
    element_id: "environment-group-d",
    letter: "D",
    title: "开发环境辅助",
    description: "按需使用的辅助工具，不作为必备项，也不影响基础评分。",
    note: Some("ADB、Docker、WSL、VS Code、Android SDK 全部为可选检查。"),
    tone: BadgeTone::Neutral,
    empty_title: "等待检查结果",
    empty_body: "开始全面检查后，这里会显示辅助工具的真实结果；这是可选分组，未发现不会计为必备环境故障。",
    coding_tools: false,
};

fn status_tone_icon(status: DiagnosticStatus) -> (BadgeTone, IconName) {
    match status {
        DiagnosticStatus::Passed => (BadgeTone::Accent, IconName::Check),
        DiagnosticStatus::Warning => (BadgeTone::Warning, IconName::Alert),
        DiagnosticStatus::Failed => (BadgeTone::Danger, IconName::Close),
        DiagnosticStatus::NotFound => (BadgeTone::Danger, IconName::Search),
        DiagnosticStatus::Skipped => (BadgeTone::Neutral, IconName::Clock),
        DiagnosticStatus::Unknown => (BadgeTone::Info, IconName::Info),
    }
}

fn severity_tone(severity: IssueSeverity) -> BadgeTone {
    match severity {
        IssueSeverity::Info | IssueSeverity::Low => BadgeTone::Info,
        IssueSeverity::Medium => BadgeTone::Warning,
        IssueSeverity::High | IssueSeverity::Critical => BadgeTone::Danger,
    }
}

fn safe_official_url(url: &str) -> Option<&str> {
    let trimmed = url.trim();
    (trimmed.starts_with("https://") || trimmed.starts_with("http://")).then_some(trimmed)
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

fn info_field(
    theme: &Theme,
    label: &'static str,
    value: String,
    mono: bool,
    truncate: bool,
) -> Div {
    let value_style = div()
        .flex_1()
        .min_w(px(0.))
        .text_size(px(12.0))
        .line_height(px(19.))
        .text_color(theme.text_secondary);
    let value_style = if mono {
        value_style.font(mono_font())
    } else {
        value_style
    };
    let value_style = if truncate {
        value_style.truncate()
    } else {
        value_style.whitespace_normal()
    };
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_start()
        .gap(px(8.))
        .child(
            div()
                .w(px(68.))
                .flex_none()
                .text_size(px(11.5))
                .line_height(px(19.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(label),
        )
        .child(value_style.child(value))
}

fn wrapped_text(text: String, size: f32, line_height: f32, color: gpui::Hsla) -> Div {
    div()
        .w_full()
        .min_w(px(0.))
        .text_size(px(size))
        .line_height(px(line_height))
        .text_color(color)
        .whitespace_normal()
        .child(text)
}

fn result_card(
    theme: &Theme,
    result: &DiagnosticResult,
    state: &DiagnosticsState,
    busy: bool,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let (tone, icon_name) = status_tone_icon(result.status);
    let element_id = SharedString::from(format!("environment-result-{}", result.id));
    let mut card = card(theme)
        .id(element_id.clone())
        .accessibility_id(element_id)
        .role(Role::Group)
        .aria_label(format!(
            "{}：{}",
            result.name,
            diagnostic_status_label(result.status)
        ))
        .aria_description(result.summary.clone())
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
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .child(badge(
                    theme,
                    diagnostic_status_label(result.status),
                    tone,
                    Some(icon_name),
                ))
                .child(
                    div()
                        .text_size(px(15.0))
                        .line_height(px(22.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child(result.name.clone()),
                )
                .when(result.is_optional, |this| {
                    this.child(badge(theme, "可选", BadgeTone::Info, None))
                })
                .child(code_chip(
                    theme,
                    SharedString::from(result.id.clone()),
                    BadgeTone::Neutral,
                )),
        );

    if !result.summary.trim().is_empty() {
        card = card.child(wrapped_text(
            result.summary.clone(),
            13.0,
            20.0,
            theme.text_secondary,
        ));
    }
    if let Some(version) = &result.detected_version {
        card = card.child(info_field(theme, "版本", version.clone(), true, true));
    }
    if let Some(path) = &result.executable_path {
        card = card.child(info_field(theme, "路径", path.clone(), true, true));
    }
    if !result.check_method.trim().is_empty() {
        card = card.child(info_field(
            theme,
            "检查方式",
            result.check_method.clone(),
            false,
            false,
        ));
    }
    if !result.explanation.trim().is_empty() {
        card = card.child(info_field(
            theme,
            "通俗说明",
            result.explanation.clone(),
            false,
            false,
        ));
    }

    for issue in &result.issues {
        let issue_tone = severity_tone(issue.severity);
        let mut panel = inset_panel(theme)
            .w_full()
            .min_w(px(0.))
            .p(px(12.))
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
                    .gap(px(8.))
                    .child(badge(
                        theme,
                        format!("严重度：{}", issue_severity_label(issue.severity)),
                        issue_tone,
                        Some(IconName::Alert),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(12.5))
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
        card = card.child(panel);
    }

    let details_open = state.is_details_open(&result.id);
    if details_open && let Some(details) = &result.details {
        card = card.child(
            inset_panel(theme)
                .w_full()
                .min_w(px(0.))
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .line_height(px(17.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .child("详细信息"),
                )
                .child(wrapped_text(
                    details.clone(),
                    12.0,
                    19.0,
                    theme.text_secondary,
                )),
        );
    }

    let faq_open = state.is_faq_open(&result.id);
    if faq_open && !result.faq.is_empty() {
        let mut faq_panel = inset_panel(theme)
            .w_full()
            .min_w(px(0.))
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(9.))
            .child(
                div()
                    .text_size(px(11.5))
                    .line_height(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .child("常见问题"),
            );
        for entry in &result.faq {
            faq_panel = faq_panel.child(
                div()
                    .w_full()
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
                            .child(format!("问：{}", entry.question)),
                    )
                    .child(wrapped_text(
                        format!("答：{}", entry.answer),
                        12.0,
                        19.0,
                        theme.text_muted,
                    )),
            );
        }
        card = card.child(faq_panel);
    }

    let id_for_rerun = result.id.clone();
    let has_details = result.details.is_some();
    let has_faq = !result.faq.is_empty();
    let copied = state.copied_id() == Some(result.id.as_str());
    let mut actions = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(6.))
        .child(action_button(
            SharedString::from(format!("environment-rerun-{}", result.id)),
            "重新检查",
            Some(IconName::Refresh),
            ButtonVariant::Secondary,
            theme,
            !busy,
            cx.listener(move |this, _, _, cx| {
                this.start_single_diagnostic(id_for_rerun.clone(), cx);
            }),
        ));
    if has_details {
        let id_for_details = result.id.clone();
        let label = if details_open {
            "收起详情"
        } else {
            "查看详情"
        };
        actions = actions.child(action_button(
            SharedString::from(format!("environment-details-{}", result.id)),
            label,
            Some(IconName::ArrowRight),
            ButtonVariant::Ghost,
            theme,
            true,
            cx.listener(move |this, _, _, cx| {
                this.toggle_result_details(&id_for_details, cx);
            }),
        ));
    }
    if has_faq {
        let id_for_faq = result.id.clone();
        let label = if faq_open {
            "收起 FAQ"
        } else {
            "常见问题"
        };
        actions = actions.child(action_button(
            SharedString::from(format!("environment-faq-{}", result.id)),
            label,
            Some(IconName::Info),
            ButtonVariant::Ghost,
            theme,
            true,
            cx.listener(move |this, _, _, cx| {
                this.toggle_result_faq(&id_for_faq, cx);
            }),
        ));
    }
    let id_for_copy = result.id.clone();
    actions = actions.child(action_button(
        SharedString::from(format!("environment-copy-{}", result.id)),
        if copied {
            "已复制摘要"
        } else {
            "复制摘要"
        },
        Some(if copied {
            IconName::Check
        } else {
            IconName::Copy
        }),
        ButtonVariant::Ghost,
        theme,
        true,
        cx.listener(move |this, _, _, cx| {
            this.copy_result_summary(&id_for_copy, cx);
        }),
    ));
    if let Some(url) = result
        .official_url
        .as_deref()
        .and_then(safe_official_url)
        .map(str::to_owned)
    {
        actions = actions.child(action_button(
            SharedString::from(format!("environment-official-{}", result.id)),
            "官方说明",
            Some(IconName::ExternalLink),
            ButtonVariant::Ghost,
            theme,
            true,
            move |_, _, cx| {
                cx.open_url(&url);
            },
        ));
    }
    card.child(actions)
}

fn empty_group_panel(theme: &Theme, meta: &GroupMeta) -> Div {
    inset_panel(theme)
        .w_full()
        .min_w(px(0.))
        .p(px(15.))
        .flex()
        .items_start()
        .gap(px(12.))
        .child(icon_well(
            theme,
            if meta.coding_tools {
                IconName::Tools
            } else {
                IconName::Info
            },
            meta.tone,
            36.0,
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
                        .text_size(px(13.0))
                        .line_height(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child(meta.empty_title),
                )
                .child(wrapped_text(
                    meta.empty_body.to_owned(),
                    12.0,
                    19.0,
                    theme.text_muted,
                )),
        )
}

fn render_group(
    theme: &Theme,
    meta: &GroupMeta,
    items: Vec<&DiagnosticResult>,
    state: &DiagnosticsState,
    busy: bool,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let count_badge = if items.is_empty() {
        if meta.coding_tools {
            status_badge(theme, "等待工具检测", BadgeTone::Neutral)
        } else {
            badge(theme, "等待结果", BadgeTone::Neutral, Some(IconName::Clock))
        }
    } else {
        badge(theme, format!("{} 项结果", items.len()), meta.tone, None)
    };
    let (letter_border, letter_bg, letter_fg) = match meta.tone {
        BadgeTone::Accent => (theme.accent_border, theme.accent_soft, theme.accent_text),
        BadgeTone::Info => (theme.info_border, theme.info_soft, theme.info_text),
        BadgeTone::Warning => (theme.warning_border, theme.warning_soft, theme.warning_text),
        BadgeTone::Danger => (theme.danger_border, theme.danger_soft, theme.danger_text),
        BadgeTone::Neutral => (theme.border, theme.bg_badge_neutral, theme.text_secondary),
    };
    let body = if items.is_empty() {
        div().w_full().child(empty_group_panel(theme, meta))
    } else {
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .children(
                items
                    .into_iter()
                    .map(|result| result_card(theme, result, state, busy, cx)),
            )
    };

    card(theme)
        .id(meta.element_id)
        .accessibility_id(meta.element_id)
        .role(Role::Group)
        .aria_label(format!("{} {}", meta.letter, meta.title))
        .w_full()
        .min_w(px(0.))
        .p(px(18.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_start()
                .gap(px(10.))
                .child(
                    div()
                        .size(px(26.))
                        .flex_none()
                        .rounded(px(7.))
                        .border_1()
                        .border_color(letter_border)
                        .bg(letter_bg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .font(mono_font())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(letter_fg)
                        .child(meta.letter),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(section_title(theme, meta.title))
                        .child(wrapped_text(
                            meta.description.to_owned(),
                            12.3,
                            19.0,
                            theme.text_muted,
                        )),
                )
                .child(div().flex_none().child(count_badge)),
        )
        .when_some(meta.note, |this, note| {
            this.child(wrapped_text(note.to_owned(), 11.5, 18.0, theme.text_faint))
        })
        .child(body)
}

fn control_copy(state: &DiagnosticsState, checker_count: usize) -> (String, String) {
    match state.phase() {
        DiagnosticPhase::Idle => (
            "尚未开始环境诊断".to_owned(),
            format!(
                "点击“立即全面检查”，将在后台依次执行已注册的 {checker_count} 项只读检查。未检测的项目保持等待态，不会显示成通过或失败。"
            ),
        ),
        DiagnosticPhase::Running { kind, .. } => (
            if kind.is_tools() {
                "正在检查 Coding 工具（由工具页发起）".to_owned()
            } else if kind.is_single() {
                "正在重新检查单个项目".to_owned()
            } else {
                "正在检查环境".to_owned()
            },
            if kind.is_tools() {
                "工具页正在通过共享编排器检查内置 Coding 工具；本页按钮暂时禁用以免并发覆盖。取消后不会保存本次半成品，并保留上一份完整快照。"
                    .to_owned()
            } else {
                "检测在后台线程执行，可继续浏览或滚动页面；取消后不会保存本次半成品，并保留上一份完整快照。"
                    .to_owned()
            },
        ),
        DiagnosticPhase::Cancelling { .. } => (
            "正在取消检查".to_owned(),
            "正在等待当前检查安全停止，本次半成品不会发布；上一份完整结果保持不变。".to_owned(),
        ),
        DiagnosticPhase::Completed => {
            let body = match state.snapshot() {
                Some(snapshot) => {
                    let counts = status_counts(snapshot);
                    format_completed_counts(&counts)
                }
                None => "检查完成，但当前没有可显示的结果。".to_owned(),
            };
            ("环境检查完成".to_owned(), body)
        }
        DiagnosticPhase::Cancelled => (
            "已取消本次检查".to_owned(),
            if state.snapshot().is_some() {
                "本次运行已取消，没有发布半成品；上一份完整快照仍然有效，可滚动查看或稍后重新检查。"
                    .to_owned()
            } else {
                "本次运行已取消，尚未生成完整结果；可稍后重新进行全面检查。".to_owned()
            },
        ),
        DiagnosticPhase::Failed { message } => (
            "检查未能完成".to_owned(),
            if state.snapshot().is_some() {
                format!("{message} 已保留上一份完整快照；请稍后重试。")
            } else {
                format!("{message} 当前尚无完整结果；请稍后重试。")
            },
        ),
    }
}

fn format_completed_counts(counts: &DiagnosticStatusCounts) -> String {
    let total = counts.total();
    if total == 0 {
        return "检查完成，但本次没有返回任何结果。".to_owned();
    }
    format!(
        "共 {total} 项结果：正常 {} · 警告 {} · 失败 {} · 未找到 {} · 已跳过 {} · 未知 {}。这里只展示原始检测结论，不计算健康分。",
        counts.passed,
        counts.warning,
        counts.failed,
        counts.not_found,
        counts.skipped,
        counts.unknown,
    )
}

pub fn render(
    theme: &Theme,
    compact: bool,
    state: &DiagnosticsState,
    checker_count: usize,
    control_focus: &gpui::FocusHandle,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let phase_tone = diagnostic_phase_tone(state.phase());
    let busy = state.is_busy();
    let groups = group_environment_results(state.snapshot());
    let (control_title, control_description) = control_copy(state, checker_count);
    let progress_text = state.progress_text();
    let progress_fraction = state.progress_fraction();

    let icon_tone = match state.phase() {
        DiagnosticPhase::Idle => BadgeTone::Accent,
        DiagnosticPhase::Completed => BadgeTone::Accent,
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
    match state.phase() {
        DiagnosticPhase::Running { .. } => {
            controls = controls.child(button(
                "environment-cancel-button",
                "取消检查",
                Some(IconName::Close),
                ButtonVariant::Danger,
                theme,
                Some(control_focus),
                true,
                cx.listener(|this, _, _, cx| this.cancel_diagnostics(cx)),
            ));
        }
        DiagnosticPhase::Cancelling { .. } => {
            controls = controls.child(button(
                "environment-cancelling-button",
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
                "environment-run-full-button",
                "立即全面检查",
                Some(IconName::Refresh),
                ButtonVariant::Primary,
                theme,
                Some(control_focus),
                true,
                cx.listener(|this, _, _, cx| this.start_full_diagnostics(cx)),
            ));
        }
    }
    if let Some(copied_id) = state.copied_id() {
        let copied_name = state
            .snapshot()
            .and_then(|snapshot| snapshot.find(copied_id))
            .map(|result| result.name.as_str())
            .unwrap_or("检查项");
        controls = controls.child(badge(
            theme,
            format!("已复制「{copied_name}」摘要"),
            BadgeTone::Accent,
            Some(IconName::Check),
        ));
    }

    let mut control_card = card(theme)
        .id("environment-control-card")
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
                .child(icon_well(theme, IconName::Environment, icon_tone, 48.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .flex_wrap()
                                .child(status_badge(theme, state.status_label(), phase_tone)),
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
                                            state.phase(),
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
        let bar_color = if matches!(state.phase(), DiagnosticPhase::Cancelling { .. }) {
            theme.warning
        } else {
            theme.accent
        };
        control_card = control_card.child(
            div()
                .id("environment-progress-bar")
                .role(Role::ProgressIndicator)
                .accessibility_id("environment-progress-bar")
                .aria_label("检查进度")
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
    control_card = control_card.child(controls);
    if let Some(snapshot) = state.snapshot() {
        control_card = control_card
            .child(div().w_full().h(px(1.)).bg(theme.border_subtle))
            .child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .text_size(px(11.0))
                    .line_height(px(17.))
                    .text_color(theme.text_faint)
                    .whitespace_normal()
                    .child(format!(
                        "上一份完整快照：{} · 范围 {} · {} 项结果",
                        snapshot.completed_at,
                        snapshot.scope,
                        snapshot.results.len()
                    )),
            );
    }

    let page = scrollable_page("environment-page").child(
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
                            "ENVIRONMENT",
                            "环境检测",
                            "真实检查 Windows、开发基础、AI Coding 环境与开发辅助工具。结果来自当前快照；未检测时保持等待态。",
                        )),
                    )
                    .child(
                        div()
                            .flex_none()
                            .pt(px(4.))
                            .child(status_badge(theme, state.status_label(), phase_tone)),
                    ),
            )
            .child(control_card)
            .child(
                div().w_full().flex().flex_col().gap(px(12.)).child(render_group(
                    theme,
                    &GROUP_SYSTEM,
                    groups.system,
                    state,
                    busy,
                    cx,
                )),
            )
            .child(render_group(
                theme,
                &GROUP_DEVELOPMENT,
                groups.development,
                state,
                busy,
                cx,
            ))
            .child(render_group(
                theme,
                &GROUP_AI_CODING,
                groups.coding_tools,
                state,
                busy,
                cx,
            ))
            .child(render_group(
                theme,
                &GROUP_AUXILIARY,
                groups.auxiliary,
                state,
                busy,
                cx,
            ))
            .child(callout(
                theme,
                BadgeTone::Info,
                IconName::Shield,
                "只读检测，点击才打开官方链接",
                "检查不会自动安装软件、修改 PATH、改写 MCP 配置或扫描用户项目目录，也不会在后台发网络请求。只有你点击某项的“官方说明”时，才会用系统默认浏览器打开该条官方 URL。",
            )),
    );
    page.into_any_element()
}
