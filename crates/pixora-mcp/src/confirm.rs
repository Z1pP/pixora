//! Stateless MRTR confirmation tokens (`requestState`) and input-response parsing.
//!
//! Tokens are HMAC-SHA256 authenticated with a per-instance secret and bind
//! the principal, tool name, canonical arguments digest and expiry timestamp.

use std::collections::BTreeMap;

use pixora_app::JsonValue;

use crate::crypto::{base64url_decode, base64url_encode, constant_time_eq, hmac_sha256, sha256_hex};
use crate::util::clone_without_object_keys;

/// Computes the canonical arguments digest used in `requestState`.
pub fn args_digest(args: &JsonValue) -> String {
    let cleaned = clone_without_object_keys(args, &["confirm", "inputResponses", "requestState"]);
    sha256_hex(cleaned.to_json_string().as_bytes())
}

/// Result of validating a presented `requestState` token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StateCheck {
    /// Signature, binding and TTL are valid.
    Valid,
    /// Signature and binding are valid but the token has expired.
    Expired,
    /// Malformed, tampered, or bound to a different principal/tool/arguments.
    Invalid(String),
}

/// Issues a signed `requestState` token for one destructive tool call.
pub fn issue_request_state(
    secret: &[u8; 32],
    principal_id: &str,
    tool: &str,
    args: &JsonValue,
    now_ms: u64,
    ttl_ms: u64,
    nonce: u64,
) -> String {
    let expiry = now_ms.saturating_add(ttl_ms);
    let payload = JsonValue::object([
        ("v", 1i64.into()),
        ("p", principal_id.into()),
        ("t", tool.into()),
        ("h", args_digest(args).into()),
        ("n", nonce.into()),
        ("iat", now_ms.into()),
        ("exp", expiry.into()),
    ]);
    let payload_bytes = payload.to_json_string().into_bytes();
    let tag = hmac_sha256(secret, &payload_bytes);
    format!("{}.{}", base64url_encode(&payload_bytes), base64url_encode(&tag))
}

fn verify_payload(
    secret: &[u8; 32],
    token: &str,
    principal_id: &str,
    tool: &str,
    args: &JsonValue,
    now_ms: u64,
) -> Result<(u64, u64), StateCheck> {
    let Some((payload_part, tag_part)) = token.split_once('.') else {
        return Err(StateCheck::Invalid("malformed_state".into()));
    };
    if tag_part.contains('.') {
        return Err(StateCheck::Invalid("malformed_state".into()));
    }
    let Some(payload_bytes) = base64url_decode(payload_part) else {
        return Err(StateCheck::Invalid("malformed_state".into()));
    };
    let Some(tag) = base64url_decode(tag_part) else {
        return Err(StateCheck::Invalid("malformed_state".into()));
    };
    let expected = hmac_sha256(secret, &payload_bytes);
    if !constant_time_eq(&tag, &expected) {
        return Err(StateCheck::Invalid("invalid_signature".into()));
    }
    let Ok(text) = String::from_utf8(payload_bytes) else {
        return Err(StateCheck::Invalid("malformed_state".into()));
    };
    let Ok(payload) = JsonValue::parse(&text) else {
        return Err(StateCheck::Invalid("malformed_state".into()));
    };
    if payload.get("v").and_then(JsonValue::as_i64) != Some(1) {
        return Err(StateCheck::Invalid("unsupported_state_version".into()));
    }
    if payload.get("p").and_then(JsonValue::as_str) != Some(principal_id) {
        return Err(StateCheck::Invalid("principal_mismatch".into()));
    }
    if payload.get("t").and_then(JsonValue::as_str) != Some(tool) {
        return Err(StateCheck::Invalid("tool_mismatch".into()));
    }
    if payload.get("h").and_then(JsonValue::as_str) != Some(args_digest(args).as_str()) {
        return Err(StateCheck::Invalid("args_mismatch".into()));
    }
    let Some(expiry) = payload.get("exp").and_then(JsonValue::as_i64) else {
        return Err(StateCheck::Invalid("malformed_state".into()));
    };
    let Some(nonce) = payload
        .get("n")
        .and_then(JsonValue::as_i64)
        .filter(|nonce| *nonce >= 0)
    else {
        return Err(StateCheck::Invalid("malformed_state".into()));
    };
    if now_ms >= expiry as u64 {
        return Err(StateCheck::Expired);
    }
    Ok((nonce as u64, expiry as u64))
}

/// Verifies a presented `requestState` token without consuming its nonce.
pub fn verify_request_state(
    secret: &[u8; 32],
    token: &str,
    principal_id: &str,
    tool: &str,
    args: &JsonValue,
    now_ms: u64,
) -> StateCheck {
    match verify_payload(secret, token, principal_id, tool, args, now_ms) {
        Ok(_) => StateCheck::Valid,
        Err(state) => state,
    }
}

/// One-time confirmation redemption state.
///
/// A valid confirmation token's nonce is recorded together with its expiry and
/// rejected on any later use. Expired entries are pruned on each redemption so
/// the store stays bounded by the confirmation TTL window.
#[derive(Debug, Default)]
pub struct ConfirmationReplayGuard {
    used: BTreeMap<u64, u64>,
}

impl ConfirmationReplayGuard {
    /// Creates an empty replay guard.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of remembered nonces (tests/inspection).
    pub fn len(&self) -> usize {
        self.used.len()
    }

    /// Returns `true` when no nonces are currently remembered.
    pub fn is_empty(&self) -> bool {
        self.used.is_empty()
    }

    /// Drops remembered nonces whose token expiry is at or before `now_ms`.
    pub fn prune_expired(&mut self, now_ms: u64) {
        self.used.retain(|_, expires_at| *expires_at > now_ms);
    }

    /// Verifies a token and atomically consumes its nonce. A second accepted
    /// redemption of the same token fails with `replayed_state`.
    pub fn verify_and_consume(
        &mut self,
        secret: &[u8; 32],
        token: &str,
        principal_id: &str,
        tool: &str,
        args: &JsonValue,
        now_ms: u64,
    ) -> StateCheck {
        let (nonce, expiry) = match verify_payload(secret, token, principal_id, tool, args, now_ms) {
            Ok(values) => values,
            Err(state) => return state,
        };
        self.prune_expired(now_ms);
        if self.used.contains_key(&nonce) {
            return StateCheck::Invalid("replayed_state".into());
        }
        self.used.insert(nonce, expiry);
        StateCheck::Valid
    }
}

/// Builds an MCP `InputRequiredResult` carrying an elicitation request.
pub fn input_required_result(message: &str, title: &str, request_state: &str) -> JsonValue {
    let requested_schema = JsonValue::object([
        ("type", "object".into()),
        (
            "properties",
            JsonValue::object([(
                "confirm",
                JsonValue::object([
                    ("type", "boolean".into()),
                    ("title", title.into()),
                    (
                        "description",
                        "Set to true to confirm the destructive operation, or use the decline/cancel action."
                            .into(),
                    ),
                ]),
            )]),
        ),
        (
            "required",
            JsonValue::array([JsonValue::String("confirm".into())]),
        ),
        ("additionalProperties", false.into()),
    ]);
    let confirm_request = JsonValue::object([
        ("method", "elicitation/create".into()),
        (
            "params",
            JsonValue::object([
                ("mode", "form".into()),
                ("message", message.into()),
                ("requestedSchema", requested_schema),
            ]),
        ),
    ]);
    JsonValue::object([
        ("resultType", "input_required".into()),
        ("inputRequests", JsonValue::object([("confirm", confirm_request)])),
        ("requestState", request_state.into()),
    ])
}

/// Interpretation of a repeated call's `params.inputResponses`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputResponse {
    /// `confirm` accepted with `{confirm: true}`.
    Accepted,
    /// User declined or cancelled the elicitation.
    Declined(String),
    /// Missing or malformed response.
    Invalid(String),
}

/// Reads `params.inputResponses.confirm`.
pub fn interpret_input_responses(params: &JsonValue) -> InputResponse {
    let Some(responses) = params.get("inputResponses") else {
        return InputResponse::Invalid("missing_input_responses".into());
    };
    let Some(responses) = responses.as_object() else {
        return InputResponse::Invalid("input_responses_not_object".into());
    };
    let Some(confirm) = responses.get("confirm") else {
        return InputResponse::Invalid("missing_confirm_response".into());
    };
    let Some(action) = confirm.get("action").and_then(JsonValue::as_str) else {
        return InputResponse::Invalid("missing_confirm_action".into());
    };
    match action {
        "accept" => {
            let accepted = confirm
                .get("content")
                .and_then(|content| content.get("confirm"))
                .and_then(JsonValue::as_bool)
                .unwrap_or(false);
            if accepted {
                InputResponse::Accepted
            } else {
                InputResponse::Declined("confirm_false".into())
            }
        }
        "decline" => InputResponse::Declined("decline".into()),
        "cancel" => InputResponse::Declined("cancel".into()),
        other => InputResponse::Invalid(format!("unknown_action:{other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_round_trip_tamper_and_expiry() {
        let secret = [7u8; 32];
        let args = JsonValue::object([("document_id", "doc_1".into()), ("layer_id", "lyr_1".into())]);
        let token = issue_request_state(&secret, "mcp_artist", "delete_layer", &args, 1_000, 5_000, 1);
        assert_eq!(
            verify_request_state(&secret, &token, "mcp_artist", "delete_layer", &args, 2_000),
            StateCheck::Valid
        );
        assert_eq!(
            verify_request_state(&secret, &token, "mcp_viewer", "delete_layer", &args, 2_000),
            StateCheck::Invalid("principal_mismatch".into())
        );
        let other_args = JsonValue::object([("document_id", "doc_1".into()), ("layer_id", "lyr_2".into())]);
        assert_eq!(
            verify_request_state(&secret, &token, "mcp_artist", "delete_layer", &other_args, 2_000),
            StateCheck::Invalid("args_mismatch".into())
        );
        assert_eq!(
            verify_request_state(&secret, &token, "mcp_artist", "delete_layer", &args, 6_000),
            StateCheck::Expired
        );
        let tampered = format!("{token}x");
        assert!(matches!(
            verify_request_state(&secret, &tampered, "mcp_artist", "delete_layer", &args, 2_000),
            StateCheck::Invalid(_)
        ));
    }

    #[test]
    fn nonce_is_single_use_and_expired_entries_are_pruned() {
        let secret = [9u8; 32];
        let args = JsonValue::object([("document_id", "doc_1".into())]);
        let mut guard = ConfirmationReplayGuard::new();
        let first = issue_request_state(&secret, "mcp_artist", "delete_layer", &args, 1_000, 1_000, 1);
        assert_eq!(
            guard.verify_and_consume(&secret, &first, "mcp_artist", "delete_layer", &args, 1_500),
            StateCheck::Valid
        );
        assert_eq!(guard.len(), 1);
        assert_eq!(
            guard.verify_and_consume(&secret, &first, "mcp_artist", "delete_layer", &args, 1_600),
            StateCheck::Invalid("replayed_state".into())
        );
        // The same nonce cannot be redeemed even after its original expiry.
        assert_eq!(
            guard.verify_and_consume(&secret, &first, "mcp_artist", "delete_layer", &args, 2_100),
            StateCheck::Expired
        );
        // A fresh token after the TTL prunes the expired entry.
        let second = issue_request_state(&secret, "mcp_artist", "delete_layer", &args, 2_200, 1_000, 2);
        assert_eq!(
            guard.verify_and_consume(&secret, &second, "mcp_artist", "delete_layer", &args, 2_300),
            StateCheck::Valid
        );
        assert_eq!(guard.len(), 1);
        guard.prune_expired(3_500);
        assert!(guard.is_empty());
    }
}
