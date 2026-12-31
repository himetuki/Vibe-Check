//! Markdown and JSON diagnostic report generation.
//!
//! [`ReportGenerator`] is the single report pipeline:
//!
//! 1. resolve the requested scope to a canonical set of categories (rejecting
//!    an empty custom selection);
//! 2. filter the snapshot's results to those categories and re-run the shared
//!    [`HealthScoreCalculator`] on the filtered set, so excluded or untested
//!    categories are never treated as failures;
//! 3. redact every modeled string field (including metadata keys/values, FAQ,
//!    issue text, path, version, timestamps, and the privacy-safe MCP detail
//!    report) with [`Redactor`];
//! 4. render Markdown from the sanitized values, or serialize a typed report
//!    with `serde_json` so the pretty JSON is structurally valid by construction.
//!
//! The produced [`ReportDocument`] always has `redacted == true`. Preview, copy,
//! and export in the UI should all use the same document value.

use std::collections::BTreeMap;
use std::fmt;

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

pub use vibecheck_core::reports::{
    REPORT_PRODUCT, REPORT_PRODUCT_VERSION, REPORT_SCHEMA_VERSION, ReportDocument, ReportFormat,
    ReportRequest, ReportScope,
};
use vibecheck_core::{
    CATEGORY_ORDER, DiagnosticCategory, DiagnosticGroup, DiagnosticIssue, DiagnosticResult,
    DiagnosticSnapshot, DiagnosticStatus, FaqEntry, HealthScore, HealthScoreCalculator,
    IssueSeverity, McpCheck, McpCheckOutcome, McpDiagnosticReport, McpEnvReference,
    McpServerReport, category_weight,
};

use crate::security::{REDACTED, Redactor, is_sensitive_key};

const PRIVACY_STATEMENT_ZH: &str = "本报告由 VibeCheck 在本机生成，仅包含本次诊断快照中已建模的结果。所有字符串字段在渲染或序列化前已逐字段脱敏，识别到的凭据和敏感键值统一替换为 [REDACTED]，不保留原值或长度。报告不包含 MCP 原始命令行参数或环境变量值，不启动配置中的命令，不包含遥测或上传信息。健康度仅代表配置完整性，不代表电脑安全性、性能或软件兼容性。";

/// Validation or rendering failure returned by [`ReportGenerator::generate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReportError {
    /// `ReportScope::Custom` was selected without any category.
    EmptyCustomSelection,
    /// `serde_json` failed to serialize the typed JSON report.
    Serialization(String),
}

impl fmt::Display for ReportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyCustomSelection => {
                formatter.write_str("自定义报告至少需要选择一个诊断分类。")
            }
            Self::Serialization(message) => write!(formatter, "生成 JSON 报告失败：{message}"),
        }
    }
}

impl std::error::Error for ReportError {}

/// Resolves a scope and custom selection to canonical included categories.
///
/// Duplicates and ordering in `custom_categories` are normalized for
/// `ReportScope::Custom`; fixed scopes ignore the custom list. An empty custom
/// selection returns [`ReportError::EmptyCustomSelection`] instead of silently
/// producing a full or empty report.
pub fn resolve_categories(
    scope: ReportScope,
    custom_categories: &[DiagnosticCategory],
) -> Result<Vec<DiagnosticCategory>, ReportError> {
    let categories = scope.included_categories(custom_categories);
    if scope == ReportScope::Custom && categories.is_empty() {
        return Err(ReportError::EmptyCustomSelection);
    }
    Ok(categories)
}

/// One issue copied into the report's top-level issue list with its source
/// result context. All text fields are already redacted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportIssue {
    pub result_id: String,
    pub result_name: String,
    pub category: DiagnosticCategory,
    pub group: DiagnosticGroup,
    pub code: String,
    pub title: String,
    pub message: String,
    pub severity: IssueSeverity,
    pub recommendation: Option<String>,
}

/// Report generator shared by Reports preview, clipboard copy, and export.
#[derive(Clone, Debug)]
pub struct ReportGenerator {
    fixed_generated_at: Option<String>,
    redactor: Redactor,
}

impl Default for ReportGenerator {
    fn default() -> Self {
        Self::new()
    }
}

impl ReportGenerator {
    /// Creates a generator that stamps reports with the current UTC time.
    pub fn new() -> Self {
        Self {
            fixed_generated_at: None,
            redactor: Redactor::new(),
        }
    }

    /// Creates a generator with a fixed timestamp, for deterministic reports
    /// and reproducible tests. Invalid or unusual timestamp strings are still
    /// redacted and produce a sanitized filename fallback.
    pub fn with_generated_at(timestamp: impl Into<String>) -> Self {
        Self {
            fixed_generated_at: Some(timestamp.into()),
            redactor: Redactor::new(),
        }
    }

    /// Replaces the redactor used for every string field.
    pub fn with_redactor(mut self, redactor: Redactor) -> Self {
        self.redactor = redactor;
        self
    }

    fn raw_generated_at(&self) -> String {
        self.fixed_generated_at
            .clone()
            .unwrap_or_else(|| Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true))
    }

    /// Generates one redacted report document for the snapshot and request.
    ///
    /// A scope that matches no results still produces a valid, explicitly
    /// "未检测" report with `health.score == None` and coverage `0.0`; it never
    /// invents data or reports untested categories as failures. Only an empty
    /// custom category selection is rejected.
    pub fn generate(
        &self,
        snapshot: &DiagnosticSnapshot,
        request: &ReportRequest,
    ) -> Result<ReportDocument, ReportError> {
        let included = resolve_categories(request.scope, &request.custom_categories)?;
        let redactor = &self.redactor;
        let mut redacted_fields = 0usize;

        let generated_at = clean(redactor, &self.raw_generated_at(), &mut redacted_fields);

        let mut results = Vec::new();
        for result in &snapshot.results {
            if included.contains(&result.category) {
                results.push(redact_result(redactor, result, &mut redacted_fields));
            }
        }

        // Score the filtered results only, so excluded categories and
        // untested categories never enter the denominator as failures.
        let health = HealthScoreCalculator::new().calculate(&results);

        let mcp_report = if included.contains(&DiagnosticCategory::Mcp) {
            snapshot
                .mcp_report
                .as_ref()
                .map(|report| redact_mcp_report(redactor, report, &mut redacted_fields))
        } else {
            None
        };

        let issues = collect_issues(&results);
        let meta = ReportMeta {
            scope: request.scope,
            generated_at,
            included_categories: included.clone(),
            snapshot_id: clean(redactor, &snapshot.id, &mut redacted_fields),
            snapshot_completed_at: clean(redactor, &snapshot.completed_at, &mut redacted_fields),
            snapshot_scope: clean(redactor, &snapshot.scope, &mut redacted_fields),
        };
        let suggested_filename =
            build_filename(request.scope, &included, &meta.generated_at, request.format);
        let content = match request.format {
            ReportFormat::Markdown => render_markdown(
                &meta,
                &health,
                &results,
                &issues,
                mcp_report.as_ref(),
                redacted_fields,
            ),
            ReportFormat::Json => render_json(
                &meta,
                &health,
                &results,
                &issues,
                mcp_report.as_ref(),
                redacted_fields,
            )?,
        };

        Ok(ReportDocument {
            content,
            format: request.format,
            scope: request.scope,
            extension: request.format.extension().to_owned(),
            suggested_filename,
            redacted: true,
            generated_at: meta.generated_at,
            included_categories: included,
            redacted_field_count: redacted_fields,
        })
    }
}

/// Convenience wrapper equivalent to
/// `ReportGenerator::new().generate(snapshot, request)`.
pub fn generate_report(
    snapshot: &DiagnosticSnapshot,
    request: &ReportRequest,
) -> Result<ReportDocument, ReportError> {
    ReportGenerator::new().generate(snapshot, request)
}

/// Returns a copy of a diagnostic snapshot with every modeled string field
/// redacted by the shared [`Redactor`].
///
/// Report rendering uses the same field cleaning pipeline. Local history
/// persistence also calls this function before serializing a snapshot so a
/// credential-shaped value that reached a modeled field (for example a
/// checker-supplied path, metadata value, or MCP server name/command) can
/// never be written verbatim to SQLite. Structural fields, statuses, weights
/// and issue counts are preserved, so scores and history summaries do not
/// change.
pub fn redact_snapshot(snapshot: &DiagnosticSnapshot) -> DiagnosticSnapshot {
    let redactor = Redactor::new();
    let mut redacted_fields = 0usize;
    DiagnosticSnapshot {
        id: clean(&redactor, &snapshot.id, &mut redacted_fields),
        completed_at: clean(&redactor, &snapshot.completed_at, &mut redacted_fields),
        scope: clean(&redactor, &snapshot.scope, &mut redacted_fields),
        results: snapshot
            .results
            .iter()
            .map(|result| redact_result(&redactor, result, &mut redacted_fields))
            .collect(),
        mcp_report: snapshot
            .mcp_report
            .as_ref()
            .map(|report| redact_mcp_report(&redactor, report, &mut redacted_fields)),
    }
}

struct ReportMeta {
    scope: ReportScope,
    generated_at: String,
    included_categories: Vec<DiagnosticCategory>,
    snapshot_id: String,
    snapshot_completed_at: String,
    snapshot_scope: String,
}

fn clean(redactor: &Redactor, value: &str, changed: &mut usize) -> String {
    let sanitized = redactor.redact(value);
    if sanitized != value {
        *changed += 1;
    }
    sanitized
}

fn clean_option(
    redactor: &Redactor,
    value: &Option<String>,
    changed: &mut usize,
) -> Option<String> {
    value
        .as_deref()
        .map(|inner| clean(redactor, inner, changed))
}

fn redact_issue(
    redactor: &Redactor,
    issue: &DiagnosticIssue,
    changed: &mut usize,
) -> DiagnosticIssue {
    DiagnosticIssue {
        code: clean(redactor, &issue.code, changed),
        title: clean(redactor, &issue.title, changed),
        message: clean(redactor, &issue.message, changed),
        severity: issue.severity,
        recommendation: clean_option(redactor, &issue.recommendation, changed),
    }
}

fn redact_faq(redactor: &Redactor, entry: &FaqEntry, changed: &mut usize) -> FaqEntry {
    FaqEntry {
        question: clean(redactor, &entry.question, changed),
        answer: clean(redactor, &entry.answer, changed),
    }
}

fn redact_result(
    redactor: &Redactor,
    result: &DiagnosticResult,
    changed: &mut usize,
) -> DiagnosticResult {
    let mut metadata = BTreeMap::new();
    for (raw_key, raw_value) in &result.metadata {
        // A metadata entry is a JSON-style key/value pair. If the key itself
        // names a credential (api_key, password, access_token, …), replace its
        // value regardless of how the value is shaped.
        let sensitive_key = is_sensitive_key(raw_key);
        let key = clean(redactor, raw_key, changed);
        let value = if sensitive_key || is_sensitive_key(&key) {
            if raw_value.as_str() != REDACTED {
                *changed += 1;
            }
            REDACTED.to_owned()
        } else {
            clean(redactor, raw_value, changed)
        };
        metadata.insert(key, value);
    }
    DiagnosticResult {
        id: clean(redactor, &result.id, changed),
        name: clean(redactor, &result.name, changed),
        category: result.category,
        group: result.group,
        status: result.status,
        summary: clean(redactor, &result.summary, changed),
        details: clean_option(redactor, &result.details, changed),
        detected_version: clean_option(redactor, &result.detected_version, changed),
        executable_path: clean_option(redactor, &result.executable_path, changed),
        issues: result
            .issues
            .iter()
            .map(|issue| redact_issue(redactor, issue, changed))
            .collect(),
        weight: result.weight,
        warning_credit: result.warning_credit,
        is_optional: result.is_optional,
        check_method: clean(redactor, &result.check_method, changed),
        explanation: clean(redactor, &result.explanation, changed),
        official_url: clean_option(redactor, &result.official_url, changed),
        faq: result
            .faq
            .iter()
            .map(|entry| redact_faq(redactor, entry, changed))
            .collect(),
        metadata,
        checked_at: clean(redactor, &result.checked_at, changed),
    }
}

fn redact_mcp_check(redactor: &Redactor, check: &McpCheck, changed: &mut usize) -> McpCheck {
    McpCheck {
        kind: check.kind,
        title: clean(redactor, &check.title, changed),
        outcome: check.outcome,
        explanation: clean(redactor, &check.explanation, changed),
        recommendation: clean_option(redactor, &check.recommendation, changed),
    }
}

fn redact_mcp_server(
    redactor: &Redactor,
    server: &McpServerReport,
    changed: &mut usize,
) -> McpServerReport {
    McpServerReport {
        name: clean(redactor, &server.name, changed),
        command: clean_option(redactor, &server.command, changed),
        argument_count: server.argument_count,
        environment_variable_names: server
            .environment_variable_names
            .iter()
            .map(|name| clean(redactor, name, changed))
            .collect(),
        environment_references: server
            .environment_references
            .iter()
            .map(|reference| McpEnvReference {
                name: clean(redactor, &reference.name, changed),
                defined: reference.defined,
            })
            .collect(),
        resolved_command_path: clean_option(redactor, &server.resolved_command_path, changed),
        working_directory: clean_option(redactor, &server.working_directory, changed),
        status: server.status,
        summary: clean(redactor, &server.summary, changed),
        checks: server
            .checks
            .iter()
            .map(|check| redact_mcp_check(redactor, check, changed))
            .collect(),
    }
}

fn redact_mcp_report(
    redactor: &Redactor,
    report: &McpDiagnosticReport,
    changed: &mut usize,
) -> McpDiagnosticReport {
    McpDiagnosticReport {
        config_path: clean(redactor, &report.config_path, changed),
        analyzed_at: clean(redactor, &report.analyzed_at, changed),
        status: report.status,
        summary: clean(redactor, &report.summary, changed),
        explanation: clean(redactor, &report.explanation, changed),
        file_checks: report
            .file_checks
            .iter()
            .map(|check| redact_mcp_check(redactor, check, changed))
            .collect(),
        servers: report
            .servers
            .iter()
            .map(|server| redact_mcp_server(redactor, server, changed))
            .collect(),
        static_notice: clean(redactor, &report.static_notice, changed),
        faq: report
            .faq
            .iter()
            .map(|entry| redact_faq(redactor, entry, changed))
            .collect(),
    }
}

fn collect_issues(results: &[DiagnosticResult]) -> Vec<ReportIssue> {
    let mut issues = Vec::new();
    for result in results {
        for issue in &result.issues {
            issues.push(ReportIssue {
                result_id: result.id.clone(),
                result_name: result.name.clone(),
                category: result.category,
                group: result.group,
                code: issue.code.clone(),
                title: issue.title.clone(),
                message: issue.message.clone(),
                severity: issue.severity,
                recommendation: issue.recommendation.clone(),
            });
        }
    }
    issues
}

fn category_label_zh(category: DiagnosticCategory) -> &'static str {
    match category {
        DiagnosticCategory::System => "系统基础",
        DiagnosticCategory::Environment => "开发环境",
        DiagnosticCategory::CodingTools => "AI Coding 工具",
        DiagnosticCategory::Mcp => "MCP 诊断",
    }
}

fn category_slug(category: DiagnosticCategory) -> &'static str {
    match category {
        DiagnosticCategory::System => "system",
        DiagnosticCategory::Environment => "environment",
        DiagnosticCategory::CodingTools => "coding_tools",
        DiagnosticCategory::Mcp => "mcp",
    }
}

fn category_filename_slug(category: DiagnosticCategory) -> &'static str {
    match category {
        DiagnosticCategory::System => "system",
        DiagnosticCategory::Environment => "environment",
        DiagnosticCategory::CodingTools => "coding-tools",
        DiagnosticCategory::Mcp => "mcp",
    }
}

fn category_heading(category: DiagnosticCategory) -> &'static str {
    match category {
        DiagnosticCategory::System => "System（系统基础）",
        DiagnosticCategory::Environment => "Development Environment（开发环境）",
        DiagnosticCategory::CodingTools => "AI Coding Tools（AI Coding 工具）",
        DiagnosticCategory::Mcp => "MCP Diagnostics（MCP 静态诊断）",
    }
}

fn status_label_zh(status: DiagnosticStatus) -> &'static str {
    match status {
        DiagnosticStatus::Passed => "通过",
        DiagnosticStatus::Warning => "警告",
        DiagnosticStatus::Failed => "失败",
        DiagnosticStatus::NotFound => "未找到",
        DiagnosticStatus::Skipped => "已跳过",
        DiagnosticStatus::Unknown => "未知",
    }
}

fn status_slug(status: DiagnosticStatus) -> &'static str {
    match status {
        DiagnosticStatus::Passed => "passed",
        DiagnosticStatus::Warning => "warning",
        DiagnosticStatus::Failed => "failed",
        DiagnosticStatus::NotFound => "not_found",
        DiagnosticStatus::Skipped => "skipped",
        DiagnosticStatus::Unknown => "unknown",
    }
}

fn severity_label_zh(severity: IssueSeverity) -> &'static str {
    match severity {
        IssueSeverity::Info => "提示",
        IssueSeverity::Low => "低",
        IssueSeverity::Medium => "中",
        IssueSeverity::High => "高",
        IssueSeverity::Critical => "严重",
    }
}

fn severity_slug(severity: IssueSeverity) -> &'static str {
    match severity {
        IssueSeverity::Info => "info",
        IssueSeverity::Low => "low",
        IssueSeverity::Medium => "medium",
        IssueSeverity::High => "high",
        IssueSeverity::Critical => "critical",
    }
}

fn group_label_zh(group: DiagnosticGroup) -> &'static str {
    match group {
        DiagnosticGroup::SystemBasics => "系统基础",
        DiagnosticGroup::DevelopmentEnvironment => "开发基础",
        DiagnosticGroup::AiCodingEnvironment => "AI Coding 环境",
        DiagnosticGroup::DevelopmentAuxiliary => "开发辅助",
        DiagnosticGroup::CodingTools => "Coding 工具",
        DiagnosticGroup::Mcp => "MCP",
    }
}

fn group_slug(group: DiagnosticGroup) -> &'static str {
    match group {
        DiagnosticGroup::SystemBasics => "system_basics",
        DiagnosticGroup::DevelopmentEnvironment => "development_environment",
        DiagnosticGroup::AiCodingEnvironment => "ai_coding_environment",
        DiagnosticGroup::DevelopmentAuxiliary => "development_auxiliary",
        DiagnosticGroup::CodingTools => "coding_tools",
        DiagnosticGroup::Mcp => "mcp",
    }
}

fn mcp_outcome_label_zh(outcome: McpCheckOutcome) -> &'static str {
    match outcome {
        McpCheckOutcome::Passed => "静态检查通过（未启动服务器）",
        McpCheckOutcome::Warning => "警告",
        McpCheckOutcome::Failed => "失败",
        McpCheckOutcome::Unknown => "未验证",
    }
}

fn mcp_outcome_slug(outcome: McpCheckOutcome) -> &'static str {
    match outcome {
        McpCheckOutcome::Passed => "passed",
        McpCheckOutcome::Warning => "warning",
        McpCheckOutcome::Failed => "failed",
        McpCheckOutcome::Unknown => "unknown",
    }
}

fn format_number(value: f64) -> String {
    if !value.is_finite() {
        return "—".to_owned();
    }
    if (value - value.round()).abs() < 1e-9 {
        return format!("{value:.0}");
    }
    let formatted = format!("{value:.2}");
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

/// Collapses all whitespace/control characters in a field to single spaces so
/// untrusted text can never inject Markdown headings, list items, or fences.
fn md_inline(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut pending_space = false;
    for character in value.chars() {
        if character.is_whitespace() || character.is_control() {
            if !output.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                output.push(' ');
                pending_space = false;
            }
            output.push(character);
        }
    }
    output.trim().to_owned()
}

fn md_text_or_none(value: &str) -> String {
    let inline = md_inline(value);
    if inline.is_empty() {
        "（无）".to_owned()
    } else {
        inline
    }
}

fn md_optional(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(md_inline)
        .filter(|text| !text.is_empty())
}

fn recommendation_text(recommendation: Option<&String>) -> String {
    recommendation
        .map(|text| md_inline(text))
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "无".to_owned())
}

fn weight_description(result: &DiagnosticResult) -> String {
    if result.is_optional {
        format!(
            "{}（可选，不计入评分与覆盖率）",
            format_number(result.weight)
        )
    } else if !result.weight.is_finite() {
        "非有限权重（不计入评分与覆盖率）".to_owned()
    } else if result.weight <= 0.0 {
        format!(
            "{}（权重不为正，不计入评分与覆盖率）",
            format_number(result.weight)
        )
    } else {
        format!(
            "{}（必需加权项，计入评分与覆盖率）",
            format_number(result.weight)
        )
    }
}

fn included_labels(included: &[DiagnosticCategory]) -> String {
    if included.is_empty() {
        return "无".to_owned();
    }
    included
        .iter()
        .map(|category| {
            format!(
                "{}（{}）",
                category_label_zh(*category),
                category_slug(*category)
            )
        })
        .collect::<Vec<_>>()
        .join("、")
}

fn excluded_labels(included: &[DiagnosticCategory]) -> String {
    let excluded: Vec<String> = CATEGORY_ORDER
        .into_iter()
        .filter(|category| !included.contains(category))
        .map(|category| {
            format!(
                "{}（{}）",
                category_label_zh(category),
                category_slug(category)
            )
        })
        .collect();
    if excluded.is_empty() {
        "无".to_owned()
    } else {
        excluded.join("、")
    }
}

fn push_table_row(out: &mut String, cells: &[String]) {
    out.push_str("| ");
    out.push_str(&cells.join(" | "));
    out.push_str(" |\n");
}

fn render_markdown(
    meta: &ReportMeta,
    health: &HealthScore,
    results: &[DiagnosticResult],
    issues: &[ReportIssue],
    mcp_report: Option<&McpDiagnosticReport>,
    redacted_fields: usize,
) -> String {
    let mut out = String::new();
    out.push_str("# VibeCheck Diagnostic Report\n\n");
    out.push_str(&format!("- 产品：{REPORT_PRODUCT}\n"));
    out.push_str(&format!("- 版本：{REPORT_PRODUCT_VERSION}\n"));
    out.push_str(&format!(
        "- 生成时间（UTC / ISO 8601）：{}\n",
        md_text_or_none(&meta.generated_at)
    ));
    out.push_str(&format!(
        "- 报告范围：{}（Scope: {}）\n",
        meta.scope.label_zh(),
        meta.scope.slug()
    ));
    out.push_str(&format!(
        "- 纳入分类：{}\n",
        included_labels(&meta.included_categories)
    ));
    out.push_str(&format!(
        "- 未纳入分类：{}\n",
        excluded_labels(&meta.included_categories)
    ));
    out.push_str("- 自动脱敏：已启用（固定开启；替换占位符 [REDACTED]）\n");
    out.push_str(&format!(
        "- 快照 ID：{}\n",
        md_text_or_none(&meta.snapshot_id)
    ));
    out.push_str(&format!(
        "- 快照完成时间：{}\n",
        md_text_or_none(&meta.snapshot_completed_at)
    ));
    out.push('\n');
    out.push_str("> 说明：健康度是按本报告纳入范围重新计算的配置完整性指标，不代表电脑安全性、性能或软件兼容性；未检测、跳过、未知和可选检查项不会被当作失败。\n\n");

    out.push_str("## 健康度概览\n\n");
    match health.score {
        Some(score) => out.push_str(&format!("- 健康度评分：{score} / 100\n")),
        None => out.push_str("- 健康度评分：暂无（所选范围内没有可评估的必需检查项）\n"),
    }
    out.push_str(&format!("- 覆盖率：{:.1}%\n", health.coverage_percent));
    out.push_str(&format!(
        "- 必需加权项：已评估 {} / 登记 {}\n",
        format_number(health.evaluated_weight),
        format_number(health.total_required_weight)
    ));
    out.push_str(&format!(
        "- 检查项状态：通过 {} / 警告 {} / 失败 {} / 未找到 {} / 跳过 {} / 未知 {}\n",
        health.counts.passed,
        health.counts.warning,
        health.counts.failed,
        health.counts.not_found,
        health.counts.skipped,
        health.counts.unknown
    ));
    out.push_str(&format!(
        "- 问题严重度：严重 {} / 高 {} / 中 {} / 低 {} / 提示 {}\n",
        health.issues_by_severity.critical,
        health.issues_by_severity.high,
        health.issues_by_severity.medium,
        health.issues_by_severity.low,
        health.issues_by_severity.info
    ));
    if results.is_empty() {
        out.push_str("- 未检测说明：所选范围内没有任何诊断结果（0 项），因此不计算健康度，也不将任何分类视为失败。\n");
    }
    out.push('\n');

    push_table_row(
        &mut out,
        &[
            "分类".to_owned(),
            "是否纳入".to_owned(),
            "分类权重".to_owned(),
            "分类得分（0–100）".to_owned(),
            "覆盖率".to_owned(),
            "通过".to_owned(),
            "警告".to_owned(),
            "失败".to_owned(),
            "未找到".to_owned(),
            "跳过".to_owned(),
            "未知".to_owned(),
        ],
    );
    out.push_str("| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |\n");
    for category in CATEGORY_ORDER {
        let label = format!(
            "{}（{}）",
            category_label_zh(category),
            category_slug(category)
        );
        let weight = format_number(category_weight(category));
        if !meta.included_categories.contains(&category) {
            let cells = vec![
                label,
                "未纳入".to_owned(),
                weight,
                "—".to_owned(),
                "—".to_owned(),
                "—".to_owned(),
                "—".to_owned(),
                "—".to_owned(),
                "—".to_owned(),
                "—".to_owned(),
                "—".to_owned(),
                "—".to_owned(),
            ];
            push_table_row(&mut out, &cells);
            continue;
        }
        let Some(entry) = health.category(category) else {
            continue;
        };
        let score = entry
            .score
            .map(|value| format!("{value:.1}"))
            .unwrap_or_else(|| "暂无".to_owned());
        let coverage = entry
            .coverage_percent
            .map(|value| format!("{value:.1}%"))
            .unwrap_or_else(|| "暂无".to_owned());
        let cells = vec![
            label,
            "已纳入".to_owned(),
            weight,
            score,
            coverage,
            entry.counts.passed.to_string(),
            entry.counts.warning.to_string(),
            entry.counts.failed.to_string(),
            entry.counts.not_found.to_string(),
            entry.counts.skipped.to_string(),
            entry.counts.unknown.to_string(),
        ];
        push_table_row(&mut out, &cells);
    }

    for category in CATEGORY_ORDER {
        push_category_section(
            &mut out,
            category,
            &meta.included_categories,
            results,
            mcp_report,
        );
    }

    out.push_str("\n## Issues（问题与建议）\n\n");
    if issues.is_empty() {
        out.push_str("未发现或未记录待处理问题。\n");
    } else {
        out.push_str(&format!(
            "共 {} 条问题，按检查结果顺序列出：\n\n",
            issues.len()
        ));
        for (index, issue) in issues.iter().enumerate() {
            out.push_str(&format!(
                "{}. [{}（{}）] {}（{}）\n",
                index + 1,
                severity_label_zh(issue.severity),
                severity_slug(issue.severity),
                md_text_or_none(&issue.title),
                md_text_or_none(&issue.code)
            ));
            out.push_str(&format!(
                "   - 来源：{} / {} / {}\n",
                md_text_or_none(&issue.result_name),
                md_text_or_none(&issue.result_id),
                category_label_zh(issue.category)
            ));
            out.push_str(&format!("   - 消息：{}\n", md_text_or_none(&issue.message)));
            out.push_str(&format!(
                "   - 建议：{}\n",
                recommendation_text(issue.recommendation.as_ref())
            ));
        }
    }

    out.push_str("\n## Privacy（隐私与脱敏）\n\n");
    out.push_str("- 自动脱敏：已启用（固定开启）；所有已建模字符串字段在渲染或序列化前逐字段清理，敏感值统一替换为固定占位符 [REDACTED]，不保留原值或长度。\n");
    out.push_str(&format!(
        "- 本次生成共对 {} 个字符串字段执行了脱敏替换。\n",
        redacted_fields
    ));
    out.push_str("- 报告不包含 MCP 原始命令行参数（args）或环境变量值（env values）；MCP 诊断仅做静态检查，不启动服务器、不执行配置中的命令，也不代表已完成协议握手。\n");
    out.push_str("- 报告不输出原始环境变量值或凭据文件内容，不包含遥测或上传信息；预览、复制与导出使用同一份脱敏结果。\n");
    out.push_str("- 健康度仅代表配置完整性，不代表电脑安全性、性能或软件兼容性。\n");
    out
}

fn push_category_section(
    out: &mut String,
    category: DiagnosticCategory,
    included: &[DiagnosticCategory],
    results: &[DiagnosticResult],
    mcp_report: Option<&McpDiagnosticReport>,
) {
    out.push_str(&format!("\n## {}\n\n", category_heading(category)));
    if !included.contains(&category) {
        out.push_str(&format!(
            "本次报告未纳入 {}（{}）分类；该分类的结果、问题与评分权重均不计入本报告，也不视为失败。\n",
            category_label_zh(category),
            category_slug(category)
        ));
        return;
    }
    let mut found = false;
    for result in results.iter().filter(|result| result.category == category) {
        found = true;
        push_result_markdown(out, result);
    }
    if !found {
        out.push_str(&format!(
            "未检测：所选范围内没有 {}（{}）分类的诊断结果。\n",
            category_label_zh(category),
            category_slug(category)
        ));
    }
    if category == DiagnosticCategory::Mcp {
        match mcp_report {
            Some(report) => push_mcp_report_markdown(out, report),
            None => out.push_str("\nMCP 明细报告：未提供（仅展示聚合检查结果）。\n"),
        }
    }
}

fn push_result_markdown(out: &mut String, result: &DiagnosticResult) {
    out.push_str(&format!(
        "\n### {} — {}（{}）\n\n",
        md_text_or_none(&result.name),
        status_label_zh(result.status),
        status_slug(result.status)
    ));
    out.push_str(&format!("- 检查 ID：{}\n", md_text_or_none(&result.id)));
    out.push_str(&format!(
        "- 状态：{}（{}）\n",
        status_label_zh(result.status),
        status_slug(result.status)
    ));
    out.push_str(&format!(
        "- 分类 / 分组：{}（{}） / {}（{}）\n",
        category_label_zh(result.category),
        category_slug(result.category),
        group_slug(result.group),
        group_label_zh(result.group)
    ));
    out.push_str(&format!("- 权重：{}\n", weight_description(result)));
    out.push_str(&format!("- 摘要：{}\n", md_text_or_none(&result.summary)));
    if let Some(details) = md_optional(&result.details) {
        out.push_str(&format!("- 详情：{details}\n"));
    }
    if let Some(version) = md_optional(&result.detected_version) {
        out.push_str(&format!("- 检测到版本：{version}\n"));
    }
    if let Some(path) = md_optional(&result.executable_path) {
        out.push_str(&format!("- 可执行路径：{path}\n"));
    }
    out.push_str(&format!(
        "- 检查方式：{}\n",
        md_text_or_none(&result.check_method)
    ));
    out.push_str(&format!(
        "- 说明：{}\n",
        md_text_or_none(&result.explanation)
    ));
    if let Some(url) = md_optional(&result.official_url) {
        out.push_str(&format!("- 官方链接：{url}\n"));
    }
    out.push_str(&format!(
        "- 检测时间：{}\n",
        md_text_or_none(&result.checked_at)
    ));
    if !result.metadata.is_empty() {
        out.push_str("- 元数据：\n");
        for (key, value) in &result.metadata {
            out.push_str(&format!(
                "  - {}：{}\n",
                md_text_or_none(key),
                md_text_or_none(value)
            ));
        }
    }
    if !result.issues.is_empty() {
        out.push_str("- 该检查记录的问题：\n");
        for issue in &result.issues {
            out.push_str(&format!(
                "  - [{}（{}）] {}（{}）：{}；建议：{}\n",
                severity_label_zh(issue.severity),
                severity_slug(issue.severity),
                md_text_or_none(&issue.title),
                md_text_or_none(&issue.code),
                md_text_or_none(&issue.message),
                recommendation_text(issue.recommendation.as_ref())
            ));
        }
    }
    if !result.faq.is_empty() {
        out.push_str("- 常见问题：\n");
        for entry in &result.faq {
            out.push_str(&format!(
                "  - 问：{}\n    - 答：{}\n",
                md_text_or_none(&entry.question),
                md_text_or_none(&entry.answer)
            ));
        }
    }
}

fn push_mcp_check_markdown(out: &mut String, check: &McpCheck, indent: &str) {
    let mut line = format!(
        "{indent}- [{}（{}）] {}（{}）：{}",
        mcp_outcome_label_zh(check.outcome),
        mcp_outcome_slug(check.outcome),
        md_text_or_none(&check.title),
        check.kind.code(),
        md_text_or_none(&check.explanation)
    );
    if let Some(recommendation) = md_optional(&check.recommendation) {
        line.push_str(&format!("；建议：{recommendation}"));
    }
    line.push('\n');
    out.push_str(&line);
}

fn push_mcp_report_markdown(out: &mut String, report: &McpDiagnosticReport) {
    out.push_str("\n#### MCP 静态检查明细\n\n");
    out.push_str(&format!(
        "- 配置文件：{}\n",
        md_text_or_none(&report.config_path)
    ));
    out.push_str(&format!(
        "- 分析时间：{}\n",
        md_text_or_none(&report.analyzed_at)
    ));
    out.push_str(&format!(
        "- 明细状态：{}（{}）\n",
        mcp_outcome_label_zh(report.status),
        mcp_outcome_slug(report.status)
    ));
    out.push_str(&format!("- 摘要：{}\n", md_text_or_none(&report.summary)));
    out.push_str(&format!(
        "- 说明：{}\n",
        md_text_or_none(&report.explanation)
    ));
    out.push_str(&format!(
        "- 静态边界：{}\n",
        md_text_or_none(&report.static_notice)
    ));
    if !report.file_checks.is_empty() {
        out.push_str("- 文件级检查：\n");
        for check in &report.file_checks {
            push_mcp_check_markdown(out, check, "  ");
        }
    }
    if report.servers.is_empty() {
        out.push_str("\n- 服务器：未记录服务器条目。\n");
    } else {
        out.push_str(&format!("\n- 服务器（{} 个）：\n", report.servers.len()));
        for server in &report.servers {
            out.push_str(&format!("  - 服务器：{}\n", md_text_or_none(&server.name)));
            out.push_str(&format!(
                "    - 命令：{}\n",
                server
                    .command
                    .as_deref()
                    .map(md_text_or_none)
                    .unwrap_or_else(|| "（无）".to_owned())
            ));
            out.push_str(&format!(
                "    - 参数数量：{}（不记录参数原文）\n",
                server.argument_count
            ));
            let environment_names = if server.environment_variable_names.is_empty() {
                "无".to_owned()
            } else {
                server
                    .environment_variable_names
                    .iter()
                    .map(|name| md_text_or_none(name))
                    .collect::<Vec<_>>()
                    .join("、")
            };
            out.push_str(&format!(
                "    - 环境变量名（仅名称，不含值）：{environment_names}\n"
            ));
            let environment_references = if server.environment_references.is_empty() {
                "无".to_owned()
            } else {
                server
                    .environment_references
                    .iter()
                    .map(|reference| {
                        format!(
                            "{}（{}）",
                            md_text_or_none(&reference.name),
                            if reference.defined {
                                "已定义"
                            } else {
                                "未定义"
                            }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("、")
            };
            out.push_str(&format!(
                "    - 环境变量引用（仅名称与存在性）：{environment_references}\n"
            ));
            if let Some(path) = md_optional(&server.resolved_command_path) {
                out.push_str(&format!("    - 解析到的命令路径：{path}\n"));
            }
            if let Some(directory) = md_optional(&server.working_directory) {
                out.push_str(&format!("    - 工作目录：{directory}\n"));
            }
            out.push_str(&format!(
                "    - 状态：{}（{}）\n",
                mcp_outcome_label_zh(server.status),
                mcp_outcome_slug(server.status)
            ));
            out.push_str(&format!(
                "    - 摘要：{}\n",
                md_text_or_none(&server.summary)
            ));
            if !server.checks.is_empty() {
                out.push_str("    - 检查项：\n");
                for check in &server.checks {
                    push_mcp_check_markdown(out, check, "      ");
                }
            }
        }
    }
    if !report.faq.is_empty() {
        out.push_str("\n- MCP 常见问题：\n");
        for entry in &report.faq {
            out.push_str(&format!(
                "  - 问：{}\n    - 答：{}\n",
                md_text_or_none(&entry.question),
                md_text_or_none(&entry.answer)
            ));
        }
    }
}

#[derive(Serialize)]
struct JsonSnapshotRef<'a> {
    id: &'a str,
    completed_at: &'a str,
    scope: &'a str,
}

#[derive(Serialize)]
struct JsonPrivacy {
    redacted: bool,
    placeholder: &'static str,
    redacted_field_count: usize,
    includes_raw_command_args: bool,
    includes_raw_environment_values: bool,
    includes_telemetry: bool,
    statement: &'static str,
}

#[derive(Serialize)]
struct JsonReport<'a> {
    schema_version: &'static str,
    product: &'static str,
    version: &'static str,
    generated_at: &'a str,
    scope: ReportScope,
    scope_label_zh: &'static str,
    included_categories: &'a [DiagnosticCategory],
    snapshot: JsonSnapshotRef<'a>,
    health: &'a HealthScore,
    results: &'a [DiagnosticResult],
    issues: &'a [ReportIssue],
    mcp_report: Option<&'a McpDiagnosticReport>,
    privacy: JsonPrivacy,
}

fn render_json(
    meta: &ReportMeta,
    health: &HealthScore,
    results: &[DiagnosticResult],
    issues: &[ReportIssue],
    mcp_report: Option<&McpDiagnosticReport>,
    redacted_fields: usize,
) -> Result<String, ReportError> {
    let report = JsonReport {
        schema_version: REPORT_SCHEMA_VERSION,
        product: REPORT_PRODUCT,
        version: REPORT_PRODUCT_VERSION,
        generated_at: &meta.generated_at,
        scope: meta.scope,
        scope_label_zh: meta.scope.label_zh(),
        included_categories: &meta.included_categories,
        snapshot: JsonSnapshotRef {
            id: &meta.snapshot_id,
            completed_at: &meta.snapshot_completed_at,
            scope: &meta.snapshot_scope,
        },
        health,
        results,
        issues,
        mcp_report,
        privacy: JsonPrivacy {
            redacted: true,
            placeholder: REDACTED,
            redacted_field_count: redacted_fields,
            includes_raw_command_args: false,
            includes_raw_environment_values: false,
            includes_telemetry: false,
            statement: PRIVACY_STATEMENT_ZH,
        },
    };
    let mut content = serde_json::to_string_pretty(&report)
        .map_err(|error| ReportError::Serialization(error.to_string()))?;
    content.push('\n');
    Ok(content)
}

fn build_filename(
    scope: ReportScope,
    included: &[DiagnosticCategory],
    generated_at: &str,
    format: ReportFormat,
) -> String {
    let scope_part = match scope {
        ReportScope::Custom => {
            let parts: Vec<&str> = included
                .iter()
                .map(|category| category_filename_slug(*category))
                .collect();
            if parts.is_empty() {
                "custom".to_owned()
            } else {
                format!("custom-{}", parts.join("-"))
            }
        }
        other => other.slug().replace('_', "-"),
    };
    let stamp = DateTime::parse_from_rfc3339(generated_at)
        .map(|parsed| {
            parsed
                .with_timezone(&Utc)
                .format("%Y%m%d-%H%M%SZ")
                .to_string()
        })
        .unwrap_or_else(|_| "unknown-time".to_owned());
    format!(
        "vibecheck-report-{scope_part}-{stamp}.{}",
        format.extension()
    )
}
