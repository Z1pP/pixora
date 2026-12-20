//! Minimal JSON-compatible value model, deterministic serializer and parser.
//!
//! Pixora Application API and MCP DTOs are JSON-compatible. Keeping a small
//! first-party value model avoids third-party dependencies in the P0
//! foundation and guarantees deterministic canonical serialization:
//! object keys are written in lexicographic order and no insignificant
//! whitespace is emitted.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

/// Maximum nesting depth accepted by the parser.
pub const MAX_JSON_DEPTH: usize = 128;

/// Any JSON-compatible value.
#[derive(Clone, Debug, PartialEq)]
pub enum JsonValue {
    /// `null`
    Null,
    /// Boolean.
    Bool(bool),
    /// Signed 64-bit integer.
    Int(i64),
    /// Finite floating-point number.
    Float(f64),
    /// UTF-8 string.
    String(String),
    /// Ordered array.
    Array(Vec<JsonValue>),
    /// Object with lexicographically ordered keys.
    Object(BTreeMap<String, JsonValue>),
}

impl JsonValue {
    /// Creates an object from key/value pairs.
    pub fn object<K: Into<String>>(entries: impl IntoIterator<Item = (K, JsonValue)>) -> Self {
        JsonValue::Object(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }

    /// Creates an array value.
    pub fn array(items: impl IntoIterator<Item = JsonValue>) -> Self {
        JsonValue::Array(items.into_iter().collect())
    }

    /// Creates an empty object value (avoids type inference ambiguity of `object([])`).
    pub fn empty_object() -> Self {
        JsonValue::Object(BTreeMap::new())
    }

    /// Returns the string value, if this is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            JsonValue::String(s) => Some(s),
            _ => None,
        }
    }

    /// Returns the integer value, if this is an integer.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            JsonValue::Int(i) => Some(*i),
            _ => None,
        }
    }

    /// Returns the boolean value, if this is a boolean.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            JsonValue::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Returns the numeric value as `f64` (integers are widened).
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            JsonValue::Float(f) => Some(*f),
            JsonValue::Int(i) => Some(*i as f64),
            _ => None,
        }
    }

    /// Returns the object map, if this is an object.
    pub fn as_object(&self) -> Option<&BTreeMap<String, JsonValue>> {
        match self {
            JsonValue::Object(map) => Some(map),
            _ => None,
        }
    }

    /// Returns the array items, if this is an array.
    pub fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            JsonValue::Array(items) => Some(items),
            _ => None,
        }
    }

    /// Looks up a key in an object.
    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        self.as_object().and_then(|map| map.get(key))
    }

    /// Returns `true` when this is an object containing `key`.
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Mutable access to the underlying map when this is an object.
    pub fn as_object_mut(&mut self) -> Option<&mut BTreeMap<String, JsonValue>> {
        match self {
            JsonValue::Object(map) => Some(map),
            _ => None,
        }
    }

    /// Inserts a key into an object value. Returns `false` if `self` is not an object.
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<JsonValue>) -> bool {
        match self {
            JsonValue::Object(map) => {
                map.insert(key.into(), value.into());
                true
            }
            _ => false,
        }
    }

    /// Serializes this value to compact canonical JSON.
    ///
    /// Object keys are emitted in lexicographic order (guaranteed by `BTreeMap`).
    /// Non-finite floats are serialized as `null`.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }

    /// Parses a JSON document.
    pub fn parse(input: &str) -> Result<JsonValue, JsonError> {
        Parser::new(input).parse_document()
    }

    /// Returns true if the value is JSON `null`.
    pub fn is_null(&self) -> bool {
        matches!(self, JsonValue::Null)
    }
}

impl FromStr for JsonValue {
    type Err = JsonError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        JsonValue::parse(s)
    }
}

/// Error returned when JSON parsing fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonError {
    /// Human-readable description.
    pub message: String,
    /// Byte offset in the input where the error was detected.
    pub position: usize,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "JSON error at byte {}: {}", self.position, self.message)
    }
}

impl std::error::Error for JsonError {}

/// Conversion into a JSON value. Used by envelopes and diagnostics.
pub trait ToJson {
    /// Converts `self` into a [`JsonValue`].
    fn to_json(&self) -> JsonValue;
}

impl ToJson for JsonValue {
    fn to_json(&self) -> JsonValue {
        self.clone()
    }
}

impl ToJson for () {
    fn to_json(&self) -> JsonValue {
        JsonValue::Null
    }
}

impl ToJson for bool {
    fn to_json(&self) -> JsonValue {
        JsonValue::Bool(*self)
    }
}

impl ToJson for i64 {
    fn to_json(&self) -> JsonValue {
        JsonValue::Int(*self)
    }
}

impl ToJson for i32 {
    fn to_json(&self) -> JsonValue {
        JsonValue::Int(i64::from(*self))
    }
}

impl ToJson for u32 {
    fn to_json(&self) -> JsonValue {
        JsonValue::Int(i64::from(*self))
    }
}

impl ToJson for u64 {
    fn to_json(&self) -> JsonValue {
        match i64::try_from(*self) {
            Ok(value) => JsonValue::Int(value),
            Err(_) => JsonValue::Float(*self as f64),
        }
    }
}

impl ToJson for f64 {
    fn to_json(&self) -> JsonValue {
        JsonValue::Float(*self)
    }
}

impl ToJson for str {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.to_string())
    }
}

impl ToJson for String {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.clone())
    }
}

impl<T: ToJson> ToJson for Option<T> {
    fn to_json(&self) -> JsonValue {
        match self {
            Some(value) => value.to_json(),
            None => JsonValue::Null,
        }
    }
}

impl<T: ToJson> ToJson for Vec<T> {
    fn to_json(&self) -> JsonValue {
        JsonValue::Array(self.iter().map(ToJson::to_json).collect())
    }
}

impl<T: ToJson> ToJson for BTreeMap<String, T> {
    fn to_json(&self) -> JsonValue {
        JsonValue::Object(self.iter().map(|(k, v)| (k.clone(), v.to_json())).collect())
    }
}

impl From<bool> for JsonValue {
    fn from(value: bool) -> Self {
        JsonValue::Bool(value)
    }
}

impl From<u8> for JsonValue {
    fn from(value: u8) -> Self {
        JsonValue::Int(i64::from(value))
    }
}

impl From<u16> for JsonValue {
    fn from(value: u16) -> Self {
        JsonValue::Int(i64::from(value))
    }
}

impl From<i64> for JsonValue {
    fn from(value: i64) -> Self {
        JsonValue::Int(value)
    }
}

impl From<i32> for JsonValue {
    fn from(value: i32) -> Self {
        JsonValue::Int(i64::from(value))
    }
}

impl From<u32> for JsonValue {
    fn from(value: u32) -> Self {
        JsonValue::Int(i64::from(value))
    }
}

impl From<u64> for JsonValue {
    fn from(value: u64) -> Self {
        match i64::try_from(value) {
            Ok(v) => JsonValue::Int(v),
            Err(_) => JsonValue::Float(value as f64),
        }
    }
}

impl From<usize> for JsonValue {
    fn from(value: usize) -> Self {
        match i64::try_from(value) {
            Ok(v) => JsonValue::Int(v),
            Err(_) => JsonValue::Float(value as f64),
        }
    }
}

impl From<f64> for JsonValue {
    fn from(value: f64) -> Self {
        JsonValue::Float(value)
    }
}

impl From<&str> for JsonValue {
    fn from(value: &str) -> Self {
        JsonValue::String(value.to_string())
    }
}

impl From<String> for JsonValue {
    fn from(value: String) -> Self {
        JsonValue::String(value)
    }
}

impl From<()> for JsonValue {
    fn from(_: ()) -> Self {
        JsonValue::Null
    }
}

impl<T: Into<JsonValue>> From<Option<T>> for JsonValue {
    fn from(value: Option<T>) -> Self {
        match value {
            Some(v) => v.into(),
            None => JsonValue::Null,
        }
    }
}

impl<T: Into<JsonValue>> From<Vec<T>> for JsonValue {
    fn from(value: Vec<T>) -> Self {
        JsonValue::Array(value.into_iter().map(Into::into).collect())
    }
}

impl<T: Into<JsonValue>> From<BTreeMap<String, T>> for JsonValue {
    fn from(value: BTreeMap<String, T>) -> Self {
        JsonValue::Object(value.into_iter().map(|(k, v)| (k, v.into())).collect())
    }
}

fn write_json(value: &JsonValue, out: &mut String) {
    match value {
        JsonValue::Null => out.push_str("null"),
        JsonValue::Bool(true) => out.push_str("true"),
        JsonValue::Bool(false) => out.push_str("false"),
        JsonValue::Int(i) => out.push_str(&i.to_string()),
        JsonValue::Float(f) => {
            if f.is_finite() {
                let mut s = f.to_string();
                if !s.contains(['.', 'e', 'E']) {
                    s.push_str(".0");
                }
                out.push_str(&s);
            } else {
                out.push_str("null");
            }
        }
        JsonValue::String(s) => write_json_string(s, out),
        JsonValue::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        JsonValue::Object(map) => {
            out.push('{');
            for (idx, (key, item)) in map.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_json_string(key, out);
                out.push(':');
                write_json(item, out);
            }
            out.push('}');
        }
    }
}

fn write_json_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use fmt::Write as _;
                // Writing to a String cannot fail.
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

struct Parser<'a> {
    input: &'a str,
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input,
            pos: 0,
            depth: 0,
        }
    }

    fn err(&self, message: impl Into<String>) -> JsonError {
        JsonError {
            message: message.into(),
            position: self.pos,
        }
    }

    fn parse_document(mut self) -> Result<JsonValue, JsonError> {
        self.skip_ws();
        let value = self.parse_value()?;
        self.skip_ws();
        if self.pos != self.input.len() {
            return Err(self.err("unexpected trailing characters"));
        }
        Ok(value)
    }

    fn rest(&self) -> &'a str {
        &self.input[self.pos..]
    }

    fn peek(&self) -> Option<u8> {
        self.rest().as_bytes().first().copied()
    }

    fn bump_byte(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), JsonError> {
        match self.bump_byte() {
            Some(b) if b == expected => Ok(()),
            Some(_) => {
                self.pos -= 1;
                Err(self.err(format!("expected '{}'", expected as char)))
            }
            None => Err(self.err(format!("expected '{}', found end of input", expected as char))),
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, JsonError> {
        self.skip_ws();
        match self.peek() {
            None => Err(self.err("unexpected end of input")),
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => self.parse_string().map(JsonValue::String),
            Some(b't') => self.parse_literal("true", JsonValue::Bool(true)),
            Some(b'f') => self.parse_literal("false", JsonValue::Bool(false)),
            Some(b'n') => self.parse_literal("null", JsonValue::Null),
            Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            Some(other) => Err(self.err(format!("unexpected character '{}'", other as char))),
        }
    }

    fn parse_literal(&mut self, literal: &str, value: JsonValue) -> Result<JsonValue, JsonError> {
        if self.rest().starts_with(literal) {
            self.pos += literal.len();
            Ok(value)
        } else {
            Err(self.err(format!("invalid literal, expected '{literal}'")))
        }
    }

    fn enter(&mut self) -> Result<(), JsonError> {
        if self.depth >= MAX_JSON_DEPTH {
            return Err(self.err("maximum nesting depth exceeded"));
        }
        self.depth += 1;
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    fn parse_object(&mut self) -> Result<JsonValue, JsonError> {
        self.expect_byte(b'{')?;
        self.enter()?;
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.leave();
            return Ok(JsonValue::Object(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(self.err("expected string key in object"));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect_byte(b':')?;
            let value = self.parse_value()?;
            if map.insert(key.clone(), value).is_some() {
                return Err(self.err(format!("duplicate object key '{key}'")));
            }
            self.skip_ws();
            match self.bump_byte() {
                Some(b',') => continue,
                Some(b'}') => break,
                Some(_) => {
                    self.pos -= 1;
                    return Err(self.err("expected ',' or '}' in object"));
                }
                None => return Err(self.err("unterminated object")),
            }
        }
        self.leave();
        Ok(JsonValue::Object(map))
    }

    fn parse_array(&mut self) -> Result<JsonValue, JsonError> {
        self.expect_byte(b'[')?;
        self.enter()?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            self.leave();
            return Ok(JsonValue::Array(items));
        }
        loop {
            let value = self.parse_value()?;
            items.push(value);
            self.skip_ws();
            match self.bump_byte() {
                Some(b',') => continue,
                Some(b']') => break,
                Some(_) => {
                    self.pos -= 1;
                    return Err(self.err("expected ',' or ']' in array"));
                }
                None => return Err(self.err("unterminated array")),
            }
        }
        self.leave();
        Ok(JsonValue::Array(items))
    }

    fn parse_string(&mut self) -> Result<String, JsonError> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        loop {
            let Some(ch) = self.rest().chars().next() else {
                return Err(self.err("unterminated string"));
            };
            match ch {
                '"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                '\\' => {
                    self.pos += 1;
                    self.parse_escape(&mut out)?;
                }
                c if (c as u32) < 0x20 => {
                    return Err(self.err("unescaped control character in string"));
                }
                c => {
                    out.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
    }

    fn parse_escape(&mut self, out: &mut String) -> Result<(), JsonError> {
        let Some(esc) = self.bump_byte() else {
            return Err(self.err("unterminated escape sequence"));
        };
        match esc {
            b'"' => out.push('"'),
            b'\\' => out.push('\\'),
            b'/' => out.push('/'),
            b'b' => out.push('\u{08}'),
            b'f' => out.push('\u{0C}'),
            b'n' => out.push('\n'),
            b'r' => out.push('\r'),
            b't' => out.push('\t'),
            b'u' => {
                let first = self.parse_hex4()?;
                let code = if (0xD800..=0xDBFF).contains(&first) {
                    if self.bump_byte() != Some(b'\\') || self.bump_byte() != Some(b'u') {
                        return Err(self.err("invalid high surrogate: expected '\\u'"));
                    }
                    let second = self.parse_hex4()?;
                    if !(0xDC00..=0xDFFF).contains(&second) {
                        return Err(self.err("invalid low surrogate"));
                    }
                    0x10000 + (((first as u32 - 0xD800) << 10) | (second as u32 - 0xDC00))
                } else if (0xDC00..=0xDFFF).contains(&first) {
                    return Err(self.err("unexpected low surrogate"));
                } else {
                    first as u32
                };
                let Some(ch) = char::from_u32(code) else {
                    return Err(self.err("invalid Unicode scalar value"));
                };
                out.push(ch);
            }
            other => return Err(self.err(format!("invalid escape sequence '\\{}'", other as char))),
        }
        Ok(())
    }

    fn parse_hex4(&mut self) -> Result<u16, JsonError> {
        let bytes = self.rest().as_bytes();
        if bytes.len() < 4 {
            return Err(self.err("incomplete \\u escape"));
        }
        let mut value: u16 = 0;
        for &b in &bytes[..4] {
            let digit = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => return Err(self.err("invalid hex digit in \\u escape")),
            };
            value = (value << 4) | u16::from(digit);
        }
        self.pos += 4;
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<JsonValue, JsonError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(self.err("leading zeros are not allowed in numbers"));
                }
            }
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.err("invalid number")),
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.err("expected digit after decimal point"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.err("expected digit in exponent"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let text = &self.input[start..self.pos];
        if is_float {
            let parsed: f64 = text
                .parse()
                .map_err(|_| self.err("invalid floating-point number"))?;
            if !parsed.is_finite() {
                return Err(self.err("number is out of range"));
            }
            Ok(JsonValue::Float(parsed))
        } else {
            let parsed: i64 = text.parse().map_err(|_| self.err("integer is out of range"))?;
            Ok(JsonValue::Int(parsed))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_serialization_sorts_keys_and_is_compact() {
        let value = JsonValue::object([
            ("b", JsonValue::Int(2)),
            (
                "a",
                JsonValue::array([JsonValue::Bool(true), JsonValue::Null, 1.into()]),
            ),
            ("c", "x".into()),
        ]);
        assert_eq!(value.to_json_string(), r#"{"a":[true,null,1],"b":2,"c":"x"}"#);
    }

    #[test]
    fn string_escaping_is_strict_json() {
        let value = JsonValue::String("quote\" back\\ nl\n tab\t ctrl\u{01} emoji😀".into());
        let s = value.to_json_string();
        assert!(s.contains("\\\""));
        assert!(s.contains("\\\\"));
        assert!(s.contains("\\n"));
        assert!(s.contains("\\t"));
        assert!(s.contains("\\u0001"));
        assert!(s.contains('😀'));
    }

    #[test]
    fn floats_round_trip_and_non_finite_becomes_null() {
        assert_eq!(JsonValue::Float(1.5).to_json_string(), "1.5");
        assert_eq!(JsonValue::Float(2.0).to_json_string(), "2.0");
        assert_eq!(JsonValue::Float(f64::NAN).to_json_string(), "null");
        assert_eq!(JsonValue::Float(f64::INFINITY).to_json_string(), "null");
        assert_eq!(JsonValue::parse("9.52").unwrap(), JsonValue::Float(9.52));
    }

    #[test]
    fn parse_round_trip() {
        let input = r#" { "z": [1, 2.5, -3, true, false, null], "a": {"nested":"value\u00e9"} } "#;
        let parsed = JsonValue::parse(input).unwrap();
        assert_eq!(parsed.get("z").unwrap().as_array().unwrap().len(), 6);
        assert_eq!(
            parsed.get("a").unwrap().get("nested").unwrap().as_str(),
            Some("valueé")
        );
        let serialized = parsed.to_json_string();
        assert_eq!(
            serialized,
            r#"{"a":{"nested":"valueé"},"z":[1,2.5,-3,true,false,null]}"#
        );
        assert_eq!(JsonValue::parse(&serialized).unwrap(), parsed);
    }

    #[test]
    fn parse_unicode_surrogate_pair() {
        let parsed = JsonValue::parse(r#""\uD83D\uDE00""#).unwrap();
        assert_eq!(parsed.as_str(), Some("😀"));
    }

    #[test]
    fn parse_rejects_invalid_documents() {
        for bad in [
            "",
            "{",
            "{\"a\":1,}",
            "[1,]",
            "{\"a\":1,\"a\":2}",
            "\"\u{0001}\"",
            "\"\\uD800\"",
            "\"\\uDC00\"",
            "\"\\uD800\\u0041\"",
            "01",
            "1.",
            "1e",
            "-",
            "true false",
            "\"unterminated",
            "nul",
        ] {
            assert!(JsonValue::parse(bad).is_err(), "expected error for {bad:?}");
        }
    }

    #[test]
    fn parse_integer_bounds() {
        assert_eq!(
            JsonValue::parse("9223372036854775807").unwrap(),
            JsonValue::Int(i64::MAX)
        );
        assert_eq!(
            JsonValue::parse("-9223372036854775808").unwrap(),
            JsonValue::Int(i64::MIN)
        );
        assert!(JsonValue::parse("9223372036854775808").is_err());
    }

    #[test]
    fn parse_rejects_excessive_depth() {
        let deep = "[".repeat(MAX_JSON_DEPTH + 1) + &"]".repeat(MAX_JSON_DEPTH + 1);
        assert!(JsonValue::parse(&deep).is_err());
        let ok = "[".repeat(MAX_JSON_DEPTH) + &"]".repeat(MAX_JSON_DEPTH);
        assert!(JsonValue::parse(&ok).is_ok());
    }

    #[test]
    fn helpers_and_conversions() {
        let mut obj = JsonValue::object([("k", 1u32.into())]);
        assert!(obj.insert("s", "v"));
        assert_eq!(obj.get("k").and_then(JsonValue::as_i64), Some(1));
        assert_eq!(obj.get("s").and_then(JsonValue::as_str), Some("v"));
        assert_eq!(JsonValue::from(Some(5i64)), JsonValue::Int(5));
        assert_eq!(JsonValue::from(None::<i64>), JsonValue::Null);
        assert_eq!(JsonValue::from(()), JsonValue::Null);
        let mut none = JsonValue::Null;
        assert!(!none.insert("x", 1));
        assert!(none.is_null());
        assert!(!JsonValue::Bool(true).is_null());
    }
}
