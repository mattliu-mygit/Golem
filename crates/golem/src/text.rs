//! Python's text rules where the plugin's output depends on them (`str.isspace`, `strip`,
//! `splitlines`), one-line details, and event texts with secrets redacted.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

/// Python's `str.isspace` for one character: Unicode White_Space plus the separators
/// U+001C through U+001F, which Python counts and Rust's `char::is_whitespace` does not.
pub fn py_isspace(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

pub fn py_strip(text: &str) -> &str {
    text.trim_matches(py_isspace)
}

/// Python's `str.splitlines()`: lines split at every line boundary Python knows, without them.
pub fn py_splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if matches!(
            c,
            '\n' | '\r'
                | '\u{0b}'
                | '\u{0c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        ) {
            lines.push(&text[start..index]);
            start = index + c.len_utf8();
            if c == '\r' && chars.peek().is_some_and(|(_, next)| *next == '\n') {
                chars.next();
                start += 1;
            }
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// `text` with its whitespace collapsed to single spaces, cut to `limit` characters with "…".
pub fn one_line(text: Option<&str>, limit: usize) -> Option<String> {
    let flat = text?
        .split(py_isspace)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if flat.is_empty() {
        return None;
    }
    if flat.chars().count() <= limit {
        return Some(flat);
    }
    let cut: String = flat.chars().take(limit - 1).collect();
    Some(format!("{}…", cut.trim_end_matches(py_isspace)))
}

static SECRET_ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(\b(?:[a-z0-9_.-]*(?:api[_-]?key|token|secret|password|authorization|credential)[a-z0-9_.-]*)\b\s*[:=]\s*)(?:\\?["']?)([^\s,}\]\\"']+)"#,
    )
    .unwrap()
});
static BEARER_SECRET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bbearer\s+[^\s,;}]+").unwrap());
static URL_CREDENTIALS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(https?://)[^/@\s]+:[^/@\s]+@").unwrap());

/// An event's text: whitespace collapsed, secrets redacted, cut to `limit` characters.
pub fn event_text(value: &Value, limit: usize) -> Result<String, String> {
    let Some(value) = value.as_str() else {
        return Err("event text must be a string".into());
    };
    let joined = value
        .split(py_isspace)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let redacted = SECRET_ASSIGNMENT.replace_all(&joined, "${1}[REDACTED]");
    let redacted = BEARER_SECRET.replace_all(&redacted, "Bearer [REDACTED]");
    let redacted = URL_CREDENTIALS.replace_all(&redacted, "${1}[REDACTED]@");
    if redacted.is_empty() {
        return Err("event text must be nonblank".into());
    }
    Ok(redacted.chars().take(limit).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_collapses_whitespace_and_cuts_with_an_ellipsis() {
        assert_eq!(
            one_line(Some("  a\n\tb \u{1f} c "), 100).as_deref(),
            Some("a b c")
        );
        assert_eq!(one_line(Some("   "), 100), None);
        assert_eq!(one_line(None, 100), None);
        assert_eq!(one_line(Some("abc def"), 5).as_deref(), Some("abc…"));
        assert_eq!(one_line(Some("éééééé"), 4).as_deref(), Some("ééé…"));
    }

    #[test]
    fn event_texts_are_collapsed_and_secrets_redacted() {
        let found = event_text(
            &serde_json::json!(
                "call  failed:\napi_key=sk-123, Bearer abc.def https://u:p@host/x token: \"zz\""
            ),
            500,
        )
        .unwrap();
        assert_eq!(
            found,
            "call failed: api_key=[REDACTED], Bearer [REDACTED] https://[REDACTED]@host/x token: [REDACTED]\""
        );
    }
}
