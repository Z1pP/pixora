//! Minimal JSON Schema 2020-12 subset validator for MCP tool arguments.
//!
//! Supported keywords: `$ref` (local `#/...`), `type`, `properties`,
//! `required`, `additionalProperties` (boolean or schema), `minProperties`,
//! `items`, `minItems`, `maxItems`, `enum`, `const`, `oneOf`, `minimum`,
//! `maximum`, `minLength`, `maxLength`. Descriptive keywords (`description`,
//! `title`, `default`, `pattern`, `$schema`) are accepted and ignored here;
//! semantic formats/patterns are validated by the Application API.

use pixora_app::JsonValue;

/// First schema violation found in a tool's arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaError {
    /// Dot/bracket path relative to the tool arguments (e.g. `rect.width`).
    pub path: String,
    /// Human-readable English reason.
    pub message: String,
}

impl SchemaError {
    fn new(path: &str, message: impl Into<String>) -> Self {
        Self {
            path: path.to_string(),
            message: message.into(),
        }
    }
}

/// Validates `value` against `schema` (root schema carrying `$defs`).
pub fn validate_arguments(schema: &JsonValue, value: &JsonValue) -> Result<(), SchemaError> {
    validate_node(schema, schema, value, "")
}

fn resolve<'a>(root: &'a JsonValue, schema: &'a JsonValue) -> &'a JsonValue {
    let Some(reference) = schema.get("$ref").and_then(JsonValue::as_str) else {
        return schema;
    };
    let Some(pointer) = reference.strip_prefix("#/") else {
        return schema;
    };
    let mut current = root;
    for segment in pointer.split('/') {
        let segment = segment.replace("~1", "/").replace("~0", "~");
        let next = current
            .get("$defs")
            .and_then(|defs| defs.get(&segment))
            .or_else(|| current.get(&segment));
        let Some(next) = next else {
            return schema;
        };
        current = next;
    }
    current
}

fn join_property(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn join_index(path: &str, index: usize) -> String {
    format!("{path}[{index}]")
}

fn type_name(value: &JsonValue) -> &'static str {
    match value {
        JsonValue::Null => "null",
        JsonValue::Bool(_) => "boolean",
        JsonValue::Int(_) => "integer",
        JsonValue::Float(_) => "number",
        JsonValue::String(_) => "string",
        JsonValue::Array(_) => "array",
        JsonValue::Object(_) => "object",
    }
}

fn matches_type(value: &JsonValue, expected: &str) -> bool {
    match expected {
        "null" => value.is_null(),
        "boolean" => value.as_bool().is_some(),
        "integer" => matches!(value, JsonValue::Int(_)),
        "number" => matches!(value, JsonValue::Int(_) | JsonValue::Float(_)),
        "string" => matches!(value, JsonValue::String(_)),
        "array" => value.as_array().is_some(),
        "object" => value.as_object().is_some(),
        _ => false,
    }
}

fn schema_f64(value: &JsonValue) -> Option<f64> {
    value.as_f64()
}

fn validate_node(
    root: &JsonValue,
    schema: &JsonValue,
    value: &JsonValue,
    path: &str,
) -> Result<(), SchemaError> {
    let schema = resolve(root, schema);
    if let Some(one_of) = schema.get("oneOf").and_then(JsonValue::as_array) {
        let matches = one_of
            .iter()
            .filter(|branch| validate_node(root, branch, value, path).is_ok())
            .count();
        if matches != 1 {
            return Err(SchemaError::new(
                path,
                format!("must match exactly one allowed schema (matched {matches})"),
            ));
        }
    }
    if let Some(expected) = schema.get("type") {
        let types: Vec<&str> = match expected {
            JsonValue::String(text) => vec![text.as_str()],
            JsonValue::Array(items) => items.iter().filter_map(JsonValue::as_str).collect(),
            _ => Vec::new(),
        };
        if !types.is_empty() && !types.iter().any(|t| matches_type(value, t)) {
            return Err(SchemaError::new(
                path,
                format!(
                    "must be of type {} (got {})",
                    types.join(" or "),
                    type_name(value)
                ),
            ));
        }
    }
    if let Some(constant) = schema.get("const") {
        if value != constant {
            return Err(SchemaError::new(
                path,
                format!("must equal {}", constant.to_json_string()),
            ));
        }
    }
    if let Some(variants) = schema.get("enum").and_then(JsonValue::as_array) {
        if !variants.iter().any(|variant| variant == value) {
            let allowed: Vec<String> = variants.iter().map(JsonValue::to_json_string).collect();
            return Err(SchemaError::new(
                path,
                format!("must be one of [{}]", allowed.join(", ")),
            ));
        }
    }
    match value {
        JsonValue::String(text) => {
            let chars = text.chars().count() as u64;
            if let Some(min) = schema.get("minLength").and_then(JsonValue::as_i64) {
                if chars < min as u64 {
                    return Err(SchemaError::new(
                        path,
                        format!("must contain at least {min} character(s)"),
                    ));
                }
            }
            if let Some(max) = schema.get("maxLength").and_then(JsonValue::as_i64) {
                if chars > max as u64 {
                    return Err(SchemaError::new(
                        path,
                        format!("must contain at most {max} character(s)"),
                    ));
                }
            }
        }
        JsonValue::Int(_) | JsonValue::Float(_) => {
            let numeric = value.as_f64().unwrap_or(0.0);
            if let Some(min) = schema.get("minimum").and_then(schema_f64) {
                if numeric < min {
                    return Err(SchemaError::new(
                        path,
                        format!("must be >= {min} (got {})", value.to_json_string()),
                    ));
                }
            }
            if let Some(max) = schema.get("maximum").and_then(schema_f64) {
                if numeric > max {
                    return Err(SchemaError::new(
                        path,
                        format!("must be <= {max} (got {})", value.to_json_string()),
                    ));
                }
            }
        }
        JsonValue::Array(items) => {
            let len = items.len() as u64;
            if let Some(min) = schema.get("minItems").and_then(JsonValue::as_i64) {
                if len < min as u64 {
                    return Err(SchemaError::new(
                        path,
                        format!("must contain at least {min} item(s)"),
                    ));
                }
            }
            if let Some(max) = schema.get("maxItems").and_then(JsonValue::as_i64) {
                if len > max as u64 {
                    return Err(SchemaError::new(
                        path,
                        format!("must contain at most {max} item(s)"),
                    ));
                }
            }
            if let Some(item_schema) = schema.get("items") {
                for (index, item) in items.iter().enumerate() {
                    let child = join_index(path, index);
                    validate_node(root, item_schema, item, &child)?;
                }
            }
        }
        JsonValue::Object(map) => {
            let count = map.len() as u64;
            if let Some(min) = schema.get("minProperties").and_then(JsonValue::as_i64) {
                if count < min as u64 {
                    return Err(SchemaError::new(
                        path,
                        format!("must contain at least {min} field(s)"),
                    ));
                }
            }
            if let Some(required) = schema.get("required").and_then(JsonValue::as_array) {
                for key in required.iter().filter_map(JsonValue::as_str) {
                    if !map.contains_key(key) {
                        return Err(SchemaError::new(&join_property(path, key), "is required"));
                    }
                }
            }
            let properties = schema.get("properties").and_then(JsonValue::as_object);
            let additional = schema.get("additionalProperties");
            for (key, field_value) in map {
                let child = join_property(path, key);
                if let Some(field_schema) = properties.and_then(|props| props.get(key)) {
                    validate_node(root, field_schema, field_value, &child)?;
                } else {
                    match additional {
                        Some(JsonValue::Bool(false)) => {
                            return Err(SchemaError::new(&child, "unknown field"));
                        }
                        Some(extra_schema @ JsonValue::Object(_)) => {
                            validate_node(root, extra_schema, field_value, &child)?;
                        }
                        _ => {}
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}
