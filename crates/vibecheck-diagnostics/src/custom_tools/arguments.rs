//! Independent argv tokenizer for custom tool version arguments.
//!
//! Only double quotes group whitespace. Single quotes, `|`, `&`, `;`, `<`, `>`,
//! `%VAR%`, `$()`, and every other shell metacharacter are ordinary literal
//! characters. Nothing is expanded, substituted, or handed to a shell.
//!
//! Escape rules are deliberately small and Windows-friendly:
//! - `\\` produces one backslash and `\"` produces a literal double quote,
//!   both inside and outside double quotes.
//! - Outside quotes, backslash followed by whitespace makes that whitespace
//!   part of the current argument.
//! - Every other backslash is preserved together with the following text, so
//!   Windows paths such as `C:\Tools\new.exe` are not reinterpreted as control
//!   escapes.
//! - `""` is an explicit empty argument, and adjacent quoted/unquoted pieces
//!   concatenate into one argument.

use std::fmt;

use vibecheck_core::MAX_CUSTOM_TOOL_VERSION_ARGUMENTS_CHARS;

/// Why a version-arguments expression could not be tokenized.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomToolArgumentsErrorKind {
    TooLong { max: usize },
    ForbiddenCharacter { codepoint: u32 },
    UnterminatedDoubleQuote,
}

/// Structured tokenizer error with a one-based character position when known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CustomToolArgumentsError {
    pub kind: CustomToolArgumentsErrorKind,
    pub position: Option<usize>,
}

impl CustomToolArgumentsError {
    fn new(kind: CustomToolArgumentsErrorKind, position: Option<usize>) -> Self {
        Self { kind, position }
    }
}

impl fmt::Display for CustomToolArgumentsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            CustomToolArgumentsErrorKind::TooLong { max } => {
                write!(formatter, "版本参数过长（最多允许 {max} 个字符）。")
            }
            CustomToolArgumentsErrorKind::ForbiddenCharacter { codepoint } => {
                write!(
                    formatter,
                    "版本参数包含不允许的控制字符或行分隔符（U+{codepoint:04X}）。"
                )?;
                if let Some(position) = self.position {
                    write!(formatter, "位置：第 {position} 个字符。")?;
                }
                Ok(())
            }
            CustomToolArgumentsErrorKind::UnterminatedDoubleQuote => {
                if let Some(position) = self.position {
                    write!(formatter, "双引号未闭合（起始于第 {position} 个字符）。")
                } else {
                    formatter.write_str("双引号未闭合。")
                }
            }
        }
    }
}

impl std::error::Error for CustomToolArgumentsError {}

fn is_forbidden(character: char) -> bool {
    character.is_control() || matches!(character, '\u{2028}' | '\u{2029}')
}

/// Parses a version-arguments expression into literal, independent argv items.
///
/// An empty or whitespace-only expression produces an empty argument list. A
/// parsing error rejects the whole expression; no partial argv is returned.
pub fn tokenize_version_arguments(
    expression: &str,
) -> Result<Vec<String>, CustomToolArgumentsError> {
    if expression
        .chars()
        .take(MAX_CUSTOM_TOOL_VERSION_ARGUMENTS_CHARS + 1)
        .count()
        > MAX_CUSTOM_TOOL_VERSION_ARGUMENTS_CHARS
    {
        return Err(CustomToolArgumentsError::new(
            CustomToolArgumentsErrorKind::TooLong {
                max: MAX_CUSTOM_TOOL_VERSION_ARGUMENTS_CHARS,
            },
            None,
        ));
    }

    let characters: Vec<char> = expression.chars().collect();
    let mut arguments = Vec::new();
    let mut current = String::new();
    let mut token_started = false;
    let mut opening_quote: Option<usize> = None;
    let mut index = 0;

    while index < characters.len() {
        let character = characters[index];
        if is_forbidden(character) {
            return Err(CustomToolArgumentsError::new(
                CustomToolArgumentsErrorKind::ForbiddenCharacter {
                    codepoint: character as u32,
                },
                Some(index + 1),
            ));
        }

        if opening_quote.is_some() {
            match character {
                '"' => {
                    opening_quote = None;
                    index += 1;
                }
                '\\' => {
                    if let Some(next) = characters.get(index + 1).copied() {
                        if is_forbidden(next) {
                            return Err(CustomToolArgumentsError::new(
                                CustomToolArgumentsErrorKind::ForbiddenCharacter {
                                    codepoint: next as u32,
                                },
                                Some(index + 2),
                            ));
                        }
                        if matches!(next, '"' | '\\') {
                            current.push(next);
                            index += 2;
                        } else {
                            current.push('\\');
                            index += 1;
                        }
                    } else {
                        current.push('\\');
                        index += 1;
                    }
                }
                other => {
                    current.push(other);
                    index += 1;
                }
            }
            continue;
        }

        match character {
            '"' => {
                token_started = true;
                opening_quote = Some(index);
                index += 1;
            }
            '\\' => {
                token_started = true;
                if let Some(next) = characters.get(index + 1).copied() {
                    if is_forbidden(next) {
                        return Err(CustomToolArgumentsError::new(
                            CustomToolArgumentsErrorKind::ForbiddenCharacter {
                                codepoint: next as u32,
                            },
                            Some(index + 2),
                        ));
                    }
                    if matches!(next, '"' | '\\') || next.is_whitespace() {
                        current.push(next);
                        index += 2;
                    } else {
                        current.push('\\');
                        index += 1;
                    }
                } else {
                    current.push('\\');
                    index += 1;
                }
            }
            other if other.is_whitespace() => {
                if token_started {
                    arguments.push(std::mem::take(&mut current));
                    token_started = false;
                }
                index += 1;
            }
            other => {
                current.push(other);
                token_started = true;
                index += 1;
            }
        }
    }

    if let Some(position) = opening_quote {
        return Err(CustomToolArgumentsError::new(
            CustomToolArgumentsErrorKind::UnterminatedDoubleQuote,
            Some(position + 1),
        ));
    }
    if token_started {
        arguments.push(current);
    }
    Ok(arguments)
}
