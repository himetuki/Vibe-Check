//! Conservative parsers for the fixed read-only coding-tool version probes.
//!
//! Recognised inputs are limited to each tool's documented/typical version
//! banner or a bare dotted version line (optionally with a parenthetical
//! annotation such as Claude Code's `(Claude Code)`). Unrelated warning lines
//! that merely contain numbers are never accepted. Only the parsed token is
//! returned; raw command output is discarded.

use super::catalog::CodingCliTool;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VersionSource {
    Stdout,
    Stderr,
}

impl VersionSource {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ParsedVersion {
    pub(crate) version: String,
    pub(crate) source: VersionSource,
}

/// Parses stdout first, then falls back to stderr.
///
/// The stderr fallback accommodates launchers that emit a warning on stdout
/// while the actual tool prints its banner on stderr. The primary stdout
/// banner always wins when both streams contain a version.
pub(crate) fn parse_version(
    tool: CodingCliTool,
    stdout: &str,
    stderr: &str,
) -> Option<ParsedVersion> {
    parse_version_for_labels(labels(tool), stdout, stderr, false)
}

/// Parses the conservative version banner used by the optional extended
/// Coding Agent checkers. Only a leading dotted version or an explicitly
/// known product label followed by a version token is accepted.
pub(crate) fn parse_extended_version(
    labels: &[&str],
    stdout: &str,
    stderr: &str,
) -> Option<ParsedVersion> {
    parse_version_for_labels(labels, stdout, stderr, true)
}

fn parse_version_for_labels(
    labels: &[&str],
    stdout: &str,
    stderr: &str,
    extended: bool,
) -> Option<ParsedVersion> {
    parse_stream(labels, stdout, VersionSource::Stdout, extended)
        .or_else(|| parse_stream(labels, stderr, VersionSource::Stderr, extended))
}

fn parse_stream(
    labels: &[&str],
    text: &str,
    source: VersionSource,
    extended: bool,
) -> Option<ParsedVersion> {
    for line in trimmed_lines(text) {
        if let Some(version) = parse_line(labels, line, extended) {
            return Some(ParsedVersion {
                version: version.to_owned(),
                source,
            });
        }
    }
    None
}

fn trimmed_lines(text: &str) -> impl Iterator<Item = &str> {
    let without_bom = text.strip_prefix('\u{feff}').unwrap_or(text);
    without_bom
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
}

fn labels(tool: CodingCliTool) -> &'static [&'static str] {
    match tool {
        CodingCliTool::Codex => &["codex-cli", "openai codex cli", "openai codex", "codex"],
        CodingCliTool::ClaudeCode => &["claude code cli", "claude-code", "claude code", "claude"],
        CodingCliTool::GeminiCli => &[
            "gemini cli version",
            "gemini cli",
            "gemini version",
            "gemini",
        ],
        CodingCliTool::OpenCode => &[
            "opencode cli version",
            "opencode version",
            "opencode cli",
            "opencode",
        ],
    }
}

fn parse_line<'a>(labels: &[&str], line: &'a str, extended: bool) -> Option<&'a str> {
    if let Some(token) = leading_version_token(line)
        && allowed_trailing(tail_after_first_token(line))
    {
        return Some(token);
    }
    for &label in labels {
        let matched = strip_label_prefix(line, label).or_else(|| {
            if extended {
                strip_label_slash_prefix(line, label)
            } else {
                None
            }
        });
        let Some(mut rest) = matched else {
            continue;
        };
        if extended {
            // Common extended Agent banners include `name/1.2.3` and
            // `name version 1.2.3`; accept only those explicit separators.
            if let Some(after_slash) = rest.strip_prefix('/') {
                rest = after_slash.trim_start();
            }
            if let Some(after_word) = strip_version_word(rest) {
                rest = after_word;
            }
        }
        let rest = rest.trim_start();
        let Some((token, tail)) = split_first_token(rest) else {
            continue;
        };
        if is_version_token(token) && allowed_trailing(tail.trim()) {
            return Some(token);
        }
    }
    None
}

fn strip_label_slash_prefix<'a>(line: &'a str, label: &str) -> Option<&'a str> {
    let prefix = line.get(..label.len())?;
    if !prefix.eq_ignore_ascii_case(label) {
        return None;
    }
    line[label.len()..].strip_prefix('/')
}

fn strip_version_word(rest: &str) -> Option<&str> {
    let trimmed = rest.trim_start();
    let prefix = trimmed.get(..7)?;
    if !prefix.eq_ignore_ascii_case("version") {
        return None;
    }
    let tail = &trimmed[7..];
    tail.chars()
        .next()
        .filter(|character| character.is_whitespace())
        .map(|_| tail.trim_start())
}

fn strip_label_prefix<'a>(line: &'a str, label: &str) -> Option<&'a str> {
    let prefix = line.get(..label.len())?;
    if !prefix.eq_ignore_ascii_case(label) {
        return None;
    }
    let rest = &line[label.len()..];
    let first = rest.chars().next()?;
    first.is_whitespace().then_some(rest)
}

fn leading_version_token(line: &str) -> Option<&str> {
    let token = line.split_whitespace().next()?;
    is_version_token(token).then_some(token)
}

fn tail_after_first_token(line: &str) -> &str {
    let end = line.find(char::is_whitespace).unwrap_or(line.len());
    line[end..].trim()
}

fn split_first_token(text: &str) -> Option<(&str, &str)> {
    let mut pieces = text.splitn(2, char::is_whitespace);
    let token = pieces.next().filter(|token| !token.is_empty())?;
    Some((token, pieces.next().unwrap_or("")))
}

/// A version line may be bare, or carry one parenthetical annotation such as
/// `2.1.75 (Claude Code)`. Arbitrary trailing prose is rejected.
fn allowed_trailing(tail: &str) -> bool {
    tail.is_empty() || (tail.starts_with('(') && tail.ends_with(')') && tail.chars().count() >= 3)
}

/// Conservative dotted-version validator.
///
/// Accepts an optional single `v`/`V`, at least two dot-separated numeric
/// components, and an optional semver-like pre-release/build suffix. A token
/// containing arbitrary punctuation or a numeric substring of a sentence is
/// rejected.
pub(crate) fn is_version_token(token: &str) -> bool {
    if token.is_empty() || token.len() > 64 {
        return false;
    }
    let candidate = token
        .strip_prefix('v')
        .or_else(|| token.strip_prefix('V'))
        .unwrap_or(token);
    if candidate.is_empty() || !candidate.is_ascii() {
        return false;
    }
    let suffix_start = candidate.find(['-', '+']);
    let (core, suffix) = match suffix_start {
        Some(index) => (&candidate[..index], Some(&candidate[index + 1..])),
        None => (candidate, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() < 2
        || parts
            .iter()
            .any(|part| part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return false;
    }
    if let Some(suffix) = suffix
        && (suffix.is_empty()
            || !suffix
                .bytes()
                .next()
                .is_some_and(|byte| byte.is_ascii_alphanumeric())
            || !suffix
                .bytes()
                .last()
                .is_some_and(|byte| byte.is_ascii_alphanumeric())
            || !suffix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+'))
            || suffix.contains(".."))
    {
        return false;
    }
    true
}
