//! Conservative extraction of one dotted numeric version token from output.
//!
//! The parser returns only the small version token and its stream name. It
//! never exposes, copies, or stores the surrounding stdout/stderr lines, which
//! may contain unrelated diagnostics or sensitive values.

const MAX_VERSION_TOKEN_CHARS: usize = 80;
const MAX_SCANNED_LINES: usize = 16;

/// Stream from which a version token was parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomToolVersionSource {
    Stdout,
    Stderr,
}

impl CustomToolVersionSource {
    /// Stable metadata label for this source.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        }
    }
}

/// Sanitized version finding: no raw output is retained.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedCustomToolVersion {
    pub version: String,
    pub source: CustomToolVersionSource,
}

/// Parses stdout first, falling back to stderr only when stdout has no match.
///
/// Recognized tokens are ASCII and start (after an optional lowercase `v`)
/// with at least two dot-separated numeric components, followed by an optional
/// prerelease/build suffix. Plain numbers, arbitrary words, URLs, and error
/// phrases are rejected.
pub fn parse_custom_tool_version(stdout: &str, stderr: &str) -> Option<ParsedCustomToolVersion> {
    parse_stream(stdout, CustomToolVersionSource::Stdout)
        .or_else(|| parse_stream(stderr, CustomToolVersionSource::Stderr))
}

fn parse_stream(text: &str, source: CustomToolVersionSource) -> Option<ParsedCustomToolVersion> {
    let without_bom = text.strip_prefix('\u{feff}').unwrap_or(text);
    for line in without_bom
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(MAX_SCANNED_LINES)
    {
        for raw_token in line.split_whitespace() {
            let token = raw_token.trim_matches(|character: char| {
                matches!(
                    character,
                    '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | ':' | '"' | '\'' | '.'
                )
            });
            if let Some(version) = recognized_version_token(token) {
                return Some(ParsedCustomToolVersion {
                    version: version.to_owned(),
                    source,
                });
            }
        }
    }
    None
}

fn recognized_version_token(token: &str) -> Option<&str> {
    if token.is_empty()
        || token.len() > MAX_VERSION_TOKEN_CHARS
        || !token.is_ascii()
        || token.contains(|character: char| {
            !(character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '+' | '_'))
        })
    {
        return None;
    }

    let bytes = token.as_bytes();
    let mut index = 0;
    if bytes.first() == Some(&b'v') {
        index = 1;
    }
    let mut numeric_groups = 0usize;
    loop {
        let digits_start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == digits_start {
            return None;
        }
        numeric_groups += 1;
        if index + 1 < bytes.len() && bytes[index] == b'.' && bytes[index + 1].is_ascii_digit() {
            index += 1;
            continue;
        }
        break;
    }
    if numeric_groups < 2 {
        return None;
    }
    if index < bytes.len()
        && !(bytes[index].is_ascii_alphanumeric() || matches!(bytes[index], b'-' | b'+' | b'_'))
    {
        return None;
    }
    Some(token)
}
