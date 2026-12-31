//! Conservative parsers for the fixed read-only version probes.
//!
//! Each parser recognises only the documented output shape of its tool. A
//! numeric substring inside an unrelated warning or error message is never
//! accepted as a version. Raw output is deliberately discarded after parsing.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VersionParser {
    Git,
    Node,
    Npm,
    Pnpm,
    Python,
    Uv,
    Java,
    Adb,
    Docker,
    Wsl,
}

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
    /// ADB prints its protocol version first and the platform-tools revision
    /// on a following line. The revision is extra context, not the primary
    /// detected version.
    pub(crate) platform_tools_revision: Option<String>,
}

/// Parses stdout first, then stderr.
///
/// The stderr fallback is required for Java, which writes its version banner
/// to the standard error stream. Most other tools write the version to stdout
/// and may write unrelated warnings to stderr.
pub(crate) fn parse_version(
    parser: VersionParser,
    stdout: &str,
    stderr: &str,
) -> Option<ParsedVersion> {
    parse_stream(parser, stdout, VersionSource::Stdout)
        .or_else(|| parse_stream(parser, stderr, VersionSource::Stderr))
}

fn parse_stream(parser: VersionParser, text: &str, source: VersionSource) -> Option<ParsedVersion> {
    let (version, platform_tools_revision) = match parser {
        VersionParser::Git => (parse_git(text)?, None),
        VersionParser::Node => (parse_node(text)?, None),
        VersionParser::Npm | VersionParser::Pnpm => (parse_package_manager(text)?, None),
        VersionParser::Python => (parse_python(text)?, None),
        VersionParser::Uv => (parse_uv(text)?, None),
        VersionParser::Java => (parse_java(text)?, None),
        VersionParser::Adb => {
            let (version, revision) = parse_adb(text)?;
            (version, revision)
        }
        VersionParser::Docker => (parse_docker(text)?, None),
        VersionParser::Wsl => (parse_wsl(text)?, None),
    };
    Some(ParsedVersion {
        version,
        source,
        platform_tools_revision,
    })
}

fn trimmed_lines(text: &str) -> impl Iterator<Item = &str> {
    let without_bom = text.strip_prefix('\u{feff}').unwrap_or(text);
    without_bom
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
}

fn is_allowed_version_char(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '+' | '_')
}

/// Checks a conservative dotted-version token.
///
/// At least `numeric_parts` dot-separated components are required. All but the
/// last required component must be purely numeric; the last required component
/// may carry a suffix such as `0rc1` or `17+azure-2`. Extra components may
/// carry Git for Windows or prerelease-style suffixes such as `.windows.1`.
fn is_version_token(token: &str, numeric_parts: usize, allow_v_prefix: bool) -> bool {
    let candidate = if allow_v_prefix {
        token.strip_prefix('v').unwrap_or(token)
    } else {
        token
    };
    if !candidate
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_digit())
    {
        return false;
    }
    if !candidate.chars().all(is_allowed_version_char) {
        return false;
    }
    let parts: Vec<&str> = candidate.split('.').collect();
    if parts.len() < numeric_parts || parts.iter().any(|part| part.is_empty()) {
        return false;
    }
    for (index, part) in parts.iter().enumerate() {
        let position = index + 1;
        if position < numeric_parts {
            if !part.chars().all(|character| character.is_ascii_digit()) {
                return false;
            }
        } else if position == numeric_parts {
            if !part
                .chars()
                .next()
                .is_some_and(|character| character.is_ascii_digit())
            {
                return false;
            }
        } else if !part
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_alphanumeric())
        {
            return false;
        }
    }
    true
}

fn parse_git(text: &str) -> Option<String> {
    for line in trimmed_lines(text) {
        let Some(rest) = line.strip_prefix("git version ") else {
            continue;
        };
        let Some(token) = rest.split_whitespace().next() else {
            continue;
        };
        if is_version_token(token, 3, false) {
            return Some(token.to_owned());
        }
    }
    None
}

fn parse_node(text: &str) -> Option<String> {
    for line in trimmed_lines(text) {
        if is_version_token(line, 3, true) {
            return Some(line.to_owned());
        }
    }
    None
}

fn parse_package_manager(text: &str) -> Option<String> {
    // npm and pnpm print the bare version on a line. Warnings are on stderr
    // or are non-version lines and therefore cannot be mistaken for a version.
    for line in trimmed_lines(text) {
        if is_version_token(line, 3, false) {
            return Some(line.to_owned());
        }
    }
    None
}

fn parse_python(text: &str) -> Option<String> {
    for line in trimmed_lines(text) {
        let Some(rest) = line.strip_prefix("Python ") else {
            continue;
        };
        let Some(token) = rest.split_whitespace().next() else {
            continue;
        };
        if is_version_token(token, 2, false) {
            return Some(token.to_owned());
        }
    }
    None
}

fn parse_uv(text: &str) -> Option<String> {
    for line in trimmed_lines(text) {
        let Some(rest) = line.strip_prefix("uv ") else {
            continue;
        };
        let Some(token) = rest.split_whitespace().next() else {
            continue;
        };
        if is_version_token(token, 3, false) {
            return Some(token.to_owned());
        }
    }
    None
}

fn is_java_version_token(token: &str) -> bool {
    token
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_digit())
        && token.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '+' | '-')
        })
}

fn parse_java(text: &str) -> Option<String> {
    const BANNER_PREFIXES: [&str; 3] = [
        "java version \"",
        "openjdk version \"",
        "openjdk runtime version \"",
    ];
    for line in trimmed_lines(text) {
        let lower = line.to_ascii_lowercase();
        if !BANNER_PREFIXES
            .iter()
            .any(|prefix| lower.starts_with(prefix))
        {
            continue;
        }
        let Some(opening) = line.find('"') else {
            continue;
        };
        let after_opening = &line[opening + 1..];
        let Some(closing) = after_opening.find('"') else {
            continue;
        };
        let token = &after_opening[..closing];
        // Accepts modern banners ("21.0.2", "25-ea") and the legacy Java 8
        // format ('"1.8.0_402"'). The surrounding documented banner is what
        // prevents unrelated quoted strings from being accepted.
        if is_java_version_token(token) {
            return Some(token.to_owned());
        }
    }
    None
}

fn parse_adb(text: &str) -> Option<(String, Option<String>)> {
    let mut adb_version: Option<String> = None;
    let mut platform_tools_revision: Option<String> = None;
    for line in trimmed_lines(text) {
        if adb_version.is_none()
            && let Some(rest) = line.strip_prefix("Android Debug Bridge version ")
        {
            let token = rest.split_whitespace().next().unwrap_or_default();
            if is_version_token(token, 3, false) {
                adb_version = Some(token.to_owned());
                continue;
            }
        }
        if platform_tools_revision.is_none()
            && let Some(rest) = line.strip_prefix("Version ")
        {
            let token = rest.split_whitespace().next().unwrap_or_default();
            if is_version_token(token, 3, false) {
                platform_tools_revision = Some(token.to_owned());
            }
        }
    }
    adb_version.map(|version| (version, platform_tools_revision))
}

fn parse_docker(text: &str) -> Option<String> {
    for line in trimmed_lines(text) {
        let Some(rest) = line.strip_prefix("Docker version ") else {
            continue;
        };
        let token = rest
            .split(|character: char| character == ',' || character.is_whitespace())
            .next()
            .unwrap_or_default();
        if is_version_token(token, 3, false) {
            return Some(token.to_owned());
        }
    }
    None
}

fn is_wsl_version_token(token: &str) -> bool {
    is_version_token(token, 3, false)
        || token.strip_prefix("public-ip-").is_some_and(|suffix| {
            !suffix.is_empty()
                && suffix
                    .chars()
                    .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit())
        })
}

/// Some WSL builds emit UTF-16. The process runner decodes bytes as UTF-8
/// lossily, which leaves NUL characters for ASCII characters. Removing those
/// NULs recovers the ASCII version token. Localised labels may not be
/// readable, so the token is located structurally on the first non-empty line
/// instead of relying only on an English label.
fn parse_wsl(text: &str) -> Option<String> {
    let without_nuls: String = if text.contains('\0') {
        text.chars()
            .filter(|character| *character != '\0')
            .collect()
    } else {
        text.to_owned()
    };
    let cleaned = without_nuls
        .strip_prefix('\u{feff}')
        .unwrap_or(&without_nuls);
    let first_line = cleaned
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;

    let mut token = String::new();
    for character in first_line.chars().chain(std::iter::once(' ')) {
        if is_allowed_version_char(character) {
            token.push(character);
        } else if !token.is_empty() {
            if is_wsl_version_token(&token) {
                return Some(token);
            }
            token.clear();
        }
    }
    None
}
