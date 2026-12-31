//! Transparent, deterministic weighted health scoring (architecture §4 and §5.6).
//!
//! The score is an internal configuration-completeness indicator, never a
//! security, performance, or compatibility rating. Only results passed to the
//! calculator take part in the computation:
//!
//! * Fixed category weights: System 10, Environment 35, CodingTools 30, Mcp 25.
//! * Item weights come from each [`DiagnosticResult::weight`]. Optional items,
//!   non-positive weights, and non-finite weights never affect score or coverage.
//! * `Passed` earns full credit, `Warning` earns `warning_credit.clamp(0, 1)`
//!   (NaN falls back to the contractual default `0.5`), `Failed` and `NotFound`
//!   earn zero. `Skipped` and `Unknown` are not evaluated: they never reduce a
//!   category score, but they remain in the required-weight coverage denominator.
//! * A category with no evaluated required weight is left out of the total-score
//!   denominator. The total is rounded to the nearest integer with `f64::round`
//!   (half away from zero) and clamped to `0..=100`.
//! * Coverage is the evaluated required item weight divided by all required item
//!   weight registered in the supplied results, times 100. With no registered
//!   required weight it is `0.0` (never `NaN`).
//! * An empty input, all-optional input, or an input without any evaluable item
//!   yields `score: None`; no division by zero takes place.
//!
//! Status and issue counts describe every result supplied to the calculator,
//! including optional and zero-weight items. Only score and coverage exclude
//! those items.

use serde::{Deserialize, Serialize};

use crate::model::{DiagnosticCategory, DiagnosticResult, DiagnosticStatus, IssueSeverity};
use crate::snapshot::DiagnosticSnapshot;

/// Fixed category weight for System.
pub const CATEGORY_WEIGHT_SYSTEM: f64 = 10.0;
/// Fixed category weight for Environment.
pub const CATEGORY_WEIGHT_ENVIRONMENT: f64 = 35.0;
/// Fixed category weight for CodingTools.
pub const CATEGORY_WEIGHT_CODING_TOOLS: f64 = 30.0;
/// Fixed category weight for Mcp.
pub const CATEGORY_WEIGHT_MCP: f64 = 25.0;
/// Contractual default credit for a warning when `warning_credit` is NaN.
pub const DEFAULT_WARNING_CREDIT: f64 = 0.5;

/// Canonical category order used for stable output and summation.
pub const CATEGORY_ORDER: [DiagnosticCategory; 4] = [
    DiagnosticCategory::System,
    DiagnosticCategory::Environment,
    DiagnosticCategory::CodingTools,
    DiagnosticCategory::Mcp,
];

/// Returns the fixed category weight, independent of which items are present.
pub const fn category_weight(category: DiagnosticCategory) -> f64 {
    match category {
        DiagnosticCategory::System => CATEGORY_WEIGHT_SYSTEM,
        DiagnosticCategory::Environment => CATEGORY_WEIGHT_ENVIRONMENT,
        DiagnosticCategory::CodingTools => CATEGORY_WEIGHT_CODING_TOOLS,
        DiagnosticCategory::Mcp => CATEGORY_WEIGHT_MCP,
    }
}

/// Returns the effective score credit for one status.
///
/// `Some(1.0)` is full credit, `Some(0.0)` is zero credit for an assessed item,
/// and `None` means the item is not evaluated (`Skipped` / `Unknown`).
pub fn status_credit(status: DiagnosticStatus, warning_credit: f64) -> Option<f64> {
    match status {
        DiagnosticStatus::Passed => Some(1.0),
        DiagnosticStatus::Warning => Some(if warning_credit.is_nan() {
            DEFAULT_WARNING_CREDIT
        } else {
            warning_credit.clamp(0.0, 1.0)
        }),
        DiagnosticStatus::Failed | DiagnosticStatus::NotFound => Some(0.0),
        DiagnosticStatus::Skipped | DiagnosticStatus::Unknown => None,
    }
}

/// Number of diagnostic results in each status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusCounts {
    pub passed: usize,
    pub warning: usize,
    pub failed: usize,
    pub not_found: usize,
    pub skipped: usize,
    pub unknown: usize,
}

impl StatusCounts {
    /// Total number of counted results across all six statuses.
    pub fn total(&self) -> usize {
        self.passed + self.warning + self.failed + self.not_found + self.skipped + self.unknown
    }

    /// Count for one status.
    pub fn get(&self, status: DiagnosticStatus) -> usize {
        match status {
            DiagnosticStatus::Passed => self.passed,
            DiagnosticStatus::Warning => self.warning,
            DiagnosticStatus::Failed => self.failed,
            DiagnosticStatus::NotFound => self.not_found,
            DiagnosticStatus::Skipped => self.skipped,
            DiagnosticStatus::Unknown => self.unknown,
        }
    }

    fn record(&mut self, status: DiagnosticStatus) {
        match status {
            DiagnosticStatus::Passed => self.passed += 1,
            DiagnosticStatus::Warning => self.warning += 1,
            DiagnosticStatus::Failed => self.failed += 1,
            DiagnosticStatus::NotFound => self.not_found += 1,
            DiagnosticStatus::Skipped => self.skipped += 1,
            DiagnosticStatus::Unknown => self.unknown += 1,
        }
    }
}

/// Number of issues recorded at each severity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueSeverityCounts {
    pub info: usize,
    pub low: usize,
    pub medium: usize,
    pub high: usize,
    pub critical: usize,
}

impl IssueSeverityCounts {
    /// Total number of issues across all severities.
    pub fn total(&self) -> usize {
        self.info + self.low + self.medium + self.high + self.critical
    }

    /// Count for one severity.
    pub fn get(&self, severity: IssueSeverity) -> usize {
        match severity {
            IssueSeverity::Info => self.info,
            IssueSeverity::Low => self.low,
            IssueSeverity::Medium => self.medium,
            IssueSeverity::High => self.high,
            IssueSeverity::Critical => self.critical,
        }
    }

    fn record(&mut self, severity: IssueSeverity) {
        match severity {
            IssueSeverity::Info => self.info += 1,
            IssueSeverity::Low => self.low += 1,
            IssueSeverity::Medium => self.medium += 1,
            IssueSeverity::High => self.high += 1,
            IssueSeverity::Critical => self.critical += 1,
        }
    }
}

/// Transparent scoring breakdown for one fixed category.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CategoryScore {
    /// Fixed category weight (10, 35, 30, or 25).
    pub weight: f64,
    /// Category identifier.
    pub category: DiagnosticCategory,
    /// Normalized category score in `0.0..=100.0`, or `None` when the category
    /// has no evaluated required item and therefore does not enter the total.
    pub score: Option<f64>,
    /// Contribution to the total numerator: `score / 100 * weight`.
    /// Zero when the category is not evaluable.
    pub weighted_points: f64,
    /// Share of this category's registered required weight that was evaluated,
    /// or `None` when the category has no registered required weight.
    pub coverage_percent: Option<f64>,
    /// Sum of `weight * credit` for evaluated required items.
    pub earned_weight: f64,
    /// Sum of item weights for evaluated required items (`Passed`, `Warning`,
    /// `Failed`, `NotFound`).
    pub evaluated_weight: f64,
    /// Sum of item weights for every required positive-weight item registered in
    /// this category, including skipped and unknown items.
    pub total_weight: f64,
    /// Status counts for all supplied results in this category.
    pub counts: StatusCounts,
    /// Issue counts by severity for all supplied results in this category.
    pub issues_by_severity: IssueSeverityCounts,
}

impl CategoryScore {
    /// Whether the category has at least one evaluated required item.
    pub fn is_evaluable(&self) -> bool {
        self.score.is_some()
    }
}

/// Complete health score and its supporting counts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HealthScore {
    /// Rounded total score in `0..=100`, or `None` when no category is evaluable.
    pub score: Option<u8>,
    /// Unrounded weighted percentage in `0.0..=100.0`, matching [`Self::score`]
    /// before `round()`. `None` exactly when [`Self::score`] is `None`.
    pub score_percent: Option<f64>,
    /// Evaluated required weight divided by all registered required weight,
    /// times 100. `0.0` when there is no registered required weight.
    pub coverage_percent: f64,
    /// Sum of evaluated required item weight.
    pub evaluated_weight: f64,
    /// Sum of all registered required item weight (including skipped/unknown).
    pub total_required_weight: f64,
    /// Per-category breakdown in canonical order (all four categories).
    pub categories: Vec<CategoryScore>,
    /// Status counts across all supplied results.
    pub counts: StatusCounts,
    /// Issue counts by severity across all supplied results.
    pub issues_by_severity: IssueSeverityCounts,
}

impl HealthScore {
    /// Returns the breakdown for one category, if present.
    pub fn category(&self, category: DiagnosticCategory) -> Option<&CategoryScore> {
        self.categories
            .iter()
            .find(|entry| entry.category == category)
    }

    /// Status count for one status across all supplied results.
    pub fn status_count(&self, status: DiagnosticStatus) -> usize {
        self.counts.get(status)
    }

    /// Issue count for one severity across all supplied results.
    pub fn issue_count(&self, severity: IssueSeverity) -> usize {
        self.issues_by_severity.get(severity)
    }

    /// Whether any required item could be evaluated (i.e. a score exists).
    pub fn is_evaluable(&self) -> bool {
        self.score.is_some()
    }
}

impl Default for HealthScore {
    fn default() -> Self {
        HealthScoreCalculator::new().calculate(&[])
    }
}

/// The single implementation of the VibeCheck scoring algorithm.
///
/// The calculator is a zero-sized, `Copy` value; UI, reports, and history
/// projections should all call it instead of reimplementing any formula.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HealthScoreCalculator;

#[derive(Default)]
struct CategoryAccumulator {
    earned_weight: f64,
    evaluated_weight: f64,
    total_weight: f64,
    counts: StatusCounts,
    issues_by_severity: IssueSeverityCounts,
}

fn category_index(category: DiagnosticCategory) -> usize {
    match category {
        DiagnosticCategory::System => 0,
        DiagnosticCategory::Environment => 1,
        DiagnosticCategory::CodingTools => 2,
        DiagnosticCategory::Mcp => 3,
    }
}

fn finite_or_zero(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

impl HealthScoreCalculator {
    /// Creates a calculator.
    pub const fn new() -> Self {
        Self
    }

    /// Scores the supplied results.
    ///
    /// Only results in this slice are considered; callers that want a scoped
    /// report must filter first and then call this method on the filtered set.
    pub fn calculate(&self, results: &[DiagnosticResult]) -> HealthScore {
        let mut accumulators: [CategoryAccumulator; 4] =
            std::array::from_fn(|_| CategoryAccumulator::default());
        let mut overall_counts = StatusCounts::default();
        let mut overall_issues = IssueSeverityCounts::default();

        for result in results {
            let accumulator = &mut accumulators[category_index(result.category)];
            accumulator.counts.record(result.status);
            overall_counts.record(result.status);
            for issue in &result.issues {
                accumulator.issues_by_severity.record(issue.severity);
                overall_issues.record(issue.severity);
            }

            if result.is_optional || !result.weight.is_finite() || result.weight <= 0.0 {
                continue;
            }
            accumulator.total_weight += result.weight;

            let Some(credit) = status_credit(result.status, result.warning_credit) else {
                continue;
            };
            accumulator.evaluated_weight += result.weight;
            accumulator.earned_weight += result.weight * credit;
        }

        let mut categories = Vec::with_capacity(CATEGORY_ORDER.len());
        let mut evaluated_total = 0.0_f64;
        let mut required_total = 0.0_f64;
        let mut active_category_weight = 0.0_f64;
        let mut weighted_points_total = 0.0_f64;

        for (index, category) in CATEGORY_ORDER.into_iter().enumerate() {
            let accumulator = &accumulators[index];
            let fixed_weight = category_weight(category);
            let safe_evaluated = finite_or_zero(accumulator.evaluated_weight);
            let safe_earned = finite_or_zero(accumulator.earned_weight);
            let safe_total = finite_or_zero(accumulator.total_weight);

            let mut category_score = None;
            let mut weighted_points = 0.0_f64;
            if safe_evaluated > 0.0 && safe_total.is_finite() {
                let ratio = (safe_earned / safe_evaluated).clamp(0.0, 1.0);
                let normalized = ratio * 100.0;
                let points = ratio * fixed_weight;
                if normalized.is_finite() && points.is_finite() {
                    category_score = Some(normalized);
                    weighted_points = points;
                    active_category_weight += fixed_weight;
                    weighted_points_total += points;
                }
            }

            let coverage_percent = if safe_total > 0.0 {
                Some(((safe_evaluated / safe_total) * 100.0).clamp(0.0, 100.0))
            } else {
                None
            };

            evaluated_total += safe_evaluated;
            required_total += safe_total;
            categories.push(CategoryScore {
                weight: fixed_weight,
                category,
                score: category_score,
                weighted_points,
                coverage_percent,
                earned_weight: safe_earned,
                evaluated_weight: safe_evaluated,
                total_weight: safe_total,
                counts: accumulator.counts,
                issues_by_severity: accumulator.issues_by_severity,
            });
        }

        let (score, score_percent) = if active_category_weight > 0.0
            && active_category_weight.is_finite()
            && weighted_points_total.is_finite()
        {
            let percent =
                (weighted_points_total / active_category_weight * 100.0).clamp(0.0, 100.0);
            if percent.is_finite() {
                (Some(percent.round() as u8), Some(percent))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        let coverage_percent =
            if required_total > 0.0 && required_total.is_finite() && evaluated_total.is_finite() {
                ((evaluated_total / required_total) * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };

        HealthScore {
            score,
            score_percent,
            coverage_percent,
            evaluated_weight: finite_or_zero(evaluated_total),
            total_required_weight: finite_or_zero(required_total),
            categories,
            counts: overall_counts,
            issues_by_severity: overall_issues,
        }
    }

    /// Scores the results of a snapshot. `mcp_report` details never affect the
    /// score; only the modeled `DiagnosticResult` entries do.
    pub fn calculate_snapshot(&self, snapshot: &DiagnosticSnapshot) -> HealthScore {
        self.calculate(&snapshot.results)
    }
}

/// Convenience function equivalent to `HealthScoreCalculator::new().calculate(results)`.
pub fn calculate_health_score(results: &[DiagnosticResult]) -> HealthScore {
    HealthScoreCalculator::new().calculate(results)
}

/// Convenience function equivalent to `HealthScoreCalculator::new().calculate_snapshot(snapshot)`.
pub fn calculate_snapshot_health(snapshot: &DiagnosticSnapshot) -> HealthScore {
    HealthScoreCalculator::new().calculate_snapshot(snapshot)
}
