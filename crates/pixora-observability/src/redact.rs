//! Redaction of secrets and absolute filesystem paths in logs and diagnostics.
//!
//! Pixora logs must never contain bearer/bot tokens, passwords, API keys,
//! cookies, pixels of user documents or absolute filesystem paths that are not
//! part of an explicitly allowed workspace root. This module provides a
//! best-effort text/JSON redactor for structured logs; it complements (and
//! does not replace) disciplined logging call sites.

use std::path::{Component, Path};

use pixora_core::util::JsonValue;

/// Placeholder inserted instead of a secret value.
pub const REDACTED: &str = "[REDACTED]";
/// Placeholder inserted instead of an absolute path.
pub const REDACTED_PATH: &str = "[redacted-path]";

const SENSITIVE_KEYS: &[&str] = &[
    "authorization",
    "bearer",
    "token",
    "access_token",
    "refresh_token",
    "api_key",
    "apikey",
    "x-api-key",
    "password",
    "passwd",
    "secret",
    "client_secret",
    "cookie",
    "set-cookie",
];

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    SENSITIVE_KEYS.contains(&lower.as_str())
}

/// Redactor for log messages and structured fields.
#[derive(Clone, Copy, Debug, Default)]
pub struct Redactor;

impl Redactor {
    /// Creates a redactor.
    pub fn new() -> Self {
        Self
    }

    /// Redacts secrets and absolute paths in free-form text.
    pub fn redact_text(&self, input: &str) -> String {
        let step1 = redact_bearer_tokens(input);
        let step2 = redact_key_values(&step1);
        redact_absolute_paths(&step2)
    }

    /// Recursively redacts string values and sensitive keys in JSON data.
    pub fn redact_json(&self, value: &JsonValue) -> JsonValue {
        match value {
            JsonValue::String(s) => JsonValue::String(self.redact_text(s)),
            JsonValue::Array(items) => {
                JsonValue::Array(items.iter().map(|item| self.redact_json(item)).collect())
            }
            JsonValue::Object(map) => {
                let mut out = std::collections::BTreeMap::new();
                for (key, item) in map {
                    if is_sensitive_key(key) {
                        out.insert(key.clone(), JsonValue::String(REDACTED.to_string()));
                    } else {
                        out.insert(key.clone(), self.redact_json(item));
                    }
                }
                JsonValue::Object(out)
            }
            other => other.clone(),
        }
    }

    /// Converts an absolute path under `root` to a normalized relative path
    /// using `/` separators. Returns `None` if the path is outside `root` or
    /// contains `..` components.
    pub fn relative_path(&self, path: &Path, root: &Path) -> Option<String> {
        if path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        {
            return None;
        }
        let relative = path.strip_prefix(root).ok()?;
        let parts: Vec<String> = relative
            .components()
            .filter_map(|component| match component {
                Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
        if parts.is_empty() {
            return Some(String::new());
        }
        Some(parts.join("/"))
    }
}

fn starts_with_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    haystack.len() >= needle.len()
        && haystack.as_bytes()[..needle.len()].eq_ignore_ascii_case(needle.as_bytes())
}

/// Replaces `Bearer <token>` sequences (case-insensitive prefix).
fn redact_bearer_tokens(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    let mut last = 0usize;
    let is_boundary = |index: usize| {
        index == 0
            || (!bytes[index - 1].is_ascii_alphanumeric()
                && bytes[index - 1] != b'_'
                && bytes[index - 1] != b'-')
    };
    while pos + 7 <= lower_bytes.len() {
        let token_start = pos + 7;
        let hit = lower_bytes[pos..].starts_with(b"bearer ")
            && is_boundary(pos)
            && token_start < bytes.len()
            && !bytes[token_start].is_ascii_whitespace();
        if !hit {
            pos += 1;
            continue;
        }
        let mut token_end = token_start;
        while token_end < bytes.len() && !bytes[token_end].is_ascii_whitespace() {
            token_end += 1;
        }
        out.push_str(&input[last..pos]);
        out.push_str("Bearer ");
        out.push_str(REDACTED);
        last = token_end;
        pos = token_end;
    }
    out.push_str(&input[last..]);
    out
}

/// Replaces values of `key=value`, `key: value`, `key="value"` assignments for
/// sensitive keys found in free-form text.
fn redact_key_values(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut last = 0usize;
    let mut search_from = 0usize;
    while search_from < lower.len() {
        let Some((offset, key)) = find_next_sensitive_key(&lower, search_from) else {
            break;
        };
        let key_start = offset;
        let after_key = key_start + key.len();
        // Skip optional whitespace, then expect '=' or ':'.
        let mut cursor = after_key;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() || (bytes[cursor] != b'=' && bytes[cursor] != b':') {
            search_from = after_key;
            continue;
        }
        cursor += 1;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        // Quoted value: consume the quoted span (respecting backslash escapes).
        let value_start = cursor;
        let value_end = match bytes.get(value_start) {
            Some(b'"') | Some(b'\'') => {
                let quote = bytes[value_start];
                let mut i = value_start + 1;
                let mut closed = None;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == quote {
                        closed = Some(i + 1);
                        break;
                    }
                    i += 1;
                }
                closed.unwrap_or(bytes.len())
            }
            Some(_) => {
                // Authorization values may be `Bearer <token>` after step 1: redact the whole rest,
                // including a bracketed `[REDACTED]` placeholder produced by the bearer pass.
                if key == "authorization" && starts_with_ignore_ascii_case(&input[value_start..], "bearer ") {
                    let mut end = value_start + 7;
                    if end < bytes.len() && bytes[end] == b'[' {
                        while end < bytes.len() && bytes[end] != b']' {
                            end += 1;
                        }
                        if end < bytes.len() {
                            end += 1;
                        }
                    } else {
                        while end < bytes.len()
                            && !bytes[end].is_ascii_whitespace()
                            && !matches!(bytes[end], b',' | b';' | b')' | b'}' | b'"' | b'\'')
                        {
                            end += 1;
                        }
                    }
                    end
                } else {
                    let mut end = value_start;
                    while end < bytes.len() && !is_value_delimiter(bytes[end]) {
                        end += 1;
                    }
                    end
                }
            }
            None => value_start,
        };
        if value_end <= value_start {
            search_from = after_key;
            continue;
        }
        out.push_str(&input[last..value_start]);
        out.push_str(REDACTED);
        last = value_end;
        search_from = value_end;
    }
    out.push_str(&input[last..]);
    out
}

fn is_value_delimiter(byte: u8) -> bool {
    byte.is_ascii_whitespace()
        || matches!(
            byte,
            b',' | b';' | b'&' | b')' | b']' | b'}' | b'"' | b'\'' | b'<' | b'>'
        )
}

fn is_key_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

fn find_next_sensitive_key(lower: &str, from: usize) -> Option<(usize, &'static str)> {
    let bytes = lower.as_bytes();
    let mut best: Option<(usize, &'static str)> = None;
    for &key in SENSITIVE_KEYS {
        let key_bytes = key.as_bytes();
        let mut search = from;
        while search + key_bytes.len() <= bytes.len() {
            let Some(rel) = lower[search..].find(key) else {
                break;
            };
            let pos = search + rel;
            let before_ok = pos == 0 || !is_key_char(bytes[pos - 1]);
            let after = pos + key_bytes.len();
            let after_ok = after >= bytes.len() || !is_key_char(bytes[after]);
            if before_ok && after_ok {
                if best.is_none_or(|(best_pos, _)| pos < best_pos) {
                    best = Some((pos, key));
                }
                break;
            }
            search = pos + 1;
        }
    }
    best
}

/// Replaces Windows drive paths (`C:\...`, `C:/...`), UNC paths (`\\server\share...`)
/// and common POSIX absolute prefixes with [`REDACTED_PATH`].
fn redact_absolute_paths(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(end) = match_path_at(input, i) {
            out.push_str(REDACTED_PATH);
            i = end;
        } else {
            let ch = input[i..].chars().next().unwrap_or('\u{FFFD}');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn match_path_at(input: &str, start: usize) -> Option<usize> {
    let bytes = input.as_bytes();
    let at_boundary =
        start == 0 || !is_key_char(bytes[start - 1]) && bytes[start - 1] != b'/' && bytes[start - 1] != b'\\';
    if !at_boundary {
        return None;
    }
    let rest = &input[start..];
    // Windows drive path: X:\ or X:/
    if bytes.len() >= start + 3
        && bytes[start].is_ascii_alphabetic()
        && bytes[start + 1] == b':'
        && (bytes[start + 2] == b'\\' || bytes[start + 2] == b'/')
    {
        return Some(consume_path(input, start));
    }
    // UNC path: \\server\share
    if rest.starts_with("\\\\") {
        return Some(consume_path(input, start));
    }
    // Common POSIX absolute path prefixes.
    const POSIX_PREFIXES: &[&str] = &[
        "/home/",
        "/Users/",
        "/tmp/",
        "/var/",
        "/etc/",
        "/opt/",
        "/private/",
        "/mnt/",
        "/media/",
        "/root/",
    ];
    for prefix in POSIX_PREFIXES {
        if rest.starts_with(prefix) {
            return Some(consume_path(input, start));
        }
    }
    None
}

fn consume_path(input: &str, start: usize) -> usize {
    let bytes = input.as_bytes();
    let mut end = start;
    while end < bytes.len() {
        let b = bytes[end];
        if b.is_ascii_whitespace()
            || matches!(b, b'"' | b'\'' | b')' | b']' | b'}' | b'<' | b'>' | b',' | b';')
        {
            break;
        }
        end += 1;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_bearer_tokens() {
        let r = Redactor::new();
        assert_eq!(
            r.redact_text("Authorization: Bearer abc123XYZ"),
            "Authorization: [REDACTED]"
        );
        assert_eq!(
            r.redact_text("sent bearer top-secret to host"),
            "sent Bearer [REDACTED] to host"
        );
        assert_eq!(r.redact_text("Bearer "), "Bearer ");
        assert_eq!(r.redact_text("unbearable token"), "unbearable token");
    }

    #[test]
    fn redacts_common_key_value_forms() {
        let r = Redactor::new();
        assert_eq!(r.redact_text("token=abc&x=1"), "token=[REDACTED]&x=1");
        assert_eq!(r.redact_text("api_key: \"sk-123456\""), "api_key: [REDACTED]");
        assert_eq!(r.redact_text("password = hunter2"), "password = [REDACTED]");
        assert_eq!(
            r.redact_text("client_secret='s3cr3t', ok=true"),
            "client_secret=[REDACTED], ok=true"
        );
        assert_eq!(r.redact_text("Cookie: sessionid=deadbeef"), "Cookie: [REDACTED]");
        assert_eq!(
            r.redact_text("Authorization: Bearer abc.def-ghi"),
            "Authorization: [REDACTED]"
        );
        // Non-sensitive keys and words containing the key as a substring stay intact.
        assert_eq!(
            r.redact_text("max_tokens=4096 token=2 tokens=2"),
            "max_tokens=4096 token=[REDACTED] tokens=2"
        );
        assert_eq!(r.redact_text("tokenization is fine"), "tokenization is fine");
        assert_eq!(r.redact_text("no secrets here"), "no secrets here");
        assert_eq!(r.redact_text("secret: "), "secret: ");
    }

    #[test]
    fn redacts_absolute_paths_but_keeps_urls_and_relative_paths() {
        let r = Redactor::new();
        assert_eq!(
            r.redact_text("failed to open C:\\Users\\Alice\\project\\hero.pixora"),
            "failed to open [redacted-path]"
        );
        assert_eq!(
            r.redact_text("path C:/Users/Alice/hero.png), done"),
            "path [redacted-path]), done"
        );
        assert_eq!(
            r.redact_text("share \\\\server\\share\\file.bin"),
            "share [redacted-path]"
        );
        assert_eq!(r.redact_text("home /home/alice/sprites"), "home [redacted-path]");
        assert_eq!(
            r.redact_text("relative assets/hero.png"),
            "relative assets/hero.png"
        );
        assert_eq!(
            r.redact_text("see https://example.com/a/b"),
            "see https://example.com/a/b"
        );
        assert_eq!(
            r.redact_text("ratio 1:2 and time 10:30"),
            "ratio 1:2 and time 10:30"
        );
    }

    #[test]
    fn relative_path_normalizes_separators_and_rejects_escape() {
        let r = Redactor::new();
        let root = Path::new("workspace-root");
        assert_eq!(
            r.relative_path(Path::new("workspace-root/assets/hero.png"), root),
            Some("assets/hero.png".to_string())
        );
        assert_eq!(r.relative_path(root, root), Some(String::new()));
        assert_eq!(
            r.relative_path(Path::new("workspace-root/../secret.txt"), root),
            None
        );
        assert_eq!(r.relative_path(Path::new("other-root/file.txt"), root), None);
    }

    #[test]
    fn redacts_json_keys_and_nested_strings() {
        let r = Redactor::new();
        let value = JsonValue::object([
            ("token", JsonValue::String("abc".into())),
            (
                "nested",
                JsonValue::object([
                    ("password", JsonValue::String("p".into())),
                    ("note", JsonValue::String("using Bearer xyz123".into())),
                    (
                        "items",
                        JsonValue::Array(vec![JsonValue::String("token=qwerty".into())]),
                    ),
                    ("count", JsonValue::Int(3)),
                ]),
            ),
        ]);
        let red = r.redact_json(&value);
        assert_eq!(red.get("token").and_then(JsonValue::as_str), Some(REDACTED));
        let nested = red.get("nested").unwrap();
        assert_eq!(nested.get("password").and_then(JsonValue::as_str), Some(REDACTED));
        assert_eq!(
            nested.get("note").and_then(JsonValue::as_str),
            Some("using Bearer [REDACTED]")
        );
        assert_eq!(
            nested.get("items").unwrap().as_array().unwrap()[0].as_str(),
            Some("token=[REDACTED]")
        );
        assert_eq!(nested.get("count").and_then(JsonValue::as_i64), Some(3));
    }
}
