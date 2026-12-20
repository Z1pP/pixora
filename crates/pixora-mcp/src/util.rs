//! Small deterministic helpers (ISO-8601 timestamps, cursor encoding).

use pixora_app::JsonValue;

/// Converts Unix epoch milliseconds to a UTC ISO-8601 timestamp with
/// millisecond precision (`YYYY-MM-DDTHH:MM:SS.mmmZ`).
pub fn iso8601_ms(ms: u64) -> String {
    let total_seconds = ms / 1000;
    let millis = ms % 1000;
    let days = (total_seconds / 86_400) as i64;
    let secs_of_day = total_seconds % 86_400;
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;
    // Howard Hinnant's civil_from_days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Encodes a simple opaque cursor token.
pub fn encode_cursor(kind: &str, parts: &[&str]) -> String {
    let mut raw = String::from(kind);
    for part in parts {
        raw.push(':');
        raw.push_str(part);
    }
    crate::crypto::base64url_encode(raw.as_bytes())
}

/// Decodes an opaque cursor token and checks its kind and part count.
pub fn decode_cursor(cursor: &str, kind: &str, parts: usize) -> Option<Vec<String>> {
    let raw = crate::crypto::base64url_decode(cursor)?;
    let text = String::from_utf8(raw).ok()?;
    let mut segments = text.split(':');
    if segments.next()? != kind {
        return None;
    }
    let values: Vec<String> = segments.map(str::to_string).collect();
    if values.len() != parts {
        return None;
    }
    Some(values)
}

/// Returns a copy of a JSON object without the listed keys.
pub fn clone_without_object_keys(value: &JsonValue, keys: &[&str]) -> JsonValue {
    if let Some(map) = value.as_object() {
        let mut out = JsonValue::empty_object();
        for (key, val) in map {
            if !keys.contains(&key.as_str()) {
                out.insert(key.clone(), val.clone());
            }
        }
        out
    } else {
        value.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso8601_matches_known_epochs() {
        assert_eq!(iso8601_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso8601_ms(1_700_000_000_000), "2023-11-14T22:13:20.000Z");
        assert_eq!(iso8601_ms(1_700_000_000_123), "2023-11-14T22:13:20.123Z");
        assert_eq!(iso8601_ms(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn cursor_round_trips() {
        let cursor = encode_cursor("tools", &["p4-slice-1", "10", "abc"]);
        assert!(!cursor.contains('='));
        let parts = decode_cursor(&cursor, "tools", 3).expect("valid cursor");
        assert_eq!(parts, vec!["p4-slice-1", "10", "abc"]);
        assert!(decode_cursor(&cursor, "other", 3).is_none());
        assert!(decode_cursor(&cursor, "tools", 2).is_none());
    }
}
