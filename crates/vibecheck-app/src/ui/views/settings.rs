//! Settings route: real persisted preferences on the left and honest,
//! non-interactive safety/product states for policies that are fixed in 1.0.
//!
//! The view only renders controller state and forwards user intent to
//! `RootView`. Validation, saving, failure rollback and startup policy live in
//! the GPU-independent settings controller.

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Entity, FocusHandle, FontWeight, IntoElement, Role, SharedString,
    Stateful, Toggled, div, px,
};
use vibecheck_core::ThemePreference;

use crate::controller::{
    SettingsController, SettingsFeedback, SettingsField, SettingsPageState, ThemeMode,
};
use crate::ui::assets::{IconName, icon};
use crate::ui::components::{
    BadgeTone, ButtonVariant, badge, button, card, divider, field_label, icon_well, page_body,
    page_header, scrollable_page, section_title, tone_colors,
};
use crate::ui::input::TextInput;
use crate::ui::root::RootView;
use crate::ui::theme::Theme;

/// Focus handles and input entities owned by `RootView` for Settings controls.
pub struct SettingsViewRefs<'a> {
    pub search_input: &'a Entity<TextInput>,
    pub history_limit_input: &'a Entity<TextInput>,
    pub theme_dark_focus: &'a FocusHandle,
    pub theme_light_focus: &'a FocusHandle,
    pub auto_run_focus: &'a FocusHandle,
    pub auto_save_focus: &'a FocusHandle,
    pub history_limit_save_focus: &'a FocusHandle,
    pub warning_dismiss_focus: &'a FocusHandle,
}

fn card_heading(
    theme: &Theme,
    icon_name: IconName,
    tone: BadgeTone,
    title: &'static str,
    description: &'static str,
    trailing: &'static str,
) -> gpui::Div {
    div()
        .flex()
        .items_start()
        .gap(px(12.))
        .child(icon_well(theme, icon_name, tone, 38.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(section_title(theme, title))
                .child(
                    div()
                        .text_size(px(12.2))
                        .line_height(px(18.5))
                        .text_color(theme.text_muted)
                        .child(description),
                ),
        )
        .child(badge(theme, trailing, BadgeTone::Neutral, None))
}

fn setting_row(
    theme: &Theme,
    icon_name: IconName,
    tone: BadgeTone,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    trailing: impl IntoElement,
) -> gpui::Div {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .py(px(14.))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .items_start()
                .gap(px(12.))
                .child(icon_well(theme, icon_name, tone, 34.0))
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
                                .child(title.into()),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .line_height(px(18.5))
                                .text_color(theme.text_muted)
                                .child(description.into()),
                        ),
                ),
        )
        .child(div().flex_none().child(trailing))
}

fn readonly_trailing(
    theme: &Theme,
    value: &'static str,
    status: &'static str,
    tone: BadgeTone,
) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .items_end()
        .gap(px(5.))
        .child(
            div()
                .max_w(px(205.))
                .text_size(px(12.4))
                .line_height(px(18.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_primary)
                .child(value),
        )
        .child(badge(theme, status, tone, None))
}

fn join_rows(theme: &Theme, rows: Vec<AnyElement>) -> gpui::Div {
    let mut column = div().w_full().flex().flex_col();
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            column = column.child(divider(theme));
        }
        column = column.child(row);
    }
    column
}

fn row_with_feedback(row: gpui::Div, feedback: Option<gpui::Div>) -> AnyElement {
    let mut column = div().w_full().flex().flex_col().gap(px(7.)).child(row);
    if let Some(feedback) = feedback {
        column = column.child(feedback);
    }
    column.into_any_element()
}

fn inline_feedback(
    theme: &Theme,
    feedback: &SettingsFeedback,
    field: SettingsField,
) -> Option<gpui::Div> {
    let (icon_name, color, text) = match feedback {
        SettingsFeedback::Saved { field: saved, .. } if *saved == field => (
            IconName::Check,
            theme.accent_text,
            format!("已保存。{}", field.success_message()),
        ),
        SettingsFeedback::InvalidHistoryLimit { message }
            if field == SettingsField::HistoryLimit =>
        {
            (IconName::Alert, theme.warning_text, message.clone())
        }
        SettingsFeedback::SaveFailed {
            field: failed,
            message,
        } if *failed == field => (IconName::Alert, theme.danger_text, message.clone()),
        _ => return None,
    };
    Some(
        div()
            .w_full()
            .pl(px(46.))
            .flex()
            .items_start()
            .gap(px(6.))
            .child(icon(icon_name, 14.0, color))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(px(12.0))
                    .line_height(px(18.0))
                    .text_color(color)
                    .child(text),
            ),
    )
}

fn notice_panel(
    theme: &Theme,
    tone: BadgeTone,
    icon_name: IconName,
    title: &'static str,
    body: String,
) -> gpui::Div {
    let (background, foreground, border) = tone_colors(theme, tone);
    card(theme)
        .w_full()
        .rounded(px(theme.radius_md))
        .border_color(border)
        .bg(background)
        .p(px(14.))
        .flex()
        .items_start()
        .gap(px(11.))
        .child(
            div()
                .mt(px(1.))
                .flex_none()
                .child(icon(icon_name, 18.0, foreground)),
        )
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
                        .text_color(foreground)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(12.2))
                        .line_height(px(19.))
                        .text_color(theme.text_secondary)
                        .child(body),
                ),
        )
}

fn global_feedback(theme: &Theme, feedback: &SettingsFeedback) -> Option<gpui::Div> {
    match feedback {
        SettingsFeedback::Idle => None,
        SettingsFeedback::Saved { field, .. } => Some(notice_panel(
            theme,
            BadgeTone::Accent,
            IconName::Check,
            "设置已保存",
            field.success_message().to_owned(),
        )),
        SettingsFeedback::InvalidHistoryLimit { message } => Some(notice_panel(
            theme,
            BadgeTone::Warning,
            IconName::Alert,
            "保存历史数量失败",
            message.clone(),
        )),
        SettingsFeedback::SaveFailed { message, .. } => Some(notice_panel(
            theme,
            BadgeTone::Danger,
            IconName::Alert,
            "设置未保存",
            message.clone(),
        )),
    }
}

fn setting_switch<F>(
    theme: &Theme,
    id: &'static str,
    aria_label: &'static str,
    enabled: bool,
    focus: &FocusHandle,
    on_click: F,
) -> Stateful<gpui::Div>
where
    F: Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
{
    let track_bg = if enabled {
        theme.accent
    } else {
        theme.bg_input
    };
    let track_hover = if enabled {
        theme.accent_hover
    } else {
        theme.bg_control_hover
    };
    let track_border = if enabled {
        theme.accent
    } else {
        theme.border_strong
    };
    let hover_border = if enabled {
        theme.accent_hover
    } else {
        theme.border_focus
    };
    let knob_color = if enabled {
        theme.text_on_accent
    } else {
        theme.text_muted
    };
    let focused_border = theme.border_focus;
    let focus_ring = theme.focus_ring_shadow();

    div()
        .id(id)
        .accessibility_id(id)
        .role(Role::Switch)
        .aria_label(aria_label)
        .aria_description(if enabled {
            "当前已开启。点击切换"
        } else {
            "当前已关闭。点击切换"
        })
        .aria_toggled(if enabled {
            Toggled::True
        } else {
            Toggled::False
        })
        .w(px(44.))
        .h(px(24.))
        .flex_none()
        .rounded_full()
        .border_1()
        .border_color(track_border)
        .bg(track_bg)
        .px(px(3.))
        .flex()
        .items_center()
        .when(enabled, |this| this.justify_end())
        .cursor_pointer()
        .tab_stop(true)
        .track_focus(focus)
        .focus(move |style| style.border_color(focused_border).shadow(focus_ring))
        .hover(move |style| style.bg(track_hover).border_color(hover_border))
        .active(|style| style.opacity(0.86))
        .on_click(on_click)
        .child(div().size(px(16.)).rounded_full().bg(knob_color))
}

pub fn render(
    theme: &Theme,
    compact: bool,
    state: &SettingsPageState,
    controller: &SettingsController,
    refs: &SettingsViewRefs<'_>,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let current = controller.applied();
    let feedback = controller.feedback();
    let current_theme = ThemeMode::from(current.theme);

    let show_theme = state.matches(&[
        "外观",
        "颜色主题",
        "主题切换",
        "深色",
        "浅色",
        "主题",
        "颜色",
        "theme",
        "dark",
        "light",
    ]);
    let show_language = state.matches(&[
        "软件语言",
        "简体中文",
        "语言",
        "language",
        "locale",
        "中文",
        "仅提供",
    ]);
    let show_auto_run = state.matches(&[
        "启动时自动检测",
        "启动自动检测",
        "下次启动",
        "startup",
        "auto run",
        "启动",
        "自动检测",
    ]);
    let show_auto_save = state.matches(&[
        "自动保存检测历史",
        "自动保存",
        "历史记录",
        "history",
        "auto save",
        "历史",
        "保存",
    ]);
    let show_limit = state.matches(&[
        "保存历史数量",
        "历史数量",
        "history limit",
        "retention",
        "修剪",
        "数量",
        "1–100",
        "范围",
    ]);
    let show_redaction = state.matches(&[
        "报告自动脱敏",
        "自动脱敏",
        "脱敏",
        "隐私",
        "redact",
        "redaction",
        "敏感信息",
    ]);
    let show_network = state.matches(&[
        "允许网络检查",
        "网络检查",
        "离线",
        "只读",
        "network",
        "offline",
        "联网",
    ]);
    let show_update = state.matches(&[
        "自动更新检查",
        "更新检查",
        "后续版本开放",
        "更新",
        "update",
        "upgrade",
    ]);

    let mut content = page_body(compact).child(page_header(
        theme,
        "SETTINGS",
        "设置",
        "管理外观、检测历史与启动偏好。所有更改只保存在这台电脑，重启后仍然生效。",
    ));

    if let Some(warning) = controller.load_warning() {
        content = content.child(
            notice_panel(
                theme,
                BadgeTone::Warning,
                IconName::Alert,
                "设置文件未能读取，已恢复默认设置",
                warning,
            )
            .child(button(
                "settings-warning-dismiss-button",
                "知道了",
                None,
                ButtonVariant::Secondary,
                theme,
                Some(refs.warning_dismiss_focus),
                true,
                cx.listener(|this, _, window, cx| this.dismiss_settings_warning(window, cx)),
            )),
        );
    }

    if let Some(panel) = global_feedback(theme, &feedback) {
        content = content.child(panel);
    }

    content = content.child(
        card(theme)
            .w_full()
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(field_label(theme, "搜索设置", Some("仅筛选本页")))
            .child(refs.search_input.clone())
            .child(
                div()
                    .text_size(px(12.0))
                    .line_height(px(18.))
                    .text_color(theme.text_muted)
                    .child(if state.is_filtering() {
                        "正在筛选本页设置。清空输入即可恢复全部条目；保存提示与加载警告始终显示。"
                    } else {
                        "输入仅用于筛选本页，不会保存或上传。支持中文粘贴、退格、左右移动与 Ctrl+A / C / V / X。"
                    }),
            ),
    );

    let mut any_setting_visible = false;

    let mut appearance_rows: Vec<AnyElement> = Vec::new();
    if show_theme {
        any_setting_visible = true;
        let dark_selected = current.theme == ThemePreference::Dark;
        let light_selected = current.theme == ThemePreference::Light;
        let dark_variant = if dark_selected {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        };
        let light_variant = if light_selected {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        };
        let dark_button = button(
            "theme-dark-button",
            "深色",
            Some(IconName::Moon),
            dark_variant,
            theme,
            Some(refs.theme_dark_focus),
            true,
            cx.listener(|this, _, window, cx| {
                this.choose_theme(ThemeMode::Dark, window, cx);
            }),
        )
        .w(px(100.))
        .aria_selected(dark_selected)
        .aria_description(if dark_selected {
            "当前主题，已选择"
        } else {
            "切换为深色主题"
        });
        let light_button = button(
            "theme-light-button",
            "浅色",
            Some(IconName::Sun),
            light_variant,
            theme,
            Some(refs.theme_light_focus),
            true,
            cx.listener(|this, _, window, cx| {
                this.choose_theme(ThemeMode::Light, window, cx);
            }),
        )
        .w(px(100.))
        .aria_selected(light_selected)
        .aria_description(if light_selected {
            "当前主题，已选择"
        } else {
            "切换为浅色主题"
        });
        let theme_row = setting_row(
            theme,
            if current_theme.is_dark() {
                IconName::Moon
            } else {
                IconName::Sun
            },
            BadgeTone::Accent,
            "颜色主题",
            format!(
                "当前为{}模式。选择后立即应用到全部页面与控件并保存到本机；重启后保持，当前页面状态不会丢失。",
                current_theme.label()
            ),
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(dark_button)
                .child(light_button),
        );
        appearance_rows.push(row_with_feedback(
            theme_row,
            inline_feedback(theme, &feedback, SettingsField::Theme),
        ));
    }
    if show_language {
        any_setting_visible = true;
        appearance_rows.push(
            setting_row(
                theme,
                IconName::Info,
                BadgeTone::Neutral,
                "软件语言",
                "VibeCheck 当前仅提供简体中文，不提供其他语言或翻译下拉选项；设置值始终为 zh-CN。",
                readonly_trailing(theme, "简体中文", "仅此语言", BadgeTone::Neutral),
            )
            .into_any_element(),
        );
    }
    if !appearance_rows.is_empty() {
        content = content.child(
            card(theme)
                .w_full()
                .p(px(20.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(card_heading(
                    theme,
                    if current_theme.is_dark() {
                        IconName::Moon
                    } else {
                        IconName::Sun
                    },
                    BadgeTone::Accent,
                    "外观与语言",
                    "主题切换即时生效并保存；语言是产品的固定范围。",
                    "即时生效",
                ))
                .child(join_rows(theme, appearance_rows)),
        );
    }

    let mut detection_rows: Vec<AnyElement> = Vec::new();
    if show_auto_run {
        any_setting_visible = true;
        let enabled = current.auto_run_at_startup;
        let state_text = if enabled {
            theme.accent_text
        } else {
            theme.text_muted
        };
        let auto_run_switch = setting_switch(
            theme,
            "auto-run-switch",
            "启动时自动检测",
            enabled,
            refs.auto_run_focus,
            cx.listener(|this, _, window, cx| this.toggle_auto_run_at_startup(window, cx)),
        );
        let row = setting_row(
            theme,
            IconName::Refresh,
            if enabled {
                BadgeTone::Accent
            } else {
                BadgeTone::Neutral
            },
            "启动时自动检测",
            "开启后，仅在下次应用启动且窗口就绪后，自动在后台运行一次全面检查；本次切换不会立即启动。默认关闭。",
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(19.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(state_text)
                        .whitespace_nowrap()
                        .child(if enabled { "已开启" } else { "已关闭" }),
                )
                .child(auto_run_switch),
        );
        detection_rows.push(row_with_feedback(
            row,
            inline_feedback(theme, &feedback, SettingsField::AutoRunAtStartup),
        ));
    }
    if show_auto_save {
        any_setting_visible = true;
        let enabled = current.auto_save_history;
        let state_text = if enabled {
            theme.accent_text
        } else {
            theme.text_muted
        };
        let auto_save_switch = setting_switch(
            theme,
            "auto-save-switch",
            "自动保存检测历史",
            enabled,
            refs.auto_save_focus,
            cx.listener(|this, _, window, cx| this.toggle_auto_save_history(window, cx)),
        );
        let row = setting_row(
            theme,
            IconName::Clock,
            if enabled {
                BadgeTone::Accent
            } else {
                BadgeTone::Neutral
            },
            "自动保存检测历史",
            "开启后，每次完成检查自动将完整快照保存到本机历史；关闭后不再自动保存。更改立即生效，重启后保持。",
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(19.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(state_text)
                        .whitespace_nowrap()
                        .child(if enabled { "已开启" } else { "已关闭" }),
                )
                .child(auto_save_switch),
        );
        detection_rows.push(row_with_feedback(
            row,
            inline_feedback(theme, &feedback, SettingsField::AutoSaveHistory),
        ));
    }
    if show_limit {
        any_setting_visible = true;
        let row = setting_row(
            theme,
            IconName::Reports,
            BadgeTone::Neutral,
            "保存历史数量",
            format!(
                "范围 1–100 条，当前生效 {} 条；下次自动保存历史时按新数量修剪旧记录。",
                current.history_limit
            ),
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().w(px(108.)).child(refs.history_limit_input.clone()))
                .child(
                    button(
                        "settings-history-limit-save-button",
                        "保存数量",
                        Some(IconName::Check),
                        ButtonVariant::Primary,
                        theme,
                        Some(refs.history_limit_save_focus),
                        true,
                        cx.listener(|this, _, window, cx| this.save_history_limit(window, cx)),
                    )
                    .w(px(108.)),
                ),
        );
        detection_rows.push(row_with_feedback(
            row,
            inline_feedback(theme, &feedback, SettingsField::HistoryLimit),
        ));
    }
    if !detection_rows.is_empty() {
        content = content.child(
            card(theme)
                .w_full()
                .p(px(20.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(card_heading(
                    theme,
                    IconName::Clock,
                    BadgeTone::Neutral,
                    "检测与历史",
                    "启动自动检测只在下一次启动生效；历史相关更改在保存后立即生效。",
                    "本机偏好",
                ))
                .child(join_rows(theme, detection_rows)),
        );
    }

    let mut policy_rows: Vec<AnyElement> = Vec::new();
    if show_redaction {
        any_setting_visible = true;
        policy_rows.push(
            setting_row(
                theme,
                IconName::Lock,
                BadgeTone::Accent,
                "报告自动脱敏",
                "导出 Markdown、JSON 与预览前统一清理敏感信息。此策略固定开启且不可关闭，没有关闭选项。",
                readonly_trailing(
                    theme,
                    "开启且不可关闭",
                    "固定开启",
                    BadgeTone::Accent,
                ),
            )
            .into_any_element(),
        );
    }
    if show_network {
        any_setting_visible = true;
        policy_rows.push(
            setting_row(
                theme,
                IconName::Shield,
                BadgeTone::Info,
                "允许网络检查",
                "VibeCheck 的检查、历史与报告均在本机完成，不执行任何网络检查。此项为只读说明。",
                readonly_trailing(theme, "关闭（不执行网络检查）", "只读", BadgeTone::Neutral),
            )
            .into_any_element(),
        );
    }
    if show_update {
        any_setting_visible = true;
        policy_rows.push(
            setting_row(
                theme,
                IconName::Refresh,
                BadgeTone::Neutral,
                "自动更新检查",
                "VibeCheck 当前不连接更新服务，也不在后台下载更新；这里只作后续版本说明，没有启用按钮。",
                readonly_trailing(theme, "后续版本开放", "仅说明", BadgeTone::Neutral),
            )
            .into_any_element(),
        );
    }
    if !policy_rows.is_empty() {
        content = content.child(
            card(theme)
                .w_full()
                .p(px(20.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(card_heading(
                    theme,
                    IconName::Shield,
                    BadgeTone::Info,
                    "隐私、网络与更新",
                    "以下是 VibeCheck 的固定边界，不提供可点击的假开关或无效按钮。",
                    "只读说明",
                ))
                .child(join_rows(theme, policy_rows)),
        );
    }

    if state.is_filtering() && !any_setting_visible {
        content = content.child(
            card(theme)
                .w_full()
                .p(px(26.))
                .flex()
                .items_center()
                .gap(px(14.))
                .child(icon_well(theme, IconName::Search, BadgeTone::Neutral, 42.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .text_size(px(14.5))
                                .line_height(px(21.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_primary)
                                .child("未找到匹配的设置"),
                        )
                        .child(
                            div()
                                .text_size(px(12.3))
                                .line_height(px(19.))
                                .text_color(theme.text_muted)
                                .child("尝试输入「主题」「历史」或「网络」等关键词，或清空输入框查看全部设置。"),
                        ),
                ),
        );
    }

    scrollable_page("settings-page")
        .child(content)
        .into_any_element()
}
