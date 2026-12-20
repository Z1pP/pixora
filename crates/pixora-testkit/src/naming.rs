//! Validation for artifact names used by testkit helpers (goldens, benchmarks).

/// Validates a simple name: 1..=100 ASCII alphanumeric, `-`, `_` or `.` characters,
/// no leading dot, no path separators, no `..` sequence.
pub(crate) fn validate_simple_name(kind: &str, name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 100 {
        return Err(format!("invalid {kind} name {name:?}: length must be 1..=100"));
    }
    if name.starts_with('.') || name.contains("..") {
        return Err(format!(
            "invalid {kind} name {name:?}: leading dots and '..' are not allowed"
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        return Err(format!(
            "invalid {kind} name {name:?}: only ASCII letters, digits, '-', '_' and '.' are allowed"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_safe_names_and_rejects_paths() {
        for ok in ["idle_0", "hero-idle", "v1.2.png", "A_b-9"] {
            assert!(validate_simple_name("test", ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "../x",
            "a/b",
            "a\\b",
            ".hidden",
            "a..b",
            "with space",
            "юникод",
            "a".repeat(101).as_str(),
        ] {
            assert!(validate_simple_name("test", bad).is_err(), "{bad:?}");
        }
    }
}
