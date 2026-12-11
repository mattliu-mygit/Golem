//! Python's `re` and `str` behavior where the CLI judge's answer parsing depends on it.
//!
//! Patterns are written as Python wrote them and translated (`pattern`): `\s` and `\S` add the
//! separators U+001C..U+001F that Python's `str.isspace` counts, and `\w` becomes letters,
//! numbers, and `_`, Python's `str.isalnum() or "_"`.

use serde_json::Value;

/// Python's `str.isspace` for one character.
pub fn isspace(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Python's `str.strip()`.
pub fn strip(text: &str) -> &str {
    text.trim_matches(isspace)
}

/// Python's `str.split()`.
pub fn split(text: &str) -> Vec<&str> {
    text.split(isspace).filter(|w| !w.is_empty()).collect()
}

/// A Python pattern in Rust's syntax, as the module comment describes.
pub fn pattern(python: &str) -> String {
    let mut out = String::new();
    let mut in_class = false;
    let mut chars = python.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let next = chars.next().expect("no trailing backslash");
                match (next, in_class) {
                    ('s', false) => out.push_str(r"[\s\x1c-\x1f]"),
                    ('s', true) => out.push_str(r"\s\x1c-\x1f"),
                    ('S', false) => out.push_str(r"[^\s\x1c-\x1f]"),
                    ('w', false) => out.push_str(r"[\p{L}\p{N}_]"),
                    ('w', true) => out.push_str(r"\p{L}\p{N}_"),
                    ('S' | 'W', true) | ('W', false) => {
                        panic!("pattern {python:?} needs a translation it doesn't have")
                    }
                    _ => {
                        out.push('\\');
                        out.push(next);
                    }
                }
            }
            '[' if !in_class => {
                in_class = true;
                out.push(c);
                if chars.peek() == Some(&']') {
                    out.push(chars.next().unwrap());
                }
            }
            ']' if in_class => {
                in_class = false;
                out.push(c);
            }
            '$' if !in_class => out.push_str(r"(?:\n?\z)"),
            _ => out.push(c),
        }
    }
    out
}

/// Python's `repr` of a string: single quotes unless it holds only single quotes, with
/// backslash, quote, and control-character escapes.
pub fn repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Python's `repr` of a decoded JSON value.
fn repr_value(value: &Value) -> String {
    match value {
        Value::String(text) => repr(text),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(repr_value).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(k, v)| format!("{}: {}", repr(k), repr_value(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => str_of(other),
    }
}

/// Python's `str` of a decoded JSON value.
pub fn str_of(value: &Value) -> String {
    match value {
        Value::Array(_) | Value::Object(_) => repr_value(value),
        Value::Null => "None".into(),
        Value::String(text) => text.clone(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) if n.is_f64() => {
            crate::canonical_json::python_float_repr(n.as_f64().unwrap())
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_classes() {
        assert_eq!(pattern(r"a\s+b"), r"a[\s\x1c-\x1f]+b");
        assert_eq!(pattern(r"[\w/.-]+"), r"[\p{L}\p{N}_/.-]+");
        assert_eq!(pattern(r"x$"), r"x(?:\n?\z)");
    }
}
