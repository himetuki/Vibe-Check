//! Pure report request and document models shared by infrastructure, UI, and
//! history. Rendering and redaction live in `vibecheck-infrastructure::reports`.

use serde::{Deserialize, Serialize};

use crate::model::DiagnosticCategory;
use crate::scoring::CATEGORY_ORDER;

/// Product name printed in generated reports.
pub const REPORT_PRODUCT: &str = "VibeCheck";
/// Product version printed in generated reports.
pub const REPORT_PRODUCT_VERSION: &str = "1.2.0";
/// Stable JSON report schema version.
pub const REPORT_SCHEMA_VERSION: &str = "1.0";

const FULL_CATEGORIES: [DiagnosticCategory; 4] = CATEGORY_ORDER;
const BASIC_CATEGORIES: [DiagnosticCategory; 2] =
    [DiagnosticCategory::System, DiagnosticCategory::Environment];
const CODING_TOOL_CATEGORIES: [DiagnosticCategory; 1] = [DiagnosticCategory::CodingTools];
const MCP_CATEGORIES: [DiagnosticCategory; 1] = [DiagnosticCategory::Mcp];

/// The five report scopes selectable by the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportScope {
    /// All four categories: System, Environment, CodingTools, and Mcp.
    Full,
    /// System and Environment only.
    BasicEnvironment,
    /// Coding tools only.
    CodingTools,
    /// MCP static diagnostics only.
    McpConfiguration,
    /// A non-empty subset of the four categories supplied in the request.
    Custom,
}

impl ReportScope {
    /// All scopes in display order.
    pub const ALL: [Self; 5] = [
        Self::Full,
        Self::BasicEnvironment,
        Self::CodingTools,
        Self::McpConfiguration,
        Self::Custom,
    ];

    /// Simplified-Chinese display label.
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Full => "完整报告",
            Self::BasicEnvironment => "基础环境报告",
            Self::CodingTools => "Coding 工具报告",
            Self::McpConfiguration => "MCP 配置报告",
            Self::Custom => "自定义报告",
        }
    }

    /// Stable machine-readable scope identifier used in JSON and filenames.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::BasicEnvironment => "basic_environment",
            Self::CodingTools => "coding_tools",
            Self::McpConfiguration => "mcp_configuration",
            Self::Custom => "custom",
        }
    }

    /// Categories selected by a fixed scope. `Custom` returns `None` because
    /// its categories come from the request.
    pub const fn fixed_categories(self) -> Option<&'static [DiagnosticCategory]> {
        match self {
            Self::Full => Some(&FULL_CATEGORIES),
            Self::BasicEnvironment => Some(&BASIC_CATEGORIES),
            Self::CodingTools => Some(&CODING_TOOL_CATEGORIES),
            Self::McpConfiguration => Some(&MCP_CATEGORIES),
            Self::Custom => None,
        }
    }

    /// Resolves a scope to its included categories in canonical order
    /// (`System`, `Environment`, `CodingTools`, `Mcp`).
    ///
    /// For `Custom`, only the supplied subset is accepted, duplicates are
    /// removed, and order is canonicalized. An empty selection returns an
    /// empty vector here; the infrastructure generator rejects it with a clear
    /// validation error. For fixed scopes the `custom` argument is ignored.
    pub fn included_categories(self, custom: &[DiagnosticCategory]) -> Vec<DiagnosticCategory> {
        match self.fixed_categories() {
            Some(fixed) => fixed.to_vec(),
            None => CATEGORY_ORDER
                .into_iter()
                .filter(|category| custom.contains(category))
                .collect(),
        }
    }
}

/// Output format of a report document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportFormat {
    /// Human-readable Chinese Markdown.
    Markdown,
    /// Pretty-printed UTF-8 JSON with a stable schema.
    Json,
}

impl ReportFormat {
    /// File extension without the leading dot.
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Json => "json",
        }
    }

    /// Simplified-Chinese display label.
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Markdown => "Markdown",
            Self::Json => "JSON",
        }
    }
}

/// User selection passed to `ReportGenerator::generate`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportRequest {
    /// Report scope.
    pub scope: ReportScope,
    /// Output format.
    pub format: ReportFormat,
    /// Category subset used only when `scope == ReportScope::Custom`.
    /// Duplicates are removed and the order is canonicalized. Ignored for
    /// fixed scopes.
    #[serde(default)]
    pub custom_categories: Vec<DiagnosticCategory>,
}

impl ReportRequest {
    /// Creates a request for a fixed scope.
    pub fn new(scope: ReportScope, format: ReportFormat) -> Self {
        Self {
            scope,
            format,
            custom_categories: Vec::new(),
        }
    }

    /// Creates a custom-scope request from a category selection.
    pub fn custom(
        format: ReportFormat,
        categories: impl IntoIterator<Item = DiagnosticCategory>,
    ) -> Self {
        Self {
            scope: ReportScope::Custom,
            format,
            custom_categories: categories.into_iter().collect(),
        }
    }

    /// Replaces the custom category selection.
    pub fn with_custom_categories(
        mut self,
        categories: impl IntoIterator<Item = DiagnosticCategory>,
    ) -> Self {
        self.custom_categories = categories.into_iter().collect();
        self
    }

    /// Resolves the included categories for this request in canonical order.
    /// May be empty only for `Custom` (which the generator rejects).
    pub fn resolved_categories(&self) -> Vec<DiagnosticCategory> {
        self.scope.included_categories(&self.custom_categories)
    }
}

/// Complete, redacted report returned by the generator. Preview, copy, and
/// export must all use the same value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReportDocument {
    /// Final UTF-8 content (Markdown text or pretty JSON).
    pub content: String,
    /// Requested output format.
    pub format: ReportFormat,
    /// Requested scope.
    pub scope: ReportScope,
    /// Safe extension without the leading dot: `md` or `json`.
    pub extension: String,
    /// Safe filename containing scope and UTC timestamp; no path separators.
    pub suggested_filename: String,
    /// Always `true`; the generator never emits an unredacted report.
    pub redacted: bool,
    /// Report generation timestamp (RFC 3339, UTC by default).
    pub generated_at: String,
    /// Categories actually included after scope resolution, in canonical order.
    pub included_categories: Vec<DiagnosticCategory>,
    /// Number of individual string fields changed by the redactor.
    pub redacted_field_count: usize,
}
