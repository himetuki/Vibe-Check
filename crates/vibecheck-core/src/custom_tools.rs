//! Domain contracts for user-defined coding tools and confirmed probes.
//!
//! A definition contains only the five fields the user explicitly supplies or
//! that VibeCheck generates. It has no credential, environment, or raw output
//! fields. Adding or loading a definition never resolves or executes a command.

use std::fmt;

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Maximum number of Unicode scalar values accepted for a custom tool name.
pub const MAX_CUSTOM_TOOL_NAME_CHARS: usize = 80;
/// Maximum number of Unicode scalar values accepted for a command or path.
pub const MAX_CUSTOM_TOOL_COMMAND_CHARS: usize = 1_024;
/// Maximum number of Unicode scalar values accepted for version arguments.
pub const MAX_CUSTOM_TOOL_VERSION_ARGUMENTS_CHARS: usize = 2_048;

/// One user-defined coding tool persisted locally by VibeCheck.
///
/// `id` is a canonical lowercase UUID v4 and `created_at` is an RFC 3339 UTC
/// timestamp. `version_arguments` is the user's independent-argv expression;
/// it is parsed only by the diagnostics layer after explicit confirmation and
/// is never treated as a shell script.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct CustomToolDefinition {
    pub id: String,
    pub name: String,
    pub command: String,
    pub version_arguments: String,
    pub created_at: String,
}

/// Fields in a custom tool definition, used to make validation errors clear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomToolField {
    Name,
    Command,
    VersionArguments,
}

impl fmt::Display for CustomToolField {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Name => "名称",
            Self::Command => "命令",
            Self::VersionArguments => "版本参数",
        })
    }
}

/// Reason a custom tool definition failed domain validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CustomToolValidationError {
    EmptyField {
        field: CustomToolField,
    },
    TooLong {
        field: CustomToolField,
        actual: usize,
        max: usize,
    },
    ForbiddenCharacter {
        field: CustomToolField,
        codepoint: u32,
    },
    InvalidId,
    InvalidCreatedAt,
}

impl fmt::Display for CustomToolValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyField { field } => {
                write!(formatter, "自定义工具{field}不能为空或仅包含空白。")
            }
            Self::TooLong { field, actual, max } => write!(
                formatter,
                "自定义工具{field}过长（{actual} 个字符，最多允许 {max} 个）。"
            ),
            Self::ForbiddenCharacter { field, codepoint } => write!(
                formatter,
                "自定义工具{field}包含不允许的控制字符或行分隔符（U+{codepoint:04X}）。"
            ),
            Self::InvalidId => formatter.write_str("自定义工具标识不是规范的 UUID v4。"),
            Self::InvalidCreatedAt => {
                formatter.write_str("自定义工具创建时间不是有效的 RFC 3339 UTC 时间。")
            }
        }
    }
}

impl std::error::Error for CustomToolValidationError {}

impl CustomToolDefinition {
    /// Creates a validated definition with a fresh UUID v4 and current UTC time.
    ///
    /// Leading and trailing whitespace is removed from the name and command.
    /// `version_arguments` is preserved verbatim so the confirmation preview
    /// shows exactly what the user entered. Invalid input returns an error and
    /// never touches the filesystem or starts a process.
    pub fn new(
        name: impl Into<String>,
        command: impl Into<String>,
        version_arguments: impl Into<String>,
    ) -> Result<Self, CustomToolValidationError> {
        let name = name.into();
        let command = command.into();
        // Check the raw input before trimming so a trailing CR/LF/tab is
        // rejected rather than silently normalized away.
        validate_forbidden_characters(CustomToolField::Name, &name)?;
        validate_forbidden_characters(CustomToolField::Command, &command)?;
        let definition = Self {
            id: Uuid::new_v4().to_string(),
            name: name.trim().to_owned(),
            command: command.trim().to_owned(),
            version_arguments: version_arguments.into(),
            created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        };
        definition.validate()?;
        Ok(definition)
    }

    /// Validates identity, timestamp, text lengths, and forbidden characters.
    ///
    /// This is called by constructors, storage load/save, and confirmation so a
    /// hand-edited or otherwise invalid definition cannot enter a probe.
    pub fn validate(&self) -> Result<(), CustomToolValidationError> {
        let parsed_id =
            Uuid::parse_str(&self.id).map_err(|_| CustomToolValidationError::InvalidId)?;
        if parsed_id.get_version_num() != 4 || parsed_id.hyphenated().to_string() != self.id {
            return Err(CustomToolValidationError::InvalidId);
        }

        validate_text(
            CustomToolField::Name,
            &self.name,
            MAX_CUSTOM_TOOL_NAME_CHARS,
        )?;
        validate_text(
            CustomToolField::Command,
            &self.command,
            MAX_CUSTOM_TOOL_COMMAND_CHARS,
        )?;
        validate_forbidden_characters(CustomToolField::VersionArguments, &self.version_arguments)?;
        let argument_chars = self.version_arguments.chars().count();
        if argument_chars > MAX_CUSTOM_TOOL_VERSION_ARGUMENTS_CHARS {
            return Err(CustomToolValidationError::TooLong {
                field: CustomToolField::VersionArguments,
                actual: argument_chars,
                max: MAX_CUSTOM_TOOL_VERSION_ARGUMENTS_CHARS,
            });
        }

        let created_at = DateTime::parse_from_rfc3339(&self.created_at)
            .map_err(|_| CustomToolValidationError::InvalidCreatedAt)?;
        if created_at.offset().local_minus_utc() != 0 {
            return Err(CustomToolValidationError::InvalidCreatedAt);
        }
        Ok(())
    }
}

fn is_forbidden_character(character: char) -> bool {
    character.is_control() || matches!(character, '\u{2028}' | '\u{2029}')
}

fn validate_forbidden_characters(
    field: CustomToolField,
    value: &str,
) -> Result<(), CustomToolValidationError> {
    if let Some(character) = value
        .chars()
        .find(|character| is_forbidden_character(*character))
    {
        return Err(CustomToolValidationError::ForbiddenCharacter {
            field,
            codepoint: character as u32,
        });
    }
    Ok(())
}

fn validate_text(
    field: CustomToolField,
    value: &str,
    max: usize,
) -> Result<(), CustomToolValidationError> {
    validate_forbidden_characters(field, value)?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(CustomToolValidationError::EmptyField { field });
    }
    let actual = trimmed.chars().count();
    if actual > max {
        return Err(CustomToolValidationError::TooLong { field, actual, max });
    }
    Ok(())
}

/// Capability proving that the caller explicitly confirmed one definition.
///
/// The definition is snapshotted when the user confirms it. Fields are private
/// and the type deliberately implements neither `Serialize`, `Deserialize`,
/// `Default`, nor `Clone`: external code can create a value only by calling
/// [`Self::confirm`] with a complete validated definition. The probe service
/// accepts this capability instead of a path or raw command. This is an API
/// misuse guard, not an authentication mechanism; UI code must call `confirm`
/// only from the user's per-check confirmation action.
#[derive(Debug)]
pub struct ConfirmedCustomToolProbe {
    definition: CustomToolDefinition,
}

impl ConfirmedCustomToolProbe {
    /// Validates and snapshots a definition for one explicitly confirmed probe.
    pub fn confirm(definition: &CustomToolDefinition) -> Result<Self, CustomToolValidationError> {
        definition.validate()?;
        Ok(Self {
            definition: definition.clone(),
        })
    }

    /// Returns the exact definition snapshot the user confirmed.
    pub fn definition(&self) -> &CustomToolDefinition {
        &self.definition
    }
}

/// Outcome of the static, pre-execution plan shown in the confirmation layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomToolPlanStatus {
    /// The command resolved to an existing file and the arguments are valid.
    Ready,
    /// Static resolution found no existing executable file.
    NotFound,
    /// Version arguments could not be parsed; no resolution or launch occurred.
    InvalidArguments,
    /// The injected resolver panicked; no launch occurred.
    LookupFailed,
}

/// Static executable lookup result and fully separated argv for a confirmed tool.
///
/// Creating a plan never starts a process. Both the resolved path and each argv
/// element are provided so the UI can display exactly what a confirmed probe
/// will use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CustomToolProbePlan {
    pub definition_id: String,
    pub name: String,
    pub command: String,
    pub arguments: Vec<String>,
    /// Existing executable path for [`CustomToolPlanStatus::Ready`]; absent otherwise.
    pub executable_path: Option<String>,
    pub status: CustomToolPlanStatus,
    pub message: String,
}

impl CustomToolProbePlan {
    /// True only when a static path was found and the argv expression parsed.
    pub fn is_ready(&self) -> bool {
        self.status == CustomToolPlanStatus::Ready && self.executable_path.is_some()
    }
}
