//! Skills route: read-only inventory of user-level Agent skills.
//!
//! The view is a pure projection of [`SkillsState`]. It never reads files on
//! the UI thread and exposes exactly one action, a background refresh. There
//! are no add, write, delete or sync controls.

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Div, FocusHandle, FontWeight, Hsla, IntoElement, Role, SharedString,
    Stateful, div, px,
};
use vibecheck_diagnostics::{SkillInventory, SkillRecord, SkillScanIssue, SkillStatus};

use crate::controller::skills::{
    SkillsPhase, SkillsState, agent_label, redact_description, skill_source_label,
    skill_status_label,
};
use crate::controller::{breakable_display, display_checked_at, safe_truncate};
use crate::ui::assets::{IconName, icon};
use crate::ui::components::{
    BadgeTone, ButtonVariant, badge, button, callout, card, code_chip, icon_well, inset_panel,
    page_body, page_header, scrollable_page, section_title, status_badge,
};
use crate::ui::root::RootView;
use crate::ui::theme::{Theme, mono_font};

const DESCRIPTION_PREVIEW_CHARS: usize = 150;

fn status_visual(status: SkillStatus) -> (BadgeTone, IconName, &'static str) {
    match status {
        SkillStatus::Valid => (
            BadgeTone::Accent,
            IconName::Check,
            skill_status_label(status),
        ),
        SkillStatus::Warning => (
            BadgeTone::Warning,
            IconName::Alert,
            skill_status_label(status),
        ),
        SkillStatus::Invalid => (
            BadgeTone::Danger,
            IconName::Close,
            skill_status_label(status),
        ),
    }
}

fn phase_tone(phase: SkillsPhase) -> BadgeTone {
    match phase {
        SkillsPhase::Idle => BadgeTone::Neutral,
        SkillsPhase::Loading => BadgeTone::Info,
        SkillsPhase::Ready => BadgeTone::Accent,
        SkillsPhase::Failed => BadgeTone::Danger,
    }
}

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

/// Public for view-logic tests: the empty state explains the shared root and
/// Agent folders without presenting fake skills.
pub fn empty_state_copy(inventory: &SkillInventory) -> String {
    format!(
        "已只读检查 {} 个候选根目录：包括共享的 ~/.agents/skills，以及各 Agent 自己的用户级 skills 文件夹（例如 ~/.codex/skills、~/.claude/skills、~/.gemini/skills、~/.cursor/skills）。缺失的目录是正常的。本页只列出各根目录直接包含 SKILL.md 的技能子目录；不会递归扫描项目，不执行技能脚本，也不会创建、修改、删除或同步任何文件。若要添加技能，请手工在相应根目录下创建 <技能名>/SKILL.md（本页不提供写入操作）。",
        inventory.roots_scanned
    )
}

/// Redacts and truncates a description for a collapsed card. Empty text gets
/// an explicit placeholder rather than invented content.
pub fn description_preview(description: &str, expanded: bool) -> String {
    let redacted = redact_description(description);
    let trimmed = redacted.trim();
    if trimmed.is_empty() {
        return "（未提供描述）".to_owned();
    }
    if expanded {
        trimmed.to_owned()
    } else {
        safe_truncate(trimmed, DESCRIPTION_PREVIEW_CHARS)
    }
}

fn stat_card(
    theme: &Theme,
    label: &'static str,
    value: String,
    tone: BadgeTone,
    icon_name: IconName,
) -> Div {
    let (background, foreground, border) = match tone {
        BadgeTone::Neutral => (theme.bg_badge_neutral, theme.text_secondary, theme.border),
        BadgeTone::Accent => (theme.accent_soft, theme.accent_text, theme.accent_border),
        BadgeTone::Warning => (theme.warning_soft, theme.warning_text, theme.warning_border),
        BadgeTone::Danger => (theme.danger_soft, theme.danger_text, theme.danger_border),
        BadgeTone::Info => (theme.info_soft, theme.info_text, theme.info_border),
    };
    card(theme)
        .flex_1()
        .min_w(px(104.))
        .p(px(13.))
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .line_height(px(17.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_muted)
                        .child(label),
                )
                .child(
                    div()
                        .size(px(24.))
                        .flex_none()
                        .rounded(px(7.))
                        .border_1()
                        .border_color(border)
                        .bg(background)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(icon_name, 13.0, foreground)),
                ),
        )
        .child(
            div()
                .font(mono_font())
                .text_size(px(23.))
                .line_height(px(28.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_primary)
                .child(value),
        )
}

fn summary_row(theme: &Theme, inventory: Option<&SkillInventory>) -> Div {
    let value = |value: Option<usize>| {
        value
            .map(|count| count.to_string())
            .unwrap_or_else(|| "—".to_owned())
    };
    let summary = inventory.map(|inventory| &inventory.summary);
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_wrap()
        .gap(px(8.))
        .child(stat_card(
            theme,
            "技能总数",
            value(summary.map(|summary| summary.total)),
            BadgeTone::Neutral,
            IconName::Skills,
        ))
        .child(stat_card(
            theme,
            "有效",
            value(summary.map(|summary| summary.valid)),
            BadgeTone::Accent,
            IconName::Check,
        ))
        .child(stat_card(
            theme,
            "警告",
            value(summary.map(|summary| summary.warning)),
            BadgeTone::Warning,
            IconName::Alert,
        ))
        .child(stat_card(
            theme,
            "无效",
            value(summary.map(|summary| summary.invalid)),
            BadgeTone::Danger,
            IconName::Close,
        ))
        .child(stat_card(
            theme,
            "扫描根数",
            value(inventory.map(|inventory| inventory.roots_scanned)),
            BadgeTone::Info,
            IconName::Search,
        ))
}

fn loading_block(theme: &Theme) -> Stateful<Div> {
    card(theme)
        .id("skills-loading-card")
        .accessibility_id("skills-loading-card")
        .role(Role::Group)
        .aria_label("正在只读扫描用户级技能")
        .w_full()
        .min_w(px(0.))
        .p(px(20.))
        .flex()
        .items_start()
        .gap(px(14.))
        .child(icon_well(theme, IconName::Clock, BadgeTone::Info, 44.0))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(
                    div()
                        .text_size(px(16.))
                        .line_height(px(23.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child("正在只读扫描用户级技能"),
                )
                .child(wrapped_text(
                    "扫描在后台线程执行，不会阻塞界面；只读取各根目录直接子目录的 SKILL.md 元数据，不执行任何脚本。完成后这里会列出真实结果。",
                    12.5,
                    20.0,
                    theme.text_secondary,
                )),
        )
}

fn loading_banner(theme: &Theme) -> Div {
    inset_panel(theme)
        .w_full()
        .min_w(px(0.))
        .px(px(12.))
        .py(px(9.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(icon(IconName::Clock, 15.0, theme.info_text))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(12.0))
                .line_height(px(19.))
                .text_color(theme.info_text)
                .whitespace_normal()
                .child("正在后台刷新技能清单；当前暂时显示上一次扫描结果。"),
        )
}

/// Pure error copy shared by the banner and its unit test.
pub fn error_copy(message: &str, has_inventory: bool) -> String {
    let suffix = if has_inventory {
        " 当前仍显示上一次有效的扫描结果。"
    } else {
        " 尚未获得可显示的技能清单，可稍后点击“刷新技能清单”重试。"
    };
    format!("{message}{suffix}")
}

fn error_callout(theme: &Theme, message: &str, has_inventory: bool) -> Div {
    callout(
        theme,
        BadgeTone::Danger,
        IconName::Alert,
        "技能扫描未能完成",
        error_copy(message, has_inventory),
    )
}

fn root_issues_panel(theme: &Theme, issues: &[SkillScanIssue]) -> Option<Div> {
    if issues.is_empty() {
        return None;
    }
    let rows: Vec<Div> = issues
        .iter()
        .map(|issue| {
            inset_panel(theme)
                .w_full()
                .min_w(px(0.))
                .p(px(10.))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .w_full()
                        .min_w(px(0.))
                        .font(mono_font())
                        .text_size(px(11.0))
                        .line_height(px(17.))
                        .text_color(theme.warning_text)
                        .whitespace_normal()
                        .child(issue.root.clone()),
                )
                .child(wrapped_text(
                    issue.message.clone(),
                    12.0,
                    18.5,
                    theme.text_secondary,
                ))
        })
        .collect();
    Some(
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(section_title(theme, "根目录扫描提示"))
                    .child(badge(
                        theme,
                        format!("{} 条", issues.len()),
                        BadgeTone::Warning,
                        Some(IconName::Alert),
                    )),
            )
            .children(rows),
    )
}

fn empty_state(theme: &Theme, inventory: &SkillInventory) -> Div {
    inset_panel(theme)
        .w_full()
        .min_w(px(0.))
        .p(px(20.))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(10.))
        .child(icon_well(theme, IconName::Skills, BadgeTone::Info, 42.0))
        .child(
            div()
                .text_size(px(16.))
                .line_height(px(23.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_primary)
                .child("尚未发现用户级 Skills"),
        )
        .child(wrapped_text(
            empty_state_copy(inventory),
            12.5,
            20.0,
            theme.text_secondary,
        ))
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .child(code_chip(theme, "~/.agents/skills", BadgeTone::Neutral))
                .child(code_chip(theme, "~/.codex/skills", BadgeTone::Neutral))
                .child(code_chip(theme, "~/.claude/skills", BadgeTone::Neutral))
                .child(code_chip(theme, "~/.gemini/skills", BadgeTone::Neutral))
                .child(code_chip(theme, "~/.cursor/skills", BadgeTone::Neutral)),
        )
}

fn agent_chips(theme: &Theme, agent_ids: &[String]) -> Div {
    if agent_ids.is_empty() {
        return div().flex().items_center().gap(px(6.)).child(code_chip(
            theme,
            "未归属 Agent",
            BadgeTone::Neutral,
        ));
    }
    div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(5.))
        .children(
            agent_ids
                .iter()
                .map(|id| code_chip(theme, agent_label(id).to_owned(), BadgeTone::Info)),
        )
}

fn detail_field(
    theme: &Theme,
    label: &'static str,
    value: impl Into<SharedString>,
    mono: bool,
    breakable: bool,
) -> Div {
    let value = value.into();
    let display = if breakable {
        SharedString::from(breakable_display(value.as_ref()))
    } else {
        value
    };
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
                .w(px(88.))
                .flex_none()
                .text_size(px(11.5))
                .line_height(px(19.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(label),
        )
        .child(value_style.child(display))
}

fn details_panel(theme: &Theme, skill: &SkillRecord) -> Div {
    let full_description = description_preview(&skill.description, true);
    let agents = if skill.agent_ids.is_empty() {
        "无".to_owned()
    } else {
        skill
            .agent_ids
            .iter()
            .map(|id| format!("{}（{}）", agent_label(id), id))
            .collect::<Vec<_>>()
            .join("、")
    };
    let mut panel = inset_panel(theme)
        .w_full()
        .min_w(px(0.))
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(7.))
        .child(
            div()
                .text_size(px(12.0))
                .line_height(px(18.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_primary)
                .child("技能详情"),
        )
        .child(detail_field(
            theme,
            "完整描述",
            full_description,
            false,
            false,
        ))
        .child(detail_field(
            theme,
            "技能文件",
            skill.skill_file_path.clone(),
            true,
            true,
        ))
        .child(detail_field(
            theme,
            "物理目录",
            skill.directory_path.clone(),
            true,
            true,
        ))
        .child(detail_field(
            theme,
            "扫描根目录",
            skill.root.clone(),
            true,
            true,
        ))
        .child(detail_field(
            theme,
            "来源",
            skill_source_label(skill.source_kind),
            false,
            false,
        ))
        .child(detail_field(theme, "归属 Agent", agents, false, false))
        .child(detail_field(
            theme,
            "状态",
            skill_status_label(skill.status),
            false,
            false,
        ));
    if skill.warnings.is_empty() {
        panel = panel.child(detail_field(theme, "警告", "无警告", false, false));
    } else {
        for warning in &skill.warnings {
            panel = panel.child(detail_field(
                theme,
                "警告",
                format!("• {}", redact_description(warning)),
                false,
                false,
            ));
        }
    }
    panel
}

fn skill_card(
    theme: &Theme,
    index: usize,
    skill: &SkillRecord,
    expanded: bool,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let (status_tone, status_icon, status_label) = status_visual(skill.status);
    let key = skill.directory_path.clone();
    let key_for_toggle = key.clone();
    let preview = description_preview(&skill.description, expanded);
    let aria_label = format!(
        "{}，{}，{}，归属 {} 个 Agent",
        skill.name,
        status_label,
        skill_source_label(skill.source_kind),
        skill.agent_ids.len()
    );
    let aria_description = format!(
        "{}；目录：{}",
        safe_truncate(&redact_description(&skill.description), 220),
        skill.directory_path
    );
    let mut card = card(theme)
        .id(SharedString::from(format!("skills-card-{index}")))
        .role(Role::Group)
        .aria_label(SharedString::from(aria_label))
        .aria_description(SharedString::from(aria_description))
        .w_full()
        .min_w(px(0.))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(9.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_start()
                .gap(px(12.))
                .child(icon_well(theme, IconName::Skills, status_tone, 40.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .w_full()
                                .min_w(px(0.))
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(15.5))
                                        .line_height(px(22.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_primary)
                                        .child(skill.name.clone()),
                                )
                                .child(badge(theme, status_label, status_tone, Some(status_icon)))
                                .child(badge(
                                    theme,
                                    skill_source_label(skill.source_kind),
                                    match skill.source_kind {
                                        vibecheck_diagnostics::SkillSourceKind::Shared => {
                                            BadgeTone::Info
                                        }
                                        vibecheck_diagnostics::SkillSourceKind::Agent => {
                                            BadgeTone::Neutral
                                        }
                                    },
                                    None,
                                ))
                                .when(!skill.warnings.is_empty(), |this| {
                                    this.child(badge(
                                        theme,
                                        format!("{} 条提示", skill.warnings.len()),
                                        BadgeTone::Warning,
                                        Some(IconName::Alert),
                                    ))
                                }),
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
                                        .child("归属"),
                                )
                                .child(agent_chips(theme, &skill.agent_ids)),
                        ),
                ),
        )
        .child(wrapped_text(preview, 12.5, 19.5, theme.text_secondary))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(11.0))
                        .line_height(px(17.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_muted)
                        .child("目录"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .font(mono_font())
                        .text_size(px(11.0))
                        .line_height(px(17.))
                        .text_color(theme.text_muted)
                        .truncate()
                        .child(skill.directory_path.clone()),
                ),
        );
    if !expanded && !skill.warnings.is_empty() {
        card = card.child(wrapped_text(
            format!("提示：{}", redact_description(&skill.warnings[0])),
            11.5,
            18.0,
            theme.warning_text,
        ));
    }
    card = card.child(
        div().w_full().flex().items_center().gap(px(6.)).child(
            button(
                SharedString::from(format!("skills-details-{index}")),
                if expanded {
                    "收起详情"
                } else {
                    "查看详情"
                },
                Some(IconName::ArrowRight),
                ButtonVariant::Ghost,
                theme,
                None,
                true,
                cx.listener(move |this, _, _, cx| {
                    this.toggle_skill_details(&key_for_toggle, cx);
                }),
            )
            .h(px(32.))
            .px(px(10.))
            .text_size(px(11.5)),
        ),
    );
    if expanded {
        card = card.child(details_panel(theme, skill));
    }
    card
}

/// Render the Skills route. The worker controller is owned by `RootView`;
/// this function only projects state and forwards the refresh click.
pub fn render(
    theme: &Theme,
    compact: bool,
    state: &SkillsState,
    refresh_focus: &FocusHandle,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let phase = state.phase();
    let inventory = state.inventory();
    let mut page = page_body(compact)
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
                        "SKILLS",
                        "技能管理",
                        "只读清点当前用户级 Agent Skills：查看共享与 Agent 专属技能的名称、描述、状态、归属与路径。不在本页创建、修改、删除或同步任何技能。",
                    )),
                )
                .child(
                    div().flex_none().pt(px(4.)).child(status_badge(
                        theme,
                        phase.label(),
                        phase_tone(phase),
                    )),
                ),
        )
        .child(callout(
            theme,
            BadgeTone::Info,
            IconName::Lock,
            "只读清点 · 不执行技能脚本",
            "VibeCheck 只读取各 Agent 用户级 skills 根目录与共享 ~/.agents/skills 的直接子目录 SKILL.md 元数据，按物理目录去重并合并归属。不读取脚本内容、不执行技能，也不创建、修改、删除或同步任何文件。",
        ))
        .child(summary_row(theme, inventory));

    let mut toolbar = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(10.))
        .child(
            div()
                .flex_1()
                .min_w(px(200.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(19.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child(match phase {
                            SkillsPhase::Idle => "尚未扫描技能目录",
                            SkillsPhase::Loading => "正在后台只读扫描技能目录…",
                            SkillsPhase::Ready => "技能清单已加载",
                            SkillsPhase::Failed => "最近一次扫描未成功",
                        }),
                )
                .child(
                    div()
                        .text_size(px(11.3))
                        .line_height(px(17.))
                        .text_color(theme.text_muted)
                        .whitespace_normal()
                        .child(match inventory {
                            Some(inventory) => format!(
                                "最近扫描：{}（本地时间） · 扫描在后台线程执行，不阻塞界面",
                                display_checked_at(&inventory.generated_at)
                            ),
                            None => "扫描在后台线程执行，只读访问用户级目录，不阻塞界面".to_owned(),
                        }),
                ),
        )
        .child(button(
            "skills-refresh-button",
            if state.is_loading() {
                "正在扫描…"
            } else {
                "刷新技能清单"
            },
            Some(IconName::Refresh),
            ButtonVariant::Secondary,
            theme,
            Some(refresh_focus),
            !state.is_loading(),
            cx.listener(|this, _, _, cx| this.refresh_skills(cx)),
        ));
    if state.is_loading() {
        toolbar = toolbar.child(
            div()
                .flex_none()
                .text_size(px(11.0))
                .line_height(px(17.))
                .text_color(theme.info_text)
                .child("正在扫描…"),
        );
    }
    page = page.child(toolbar);

    if let Some(error) = state.error() {
        page = page.child(error_callout(theme, error, inventory.is_some()));
    }
    if state.is_loading() {
        if inventory.is_none() {
            page = page.child(loading_block(theme));
        } else {
            page = page.child(loading_banner(theme));
        }
    }

    if let Some(inventory) = inventory {
        if let Some(issues) = root_issues_panel(theme, &inventory.issues) {
            page = page.child(issues);
        }
        if inventory.skills.is_empty() {
            if !state.is_loading() {
                page = page.child(empty_state(theme, inventory));
            }
        } else {
            page = page.child(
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
                            .flex_wrap()
                            .gap(px(7.))
                            .child(section_title(theme, "已发现的技能"))
                            .child(badge(
                                theme,
                                format!("{} 个物理技能", inventory.skills.len()),
                                BadgeTone::Neutral,
                                None,
                            ))
                            .child(badge(
                                theme,
                                "按物理目录去重 · 合并 Agent 归属",
                                BadgeTone::Info,
                                None,
                            )),
                    )
                    .child(wrapped_text(
                        "同名但位于不同物理目录的技能会分别列出；同一目录被多个 Agent 看到时只显示一条并合并归属。状态为“警告”或“无效”的条目可展开查看具体原因。",
                        12.0,
                        19.0,
                        theme.text_muted,
                    )),
            );
            let cards: Vec<Stateful<Div>> = inventory
                .skills
                .iter()
                .enumerate()
                .map(|(index, skill)| {
                    skill_card(
                        theme,
                        index,
                        skill,
                        state.is_details_open(&skill.directory_path),
                        cx,
                    )
                })
                .collect();
            page = page.child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .children(cards),
            );
        }
    }

    page = page.child(
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .items_start()
            .gap(px(8.))
            .child(
                div()
                    .mt(px(1.))
                    .flex_none()
                    .child(icon(IconName::Lock, 13.0, theme.text_muted)),
            )
            .child(wrapped_text(
                "只读清点：本页没有写入、同步、删除或执行技能的操作；技能描述与警告仅作为本机文本展示。",
                11.3,
                17.0,
                theme.text_muted,
            )),
    );

    scrollable_page("skills-page")
        .child(page)
        .into_any_element()
}
