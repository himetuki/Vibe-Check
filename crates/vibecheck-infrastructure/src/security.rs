//! Pure, deterministic secret redaction shared by logs and reports.
//!
//! [`Redactor::redact`] never reads environment variables, files, or any other
//! external state. It replaces recognized credentials and sensitive-key values
//! with the fixed placeholder [`REDACTED`]; the original value and its length
//! are never retained. The transformation is idempotent: redacting an already
//! redacted string returns the same text.
//!
//! Recognized forms:
//!
//! * PEM private-key blocks (closed or truncated at end of input).
//! * URL user information (`scheme://user:password@host`) — the whole userinfo
//!   is replaced, so neither username nor password survives.
//! * Three-segment JWTs beginning with the standard `eyJ` header.
//! * OpenAI-style `sk-...` tokens (including `sk-svcacct-` / `sk-ant-` forms).
//! * GitHub `ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`, and `github_pat_` tokens.
//! * AWS access-key identifiers (`AKIA...` and the other standard prefixes).
//! * Standalone `Bearer <token>` and `Basic <base64>` credentials.
//! * Sensitive keys (`password`, `passwd`, `pwd`, `secret`, `token`, `api_key`,
//!   `apikey`, `authorization`, `cookie`, plus common prefixed/suffixed variants
//!   such as `access_token`, `client_secret`, `x-api-key`, `set-cookie`) in
//!   quoted JSON/YAML-like strings, unquoted scalars, HTTP header lines,
//!   `key=value` pairs, query strings, and `key: value` lines.
//!
//! Redaction is intentionally conservative: it is better to replace a harmless
//! token-shaped word than to leak a real credential. Version numbers, dates,
//! ordinary file paths, and keys that merely contain a sensitive word as part
//! of a longer non-sensitive name (for example `password_policy`) are kept.
//! Regular expressions cannot parse arbitrary nested JSON; reports therefore
//! redact each modeled string field first and serialize with `serde_json`
//! afterwards, which keeps the produced JSON structurally valid.

use std::sync::{Arc, OnceLock};

use regex::{Captures, Regex};

/// Fixed replacement for every redacted value.
pub const REDACTED: &str = "[REDACTED]";

/// Shared, cheaply cloneable redactor with precompiled rules.
#[derive(Clone, Debug)]
pub struct Redactor {
    rules: Arc<Rules>,
}

impl Default for Redactor {
    fn default() -> Self {
        Self::new()
    }
}

impl Redactor {
    /// Creates a redactor backed by the process-wide compiled rule set.
    pub fn new() -> Self {
        Self {
            rules: Arc::clone(shared_rules()),
        }
    }

    /// Returns a redacted copy of `input` with the fixed [`REDACTED`] placeholder.
    ///
    /// The method is total over all UTF-8 strings, performs no I/O, and is
    /// idempotent (`redact(redact(x)) == redact(x)`).
    pub fn redact(&self, input: &str) -> String {
        if input.is_empty() {
            return String::new();
        }
        let rules = &self.rules;
        let mut text = rules.pem_block.replace_all(input, REDACTED).into_owned();
        text = rules.pem_unclosed.replace_all(&text, REDACTED).into_owned();
        text = rules
            .url_userinfo
            .replace_all(&text, |caps: &Captures<'_>| {
                format!("{}[REDACTED]@", &caps[1])
            })
            .into_owned();
        text = rules.jwt.replace_all(&text, REDACTED).into_owned();
        text = rules
            .openai_sk
            .replace_all(&text, |caps: &Captures<'_>| {
                format!("{}[REDACTED]", &caps[1])
            })
            .into_owned();
        text = rules
            .github_token
            .replace_all(&text, |caps: &Captures<'_>| {
                format!("{}[REDACTED]", &caps[1])
            })
            .into_owned();
        text = rules
            .aws_access_key
            .replace_all(&text, |caps: &Captures<'_>| {
                format!("{}[REDACTED]", &caps[1])
            })
            .into_owned();
        text = rules
            .bearer
            .replace_all(&text, |caps: &Captures<'_>| {
                format!("{}{}[REDACTED]", &caps[1], &caps[2])
            })
            .into_owned();
        text = rules
            .basic
            .replace_all(&text, |caps: &Captures<'_>| {
                if looks_like_basic_credential(&caps[3]) {
                    format!("{}{}[REDACTED]", &caps[1], &caps[2])
                } else {
                    caps[0].to_string()
                }
            })
            .into_owned();
        text = rules
            .json_double_string
            .replace_all(&text, |caps: &Captures<'_>| {
                let key = &caps[1];
                if is_sensitive_key(key) {
                    format!("\"{key}\"{}\"[REDACTED]\"", &caps[2])
                } else {
                    caps[0].to_string()
                }
            })
            .into_owned();
        text = rules
            .json_scalar
            .replace_all(&text, |caps: &Captures<'_>| {
                let key = &caps[1];
                if is_sensitive_key(key) && !is_redacted_literal(&caps[3]) {
                    format!("\"{key}\"{}\"[REDACTED]\"", &caps[2])
                } else {
                    caps[0].to_string()
                }
            })
            .into_owned();
        text = rules
            .json_single_string
            .replace_all(&text, |caps: &Captures<'_>| {
                let key = &caps[1];
                if is_sensitive_key(key) {
                    format!("'{key}'{}'[REDACTED]'", &caps[2])
                } else {
                    caps[0].to_string()
                }
            })
            .into_owned();
        text = rules
            .header_rest_of_line
            .replace_all(&text, |caps: &Captures<'_>| {
                let key = &caps[2];
                if is_sensitive_header_key(key) && !is_redacted_literal(&caps[4]) {
                    format!("{}{}{}[REDACTED]{}", &caps[1], &caps[2], &caps[3], &caps[5])
                } else {
                    caps[0].to_string()
                }
            })
            .into_owned();
        text = rules
            .sensitive_line
            .replace_all(&text, |caps: &Captures<'_>| {
                let key = &caps[2];
                if is_sensitive_key(key) && !is_redacted_literal(&caps[4]) {
                    format!("{}{}{}[REDACTED]{}", &caps[1], &caps[2], &caps[3], &caps[5])
                } else {
                    caps[0].to_string()
                }
            })
            .into_owned();
        text = rules
            .inline_key_value
            .replace_all(&text, |caps: &Captures<'_>| {
                let key = &caps[3];
                if is_sensitive_key(key) && !is_redacted_literal(&caps[5]) {
                    format!("{}{}{}{}[REDACTED]", &caps[1], &caps[2], &caps[3], &caps[4])
                } else {
                    caps[0].to_string()
                }
            })
            .into_owned();
        text
    }

    /// Convenience wrapper for optional strings; `None` stays `None`.
    pub fn redact_option(&self, input: Option<&str>) -> Option<String> {
        input.map(|value| self.redact(value))
    }
}

/// Redacts `input` using the shared default [`Redactor`].
pub fn redact(input: &str) -> String {
    Redactor::new().redact(input)
}

fn shared_rules() -> &'static Arc<Rules> {
    static RULES: OnceLock<Arc<Rules>> = OnceLock::new();
    RULES.get_or_init(|| Arc::new(Rules::compile()))
}

#[derive(Debug)]
struct Rules {
    pem_block: Regex,
    pem_unclosed: Regex,
    url_userinfo: Regex,
    jwt: Regex,
    openai_sk: Regex,
    github_token: Regex,
    aws_access_key: Regex,
    bearer: Regex,
    basic: Regex,
    json_double_string: Regex,
    json_scalar: Regex,
    json_single_string: Regex,
    header_rest_of_line: Regex,
    sensitive_line: Regex,
    inline_key_value: Regex,
}

fn compile(pattern: &str) -> Regex {
    Regex::new(pattern).expect("static redaction pattern must compile")
}

impl Rules {
    fn compile() -> Self {
        Self {
            pem_block: compile(
                r"(?is)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*?-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----",
            ),
            pem_unclosed: compile(r"(?is)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*"),
            url_userinfo: compile(r"(?i)([a-z][a-z0-9+.-]*://)([^\s/?#]+)@"),
            jwt: compile(r"\b(eyJ[A-Za-z0-9_-]{3,}\.[A-Za-z0-9_-]{3,}\.[A-Za-z0-9_-]+)"),
            openai_sk: compile(r"(^|[^A-Za-z0-9])(sk-[A-Za-z0-9_-]{4,})"),
            github_token: compile(
                r"(^|[^A-Za-z0-9])((?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9_]{6,}|github_pat_[A-Za-z0-9_]{6,})",
            ),
            aws_access_key: compile(
                r"(^|[^A-Za-z0-9])((?:AKIA|ASIA|AGPA|AIDA|AROA|AIPA|ANPA|ANVA|APKA)[A-Za-z0-9]{8,})",
            ),
            bearer: compile(r"(?i)\b(bearer)([ \t]+)([A-Za-z0-9._~+/=-]{6,})"),
            basic: compile(r"(?i)\b(basic)([ \t]+)([A-Za-z0-9._~+/=-]{6,})"),
            json_double_string: compile(
                r#"(?i)"([A-Za-z0-9_.-]+)"([ \t]*:[ \t]*)"((?:\\.|[^"\\])*)""#,
            ),
            json_scalar: compile(
                r#"(?i)"([A-Za-z0-9_.-]+)"([ \t]*:[ \t]*)(-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?|true|false|null)\b"#,
            ),
            json_single_string: compile(
                r"(?i)'([A-Za-z0-9_.-]+)'([ \t]*:[ \t]*)'((?:\\.|[^'\\])*)'",
            ),
            header_rest_of_line: compile(
                r"(?im)(^|[^A-Za-z0-9_-])([A-Za-z0-9_-]+)([ \t]*:[ \t]*)([^\r\n]+?)(\r?)$",
            ),
            sensitive_line: compile(
                r#"(?im)^([ \t]*["']?)([A-Za-z0-9_.-]+)(["']?[ \t]*:[ \t]*)([^\r\n]+?)(\r?)$"#,
            ),
            inline_key_value: compile(
                r#"(?i)(^|[^A-Za-z0-9_-])(["']?)([A-Za-z0-9_.-]*(?:password|passwd|pwd|passphrase|secret[_-]?key|secret|token|api[_-]?key|apikey|authorization|cookie|credentials?|private[_-]?key|access[_-]?key(?:[_-]?id)?|session[_-]?(?:id|key)))(["']?[ \t]*[=:][ \t]*)((?:(?:bearer|basic|digest|negotiate|token)[ \t]+)?(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|[^\s&;,'"\[\]{}<>]+))"#,
            ),
        }
    }
}

fn compact_key(key: &str) -> String {
    key.trim()
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .map(|character| character.to_ascii_lowercase())
        .collect()
}

/// Sensitive key names, matched as a whole compact key or a compact suffix so
/// variants such as `db_password`, `client_secret`, `access_token`,
/// `x-api-key`, and `aws_secret_access_key` are covered without matching
/// unrelated words such as `tokenizer`, `secretary`, or `password_policy`.
pub(crate) fn is_sensitive_key(key: &str) -> bool {
    const SUFFIXES: &[&str] = &[
        "password",
        "passwd",
        "pwd",
        "passphrase",
        "secret",
        "secretkey",
        "token",
        "apikey",
        "authorization",
        "cookie",
        "credential",
        "credentials",
        "privatekey",
        "accesskey",
        "accesskeyid",
        "sessionid",
        "sessionkey",
    ];
    let compact = compact_key(key);
    !compact.is_empty()
        && SUFFIXES
            .iter()
            .any(|suffix| compact == *suffix || compact.ends_with(suffix))
}

/// Header-like names whose value extends to the end of the line (so cookies
/// with `;`-separated pairs and `Authorization: Scheme token` are fully
/// replaced even in the middle of a line).
fn is_sensitive_header_key(key: &str) -> bool {
    const SUFFIXES: &[&str] = &[
        "authorization",
        "cookie",
        "apikey",
        "authtoken",
        "accesstoken",
        "refreshtoken",
    ];
    let compact = compact_key(key);
    !compact.is_empty() && SUFFIXES.iter().any(|suffix| compact.ends_with(suffix))
}

fn is_redacted_literal(value: &str) -> bool {
    let trimmed = value.trim().trim_end_matches([',', ';']).trim();
    trimmed == REDACTED || trimmed == "\"[REDACTED]\"" || trimmed == "'[REDACTED]'"
}

fn looks_like_basic_credential(value: &str) -> bool {
    if value.chars().any(|character| {
        character.is_ascii_digit() || matches!(character, '=' | '+' | '/' | '_' | '-' | '.')
    }) {
        return true;
    }
    let upper = value.chars().filter(char::is_ascii_uppercase).count();
    let lower = value.chars().filter(char::is_ascii_lowercase).count();
    (upper >= 2 && lower >= 1) || value.len() >= 24
}
