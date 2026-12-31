//! Locally persisted user settings and their read-only safety policies.
//!
//! Report redaction and network checks are product safety decisions, not user
//! preferences in VibeCheck 1.0. Their values are private fields with getters
//! and are ignored during deserialization, so neither a JSON file nor a caller
//! can disable redaction or enable network checks.

use std::fmt;

use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

/// The only supported UI language in VibeCheck 1.0.
pub const SETTINGS_LANGUAGE_ZH_CN: &str = "zh-CN";
/// Default number of stored diagnostic snapshots.
pub const DEFAULT_HISTORY_LIMIT: usize = 20;
/// Minimum accepted history retention/query limit.
pub const MIN_HISTORY_LIMIT: usize = 1;
/// Maximum accepted history retention/query limit.
pub const MAX_HISTORY_LIMIT: usize = 100;
/// Report redaction is always enabled and cannot be configured off.
pub const REPORT_AUTO_REDACTION_ALWAYS_ON: bool = true;
/// Network checks are not available in VibeCheck 1.0.
pub const ALLOW_NETWORK_CHECKS_LOCKED_OFF: bool = false;

/// Selected visual theme. Persisted as lowercase `"dark"` / `"light"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    /// Default dark theme.
    #[default]
    Dark,
    /// Light theme using the same semantic color tokens.
    Light,
}

impl ThemePreference {
    /// Stable lowercase representation used by the settings JSON document.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    /// Simplified-Chinese label suitable for settings controls.
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Dark => "深色",
            Self::Light => "浅色",
        }
    }
}

/// Reasons a settings value cannot be persisted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppSettingsValidationError {
    /// VibeCheck 1.0 supports only Simplified Chinese (`zh-CN`).
    UnsupportedLanguage {
        /// The rejected language tag.
        value: String,
    },
    /// History retention must stay within the single documented range.
    HistoryLimitOutOfRange {
        /// The rejected value.
        value: usize,
        /// Inclusive minimum.
        min: usize,
        /// Inclusive maximum.
        max: usize,
    },
}

impl fmt::Display for AppSettingsValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedLanguage { value } => write!(
                formatter,
                "不支持的软件语言“{value}”：VibeCheck 1.0 仅支持 {SETTINGS_LANGUAGE_ZH_CN}。"
            ),
            Self::HistoryLimitOutOfRange { value, min, max } => {
                write!(formatter, "历史记录数量 {value} 超出允许范围 {min}–{max}。")
            }
        }
    }
}

impl std::error::Error for AppSettingsValidationError {}

/// User preferences persisted in `settings.json`.
///
/// The editable fields are public for straightforward controller use. The two
/// policy fields are private and intentionally have no setters; callers read
/// them with [`Self::report_auto_redaction`] and
/// [`Self::allow_network_checks`]. Deserialization also ignores any supplied
/// values for those policy fields. There is deliberately no automatic-update
/// preference in VibeCheck 1.0.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AppSettings {
    /// UI language tag; VibeCheck 1.0 accepts only `"zh-CN"`.
    pub language: String,
    /// Dark or light visual theme.
    pub theme: ThemePreference,
    /// Whether a diagnostic run starts automatically when the app launches.
    pub auto_run_at_startup: bool,
    /// Whether completed diagnostic snapshots are persisted automatically.
    pub auto_save_history: bool,
    /// Number of diagnostic snapshots to retain, in `1..=100`.
    pub history_limit: usize,
    report_auto_redaction: bool,
    allow_network_checks: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            language: SETTINGS_LANGUAGE_ZH_CN.to_owned(),
            theme: ThemePreference::Dark,
            auto_run_at_startup: false,
            auto_save_history: true,
            history_limit: DEFAULT_HISTORY_LIMIT,
            report_auto_redaction: REPORT_AUTO_REDACTION_ALWAYS_ON,
            allow_network_checks: ALLOW_NETWORK_CHECKS_LOCKED_OFF,
        }
    }
}

impl AppSettings {
    /// Report redaction is always enabled in VibeCheck 1.0.
    ///
    /// This value is read-only: there is no setter and incoming JSON is
    /// ignored for this field.
    pub fn report_auto_redaction(&self) -> bool {
        self.report_auto_redaction
    }

    /// Network checks are locked off in VibeCheck 1.0.
    ///
    /// This value is read-only for compatibility with the settings view.
    pub fn allow_network_checks(&self) -> bool {
        self.allow_network_checks
    }

    /// Checks whether these settings may be persisted.
    ///
    /// The language must equal `"zh-CN"` and the history limit must be within
    /// `1..=100`. Theme values are validated by the enum itself.
    pub fn validate(&self) -> Result<(), AppSettingsValidationError> {
        if self.language != SETTINGS_LANGUAGE_ZH_CN {
            return Err(AppSettingsValidationError::UnsupportedLanguage {
                value: self.language.clone(),
            });
        }
        if !(MIN_HISTORY_LIMIT..=MAX_HISTORY_LIMIT).contains(&self.history_limit) {
            return Err(AppSettingsValidationError::HistoryLimitOutOfRange {
                value: self.history_limit,
                min: MIN_HISTORY_LIMIT,
                max: MAX_HISTORY_LIMIT,
            });
        }
        Ok(())
    }
}

struct AppSettingsVisitor;

impl<'de> Visitor<'de> for AppSettingsVisitor {
    type Value = AppSettings;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("VibeCheck 设置 JSON 对象")
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut language = SETTINGS_LANGUAGE_ZH_CN.to_owned();
        let mut theme = ThemePreference::Dark;
        let mut auto_run_at_startup = false;
        let mut auto_save_history = true;
        let mut history_limit = DEFAULT_HISTORY_LIMIT;

        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "language" => language = map.next_value()?,
                "theme" => theme = map.next_value()?,
                "auto_run_at_startup" => auto_run_at_startup = map.next_value()?,
                "auto_save_history" => auto_save_history = map.next_value()?,
                "history_limit" => history_limit = map.next_value()?,
                // Unknown fields, including removed autoupdate settings and
                // attempts to override read-only policy fields, are ignored
                // regardless of their JSON value type.
                _ => {
                    let _: IgnoredAny = map.next_value()?;
                }
            }
        }

        Ok(AppSettings {
            language,
            theme,
            auto_run_at_startup,
            auto_save_history,
            history_limit,
            // Deliberately ignore any incoming values for these two fields.
            report_auto_redaction: REPORT_AUTO_REDACTION_ALWAYS_ON,
            allow_network_checks: ALLOW_NETWORK_CHECKS_LOCKED_OFF,
        })
    }
}

impl<'de> Deserialize<'de> for AppSettings {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_map(AppSettingsVisitor)
    }
}
