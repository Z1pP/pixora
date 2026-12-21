//! P4 security tests: stateless MRTR confirmation state, confirmation
//! policies, lease ownership, idempotency, optimistic revisions and atomic /
//! non-atomic `apply_operations` rollback semantics.

mod common;

use std::sync::Arc;

use common::*;
use pixora_app::{CallOptions, ConfirmationPolicy, JsonValue, Policy, Principal};
use pixora_mcp::confirm::issue_request_state;
use pixora_mcp::{McpServer, Profile, ServerConfig};
use pixora_testkit::{DeterministicIdGenerator, VirtualClock};

fn accept_responses() -> JsonValue {
    obj(vec![(
        "confirm",
        obj(vec![
            ("action", "accept".into()),
            ("content", obj(vec![("confirm", true.into())])),
        ]),
    )])
}

fn action_responses(action: &str) -> JsonValue {
    obj(vec![("confirm", obj(vec![("action", action.into())]))])
}

fn confirm_extra(token: &str, responses: JsonValue) -> Vec<(&'static str, JsonValue)> {
    vec![
        ("requestState", JsonValue::String(token.to_string())),
        ("inputResponses", responses),
    ]
}

fn input_required_token(result: &JsonValue) -> String {
    assert_eq!(
        s(result, "resultType"),
        "input_required",
        "expected input_required: {}",
        result.to_json_string()
    );
    let token = s(result, "requestState").to_string();
    assert!(token.contains('.'), "requestState must be signed");
    assert!(
        result
            .get("inputRequests")
            .and_then(|r| r.get("confirm"))
            .is_some(),
        "missing confirm input request"
    );
    token
}

fn layer_count(server: &mut McpServer, id: i64, doc: &str) -> usize {
    let structure = tool_success(
        server,
        id,
        "get_document_structure",
        obj(vec![
            ("document_id", doc.into()),
            ("sections", JsonValue::array(["layers".into()])),
        ]),
    );
    resolve(&structure, "data.layers")
        .as_array()
        .expect("layers array")
        .len()
}

fn new_layer(server: &mut McpServer, id: i64, doc: &str, name: &str) -> String {
    tool_success(
        server,
        id,
        "create_layer",
        obj(vec![("document_id", doc.into()), ("name", name.into())]),
    )
    .get("data")
    .and_then(|d| d.get("layer_id"))
    .and_then(JsonValue::as_str)
    .expect("new layer id")
    .to_string()
}

fn policy_with(policy: ConfirmationPolicy) -> Policy {
    let mut policy_value = Policy::for_tests();
    policy_value.mcp.confirmation_policy = policy;
    policy_value
}

#[test]
fn mrtr_elicitation_accept_decline_cancel_for_destructive_tools() {
    let mut t = artist_server();
    let created = create_document(
        &mut t.server,
        1,
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
        ]),
    );
    let doc = s(&created, "data.document_id").to_string();
    let layer = new_layer(&mut t.server, 2, &doc, "Temp");
    let args = obj(vec![
        ("document_id", doc.clone().into()),
        ("layer_id", layer.clone().into()),
    ]);

    // Clients without elicitation capability get an explicit tool error.
    let no_caps = tool_call_one(&mut t.server, 3, "delete_layer", args.clone(), caps(false, false));
    let result = response_result(&no_caps);
    assert!(b(result, "isError"));
    let envelope = structured(&no_caps).clone();
    assert_eq!(error_code(&envelope), "NEEDS_CONFIRMATION");
    assert_eq!(s(&envelope, "error.details.reason"), "elicitation_unsupported");
    assert!(!(b(&envelope, "error.retryable")));
    assert_eq!(s(&envelope, "meta.tool"), "delete_layer");
    assert_eq!(layer_count(&mut t.server, 4, &doc), 2);

    // confirm=true does not bypass Elicitation under the elicitation policy.
    let mut with_confirm = args.clone();
    if let Some(map) = with_confirm.as_object_mut() {
        map.insert("confirm".to_string(), JsonValue::Bool(true));
    }
    let still_required = tool_call_one(&mut t.server, 5, "delete_layer", with_confirm, caps(true, false));
    let first = response_result(&still_required).clone();
    assert!(first.get("content").is_none());
    assert!(first.get("structuredContent").is_none());
    assert_eq!(s(&first, "inputRequests.confirm.method"), "elicitation/create");
    assert_eq!(s(&first, "inputRequests.confirm.params.mode"), "form");
    assert!(s(&first, "inputRequests.confirm.params.message").contains(&layer));
    assert_eq!(
        s(
            &first,
            "inputRequests.confirm.params.requestedSchema.properties.confirm.type"
        ),
        "boolean"
    );
    assert_eq!(
        s(&first, "inputRequests.confirm.params.requestedSchema.required.0"),
        "confirm"
    );
    assert!(
        !(b(
            &first,
            "inputRequests.confirm.params.requestedSchema.additionalProperties"
        ))
    );
    let token = input_required_token(&first);

    // Accepting the elicitation executes delete_layer once.
    let accepted = tool_call_with(
        &mut t.server,
        6,
        "delete_layer",
        args.clone(),
        caps(true, false),
        confirm_extra(&token, accept_responses()),
    );
    let response = find_response(&accepted, 6);
    let result = response_result(&response);
    assert!(!(b(result, "isError")), "{}", response.to_json_string());
    let envelope = structured(&response).clone();
    assert!(b(&envelope, "ok"));
    assert_eq!(n(&envelope, "data.removed.layers"), 1);
    assert_eq!(s(&envelope, "meta.tool"), "delete_layer");
    assert_eq!(layer_count(&mut t.server, 7, &doc), 1);

    // Decline and cancel both reject with CONFIRMATION_DECLINED and execute nothing.
    let layer2 = new_layer(&mut t.server, 10, &doc, "Temp2");
    let args2 = obj(vec![
        ("document_id", doc.clone().into()),
        ("layer_id", layer2.clone().into()),
    ]);
    let challenge = tool_call_one(
        &mut t.server,
        11,
        "delete_layer",
        args2.clone(),
        caps(true, false),
    );
    let token2 = input_required_token(response_result(&challenge));
    for (id, action, expected_reason) in [(12, "decline", "decline"), (13, "cancel", "cancel")] {
        let messages = tool_call_with(
            &mut t.server,
            id,
            "delete_layer",
            args2.clone(),
            caps(true, false),
            confirm_extra(&token2, action_responses(action)),
        );
        let response = find_response(&messages, id);
        let result = response_result(&response);
        assert!(b(result, "isError"));
        let envelope = structured(&response).clone();
        assert_eq!(error_code(&envelope), "CONFIRMATION_DECLINED");
        assert_eq!(s(&envelope, "error.details.reason"), expected_reason);
        assert_eq!(s(&envelope, "meta.tool"), "delete_layer");
        assert!(!(b(&envelope, "error.retryable")));
    }
    // Accept with confirm=false counts as declined.
    let declined_false = tool_call_with(
        &mut t.server,
        14,
        "delete_layer",
        args2.clone(),
        caps(true, false),
        confirm_extra(
            &token2,
            obj(vec![(
                "confirm",
                obj(vec![
                    ("action", "accept".into()),
                    ("content", obj(vec![("confirm", false.into())])),
                ]),
            )]),
        ),
    );
    let envelope = structured(&find_response(&declined_false, 14)).clone();
    assert_eq!(error_code(&envelope), "CONFIRMATION_DECLINED");
    assert_eq!(s(&envelope, "error.details.reason"), "confirm_false");
    assert_eq!(layer_count(&mut t.server, 15, &doc), 2);

    // erase_area is destructive as well: staged first, then accepted.
    let rect = obj(vec![
        ("x", 1.into()),
        ("y", 1.into()),
        ("width", 2.into()),
        ("height", 2.into()),
    ]);
    let before = tool_success(
        &mut t.server,
        16,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer2.clone().into()),
            ("rect", rect.clone()),
            ("filled", true.into()),
            ("color", color("#FF0000FF")),
        ]),
    );
    let revision_after_draw = n(&before, "meta.revision");
    let erase_args = obj(vec![
        ("document_id", doc.clone().into()),
        ("layer_id", layer2.clone().into()),
        ("rect", rect),
    ]);
    let erase_challenge = tool_call_one(
        &mut t.server,
        17,
        "erase_area",
        erase_args.clone(),
        caps(true, false),
    );
    let erase_result = response_result(&erase_challenge).clone();
    assert_eq!(
        s(&erase_result, "inputRequests.confirm.params.message"),
        "Erase pixels in the requested rectangle? This can be undone with Undo."
    );
    let erase_token = input_required_token(&erase_result);
    // Nothing was executed while waiting for confirmation.
    let info = tool_success(
        &mut t.server,
        18,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(n(&info, "data.revision"), revision_after_draw);
    let erase = tool_call_with(
        &mut t.server,
        19,
        "erase_area",
        erase_args,
        caps(true, false),
        confirm_extra(&erase_token, accept_responses()),
    );
    let response = find_response(&erase, 19);
    assert!(!(b(response_result(&response), "isError")));
    let erased = structured(&response).clone();
    assert_eq!(n(&erased, "data.changed.pixels_changed"), 4);
    assert_eq!(n(&erased, "meta.revision"), revision_after_draw + 1);

    // Client without elicitation cannot erase areas either.
    let denied = tool_call_one(
        &mut t.server,
        20,
        "erase_area",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 1.into()),
                    ("height", 1.into()),
                ]),
            ),
        ]),
        caps(false, false),
    );
    let denied_env = structured(&denied).clone();
    assert!(b(response_result(&denied), "isError"));
    assert_eq!(error_code(&denied_env), "NEEDS_CONFIRMATION");

    // Non-destructive tools reject confirmation response parameters.
    let extra = send(
        &mut t.server,
        tools_call_request(
            21,
            "get_document_info",
            obj(vec![("document_id", doc.clone().into())]),
            caps(true, false),
            vec![("requestState", "x.y".into())],
        ),
    );
    let response = find_response(&extra, 21);
    let result = response_result(&response);
    assert!(b(result, "isError"));
    let envelope = structured(&response).clone();
    assert_eq!(error_code(&envelope), "INVALID_ARGUMENT");
    assert_eq!(s(&envelope, "error.details.field"), "requestState");
}

#[test]
fn confirmation_policies_explicit_arg_deny_and_disabled() {
    // ExplicitArg: requires confirm=true in the tool arguments, no elicitation.
    let mut explicit = build_server(
        policy_with(ConfirmationPolicy::ExplicitArg),
        Profile::Artist,
        false,
        |_| {},
    );
    let created = create_document(
        &mut explicit.server,
        1,
        obj(vec![("width", 8.into()), ("height", 8.into())]),
    );
    let doc = s(&created, "data.document_id").to_string();
    let layer = new_layer(&mut explicit.server, 2, &doc, "Temp");
    let base = obj(vec![
        ("document_id", doc.clone().into()),
        ("layer_id", layer.clone().into()),
    ]);
    let missing = tool_error(&mut explicit.server, 3, "delete_layer", base.clone());
    assert_eq!(error_code(&missing), "NEEDS_CONFIRMATION");
    assert_eq!(s(&missing, "error.details.reason"), "confirmation_required");
    assert_eq!(s(&missing, "error.details.operation"), "delete_layer");

    let mut confirmed_args = base;
    if let Some(map) = confirmed_args.as_object_mut() {
        map.insert("confirm".to_string(), JsonValue::Bool(true));
    }
    // Even with elicitation capability present, ExplicitArg must not send MRTR.
    let accepted = tool_call_one(
        &mut explicit.server,
        4,
        "delete_layer",
        confirmed_args,
        caps(true, false),
    );
    let result = response_result(&accepted);
    assert!(!(b(result, "isError")));
    assert_eq!(n(structured(&accepted), "data.removed.layers"), 1);
    assert_eq!(layer_count(&mut explicit.server, 5, &doc), 1);

    // Deny: every destructive call is rejected, confirm=true included.
    let mut deny = build_server(
        policy_with(ConfirmationPolicy::Deny),
        Profile::Artist,
        false,
        |_| {},
    );
    let created = create_document(
        &mut deny.server,
        1,
        obj(vec![("width", 8.into()), ("height", 8.into())]),
    );
    let doc2 = s(&created, "data.document_id").to_string();
    let layer2 = new_layer(&mut deny.server, 2, &doc2, "Temp");
    let denied = tool_error(
        &mut deny.server,
        3,
        "delete_layer",
        obj(vec![
            ("document_id", doc2.clone().into()),
            ("layer_id", layer2.clone().into()),
            ("confirm", true.into()),
        ]),
    );
    assert_eq!(error_code(&denied), "PERMISSION_DENIED");
    assert_eq!(s(&denied, "error.details.reason"), "confirmation_policy_deny");
    assert_eq!(layer_count(&mut deny.server, 4, &doc2), 2);
    let erase_denied = tool_error(
        &mut deny.server,
        5,
        "erase_area",
        obj(vec![
            ("document_id", doc2.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 1.into()),
                    ("height", 1.into()),
                ]),
            ),
        ]),
    );
    assert_eq!(error_code(&erase_denied), "PERMISSION_DENIED");

    // Disabled: destructive tools run without any confirmation prompt.
    let mut disabled = build_server(
        policy_with(ConfirmationPolicy::Disabled),
        Profile::Artist,
        false,
        |_| {},
    );
    let created = create_document(
        &mut disabled.server,
        1,
        obj(vec![("width", 8.into()), ("height", 8.into())]),
    );
    let doc3 = s(&created, "data.document_id").to_string();
    let layer3 = new_layer(&mut disabled.server, 2, &doc3, "Temp");
    let deleted = tool_call_one(
        &mut disabled.server,
        3,
        "delete_layer",
        obj(vec![
            ("document_id", doc3.clone().into()),
            ("layer_id", layer3.into()),
        ]),
        caps(false, false),
    );
    assert!(!(b(response_result(&deleted), "isError")));
    assert_eq!(layer_count(&mut disabled.server, 4, &doc3), 1);
}

#[test]
fn mrtr_state_token_binding_tampering_cross_secret_and_expiry() {
    let mut t = build_server(Policy::for_tests(), Profile::Artist, false, |config| {
        config.confirmation_state_ttl_ms = 1_000;
    });
    let created = create_document(
        &mut t.server,
        1,
        obj(vec![("width", 8.into()), ("height", 8.into())]),
    );
    let doc = s(&created, "data.document_id").to_string();
    let layer_a = new_layer(&mut t.server, 2, &doc, "A");
    let layer_b = new_layer(&mut t.server, 3, &doc, "B");
    let args_a = obj(vec![
        ("document_id", doc.clone().into()),
        ("layer_id", layer_a.clone().into()),
    ]);
    let args_b = obj(vec![
        ("document_id", doc.clone().into()),
        ("layer_id", layer_b.clone().into()),
    ]);

    let first = tool_call_one(
        &mut t.server,
        4,
        "delete_layer",
        args_a.clone(),
        caps(true, false),
    );
    let token_a = input_required_token(response_result(&first));

    // Tampered signature (flip a leading tag character, changing a real byte).
    let (payload_part, tag_part) = token_a.split_once('.').expect("token has two parts");
    let mut tag_chars: Vec<char> = tag_part.chars().collect();
    tag_chars[0] = if tag_chars[0] == 'A' { 'B' } else { 'A' };
    let tampered = format!("{payload_part}.{}", tag_chars.into_iter().collect::<String>());
    let tampered_resp = tool_call_with(
        &mut t.server,
        5,
        "delete_layer",
        args_a.clone(),
        caps(true, false),
        confirm_extra(&tampered, accept_responses()),
    );
    let envelope = structured(&find_response(&tampered_resp, 5)).clone();
    assert_eq!(error_code(&envelope), "CONFIRMATION_STATE_INVALID");
    assert_eq!(s(&envelope, "error.details.reason"), "invalid_signature");

    // Malformed state token.
    let malformed = tool_call_with(
        &mut t.server,
        6,
        "delete_layer",
        args_a.clone(),
        caps(true, false),
        confirm_extra("not-a-token", accept_responses()),
    );
    let envelope = structured(&find_response(&malformed, 6)).clone();
    assert_eq!(error_code(&envelope), "CONFIRMATION_STATE_INVALID");
    assert_eq!(s(&envelope, "error.details.reason"), "malformed_state");

    // Token issued for different arguments.
    let args_mismatch = tool_call_with(
        &mut t.server,
        7,
        "delete_layer",
        args_b.clone(),
        caps(true, false),
        confirm_extra(&token_a, accept_responses()),
    );
    let envelope = structured(&find_response(&args_mismatch, 7)).clone();
    assert_eq!(error_code(&envelope), "CONFIRMATION_STATE_INVALID");
    assert_eq!(s(&envelope, "error.details.reason"), "args_mismatch");

    // Token issued for another tool.
    let tool_mismatch = tool_call_with(
        &mut t.server,
        8,
        "erase_area",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 0.into()),
                    ("y", 0.into()),
                    ("width", 1.into()),
                    ("height", 1.into()),
                ]),
            ),
        ]),
        caps(true, false),
        confirm_extra(&token_a, accept_responses()),
    );
    let envelope = structured(&find_response(&tool_mismatch, 8)).clone();
    assert_eq!(error_code(&envelope), "CONFIRMATION_STATE_INVALID");
    assert_eq!(s(&envelope, "error.details.reason"), "tool_mismatch");

    // Token issued for a different principal (signed with the right secret).
    let other_principal_token = issue_request_state(
        &TEST_SECRET,
        "mcp_viewer",
        "delete_layer",
        &args_a,
        TEST_EPOCH_MS,
        5_000,
        99,
    );
    let principal_mismatch = tool_call_with(
        &mut t.server,
        9,
        "delete_layer",
        args_a.clone(),
        caps(true, false),
        confirm_extra(&other_principal_token, accept_responses()),
    );
    let envelope = structured(&find_response(&principal_mismatch, 9)).clone();
    assert_eq!(error_code(&envelope), "CONFIRMATION_STATE_INVALID");
    assert_eq!(s(&envelope, "error.details.reason"), "principal_mismatch");

    // Missing requestState / missing inputResponses combinations.
    let missing_state = tool_call_with(
        &mut t.server,
        10,
        "delete_layer",
        args_a.clone(),
        caps(true, false),
        vec![("inputResponses", accept_responses())],
    );
    let envelope = structured(&find_response(&missing_state, 10)).clone();
    assert_eq!(error_code(&envelope), "CONFIRMATION_STATE_INVALID");
    assert_eq!(s(&envelope, "error.details.reason"), "missing_request_state");
    let missing_responses = tool_call_with(
        &mut t.server,
        11,
        "delete_layer",
        args_a.clone(),
        caps(true, false),
        vec![("requestState", token_a.clone().into())],
    );
    let envelope = structured(&find_response(&missing_responses, 11)).clone();
    assert_eq!(error_code(&envelope), "CONFIRMATION_STATE_INVALID");
    assert_eq!(s(&envelope, "error.details.reason"), "missing_input_responses");

    // None of the invalid attempts modified the document.
    assert_eq!(layer_count(&mut t.server, 12, &doc), 3);

    // A second server instance with a different secret rejects the token.
    let clock_b = VirtualClock::new(TEST_EPOCH_MS);
    let policy_b = Policy::for_tests();
    let app_b = pixora_app::PixoraApp::with_ports(
        policy_b.clone(),
        Arc::new(clock_b),
        Arc::new(DeterministicIdGenerator::new()),
    );
    let config_b = ServerConfig::new(policy_b)
        .with_profile(Profile::Artist)
        .with_confirmation_state_ttl_ms(1_000);
    let mut server_b = McpServer::with_secret(config_b, app_b, [8u8; 32]);
    let created_b = create_document(
        &mut server_b,
        1,
        obj(vec![("width", 8.into()), ("height", 8.into())]),
    );
    let doc_b = s(&created_b, "data.document_id").to_string();
    let layer_b1 = new_layer(&mut server_b, 2, &doc_b, "A");
    let _layer_b2 = new_layer(&mut server_b, 3, &doc_b, "B");
    assert_eq!(
        (doc_b.as_str(), layer_b1.as_str()),
        (doc.as_str(), layer_a.as_str())
    );
    let cross = tool_call_with(
        &mut server_b,
        4,
        "delete_layer",
        args_a.clone(),
        caps(true, false),
        confirm_extra(&token_a, accept_responses()),
    );
    let envelope = structured(&find_response(&cross, 4)).clone();
    assert_eq!(error_code(&envelope), "CONFIRMATION_STATE_INVALID");
    assert_eq!(s(&envelope, "error.details.reason"), "invalid_signature");

    // Expired token yields a fresh input_required challenge with a new state.
    t.clock.advance_ms(1_001);
    let expired = tool_call_with(
        &mut t.server,
        13,
        "delete_layer",
        args_a.clone(),
        caps(true, false),
        confirm_extra(&token_a, accept_responses()),
    );
    let response = find_response(&expired, 13);
    let result = response_result(&response).clone();
    let fresh_token = input_required_token(&result);
    assert_ne!(fresh_token, token_a);
    // The expired attempt did not delete the layer.
    assert_eq!(layer_count(&mut t.server, 14, &doc), 3);
    // The fresh token works immediately.
    let retried = tool_call_with(
        &mut t.server,
        15,
        "delete_layer",
        args_a.clone(),
        caps(true, false),
        confirm_extra(&fresh_token, accept_responses()),
    );
    let response = find_response(&retried, 15);
    assert!(
        !(b(response_result(&response), "isError")),
        "{}",
        response.to_json_string()
    );
    assert!(b(structured(&response), "ok"));
    assert_eq!(layer_count(&mut t.server, 16, &doc), 2);
}

#[test]
fn confirmation_request_state_is_single_use() {
    let mut t = artist_server();
    let created = create_document(
        &mut t.server,
        1,
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
        ]),
    );
    let doc = s(&created, "data.document_id").to_string();
    let layer = new_layer(&mut t.server, 2, &doc, "Temporary");
    let args = obj(vec![
        ("document_id", doc.clone().into()),
        ("layer_id", layer.clone().into()),
    ]);
    let challenge = tool_call_one(&mut t.server, 3, "delete_layer", args.clone(), caps(true, false));
    let token = input_required_token(response_result(&challenge));

    // First accepted confirmation executes and consumes the nonce.
    let accepted = tool_call_with(
        &mut t.server,
        4,
        "delete_layer",
        args.clone(),
        caps(true, false),
        confirm_extra(&token, accept_responses()),
    );
    let accepted_response = find_response(&accepted, 4);
    let accepted_result = response_result(&accepted_response);
    assert!(
        !(b(accepted_result, "isError")),
        "{}",
        accepted_response.to_json_string()
    );
    assert_eq!(layer_count(&mut t.server, 5, &doc), 1);

    // Replaying the exact same confirmed request is rejected and executes nothing.
    let replay = tool_call_with(
        &mut t.server,
        6,
        "delete_layer",
        args.clone(),
        caps(true, false),
        confirm_extra(&token, accept_responses()),
    );
    let replay_response = find_response(&replay, 6);
    let replay_result = response_result(&replay_response);
    assert!(b(replay_result, "isError"));
    let envelope = structured(&replay_response).clone();
    assert_eq!(error_code(&envelope), "CONFIRMATION_STATE_INVALID");
    assert_eq!(s(&envelope, "error.details.reason"), "replayed_state");
    assert_eq!(layer_count(&mut t.server, 7, &doc), 1);

    // A fresh challenge gets a new nonce and remains usable once.
    let layer2 = new_layer(&mut t.server, 8, &doc, "Temporary 2");
    let args2 = obj(vec![
        ("document_id", doc.clone().into()),
        ("layer_id", layer2.into()),
    ]);
    let fresh_challenge = tool_call_one(&mut t.server, 9, "delete_layer", args2.clone(), caps(true, false));
    let fresh_token = input_required_token(response_result(&fresh_challenge));
    assert_ne!(fresh_token, token);
    let fresh = tool_call_with(
        &mut t.server,
        10,
        "delete_layer",
        args2,
        caps(true, false),
        confirm_extra(&fresh_token, accept_responses()),
    );
    assert!(!(b(response_result(&find_response(&fresh, 10)), "isError")));
    assert_eq!(layer_count(&mut t.server, 11, &doc), 1);
}

#[test]
fn lease_ownership_idempotency_revisions_and_plan_rollback() {
    let mut t = artist_server();
    let created = create_document(
        &mut t.server,
        1,
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
        ]),
    );
    let doc = s(&created, "data.document_id").to_string();
    let layer = s(&created, "data.layer_id").to_string();

    // UI starts a transaction and holds the document write-lease.
    let ui = Principal::ui("user-1");
    let ui_options = CallOptions::new(ui.clone());
    let ui_begin = t.server.app_mut().execute(
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "UI edit".into()),
        ]),
        &ui_options,
    );
    assert!(b(&ui_begin, "ok"));
    let ui_tx = s(&ui_begin, "data.transaction_id").to_string();

    let blocked = tool_error(
        &mut t.server,
        2,
        "begin_transaction",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(error_code(&blocked), "WRITE_LEASE_HELD");
    assert!(b(&blocked, "error.retryable"));
    assert_eq!(s(&blocked, "error.details.holder.kind"), "ui");
    assert_eq!(s(&blocked, "error.details.conflicting_transaction_id"), ui_tx);
    assert_eq!(s(&blocked, "meta.tool"), "begin_transaction");

    let blocked_draw = tool_error(
        &mut t.server,
        3,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FF0000FF")),
        ]),
    );
    assert_eq!(error_code(&blocked_draw), "WRITE_LEASE_HELD");
    assert_eq!(s(&blocked_draw, "error.details.holder.kind"), "ui");

    let foreign_tx = tool_error(
        &mut t.server,
        4,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", ui_tx.clone().into()),
            ("layer_id", layer.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FF0000FF")),
        ]),
    );
    assert_eq!(error_code(&foreign_tx), "TRANSACTION_NOT_OWNER");

    // UI releases the lease; MCP can now edit.
    let revoked = t.server.app_mut().execute(
        "revoke_write_lease",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("reason", "test takeover".into()),
        ]),
        &ui_options,
    );
    assert!(b(&revoked, "ok"));
    let pixel = tool_success(
        &mut t.server,
        5,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#FF0000FF")),
        ]),
    );
    assert_eq!(n(&pixel, "data.changed.pixels_changed"), 1);
    let rev_after_draw = n(&pixel, "meta.revision");
    assert!(rev_after_draw >= 2);

    // Failed attempt with a stale expected_revision is retryable and changes nothing.
    let stale = tool_error(
        &mut t.server,
        6,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("x", 1.into()),
            ("y", 0.into()),
            ("color", color("#00FF00FF")),
            ("expected_revision", 1.into()),
        ]),
    );
    assert_eq!(error_code(&stale), "REVISION_CONFLICT");
    assert!(b(&stale, "error.retryable"));
    assert_eq!(n(&stale, "error.details.current_revision"), rev_after_draw);
    assert_eq!(n(&stale, "error.details.expected_revision"), 1);

    // Correct expected_revision succeeds.
    let fresh = tool_success(
        &mut t.server,
        7,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("x", 1.into()),
            ("y", 0.into()),
            ("color", color("#00FF00FF")),
            ("expected_revision", rev_after_draw.into()),
        ]),
    );
    let rev_after_fresh = n(&fresh, "meta.revision");
    assert_eq!(rev_after_fresh, rev_after_draw + 1);

    // Idempotency: identical retry replays the stored envelope, changed args conflict.
    let idem_args = obj(vec![
        ("document_id", doc.clone().into()),
        ("layer_id", layer.clone().into()),
        ("x", 2.into()),
        ("y", 2.into()),
        ("color", color("#0000FFFF")),
        ("idempotency_key", "mcp-idem-1".into()),
    ]);
    let first = tool_success(&mut t.server, 8, "draw_pixel", idem_args.clone());
    let replay = tool_success(&mut t.server, 9, "draw_pixel", idem_args.clone());
    assert_eq!(replay, first, "idempotent replay must equal original result");
    assert_eq!(s(&replay, "meta.request_id"), s(&first, "meta.request_id"));
    let mut conflicting = idem_args;
    if let Some(map) = conflicting.as_object_mut() {
        map.insert("x".to_string(), JsonValue::Int(3));
    }
    let conflict = tool_error(&mut t.server, 10, "draw_pixel", conflicting);
    assert_eq!(error_code(&conflict), "IDEMPOTENCY_CONFLICT");
    assert_eq!(
        s(&conflict, "meta.tool"),
        "draw_pixel",
        "{}",
        conflict.to_json_string()
    );
    assert_eq!(s(&conflict, "error.details.operation"), "draw_pixel");
    assert_eq!(s(&conflict, "error.details.idempotency_key"), "mcp-idem-1");
    let info = tool_success(
        &mut t.server,
        11,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
    );
    let rev_before_plans = n(&info, "data.revision");

    // apply_operations atomic default: one failure rolls back the whole plan.
    let failing_plan = obj(vec![
        ("document_id", doc.clone().into()),
        (
            "operations",
            JsonValue::array([
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("x", 4.into()),
                            ("y", 4.into()),
                            ("color", color("#FFFF00FF")),
                        ]),
                    ),
                ]),
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("x", 999.into()),
                            ("y", 4.into()),
                            ("color", color("#FFFF00FF")),
                        ]),
                    ),
                ]),
            ]),
        ),
    ]);
    let failed_plan = tool_error(&mut t.server, 12, "apply_operations", failing_plan);
    assert_eq!(error_code(&failed_plan), "OUT_OF_BOUNDS");
    assert_eq!(n(&failed_plan, "error.details.operation_index"), 1);
    assert_eq!(n(&failed_plan, "error.details.completed_count"), 1);
    assert!(b(&failed_plan, "error.details.rolled_back"));
    assert_eq!(s(&failed_plan, "error.details.op"), "draw_pixel");
    assert_eq!(s(&failed_plan, "error.details.document_id"), doc);
    let after_failed = tool_success(
        &mut t.server,
        13,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
    );
    assert_eq!(n(&after_failed, "data.revision"), rev_before_plans);

    // The lease was released on rollback, so MCP can start another transaction.
    let tx = tool_success(
        &mut t.server,
        14,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("label", "rollback me".into()),
        ]),
    );
    let tx_id = s(&tx, "data.transaction_id").to_string();
    let staged = tool_success(
        &mut t.server,
        15,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx_id.clone().into()),
            ("x", 5.into()),
            ("y", 5.into()),
            ("color", color("#FFFFFFFF")),
        ]),
    );
    assert_eq!(s(&staged, "meta.transaction_id"), tx_id);
    let rolled_back = tool_success(
        &mut t.server,
        16,
        "rollback_transaction",
        obj(vec![("transaction_id", tx_id.clone().into())]),
    );
    assert!(b(&rolled_back, "data.rolled_back"));
    assert_eq!(n(&rolled_back, "data.revision"), rev_before_plans);
    let after_rollback = tool_error(
        &mut t.server,
        17,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx_id.clone().into()),
            ("x", 6.into()),
            ("y", 6.into()),
            ("color", color("#FFFFFFFF")),
        ]),
    );
    assert_eq!(error_code(&after_rollback), "CONFLICT");
    assert_eq!(s(&after_rollback, "error.details.state"), "rolled_back");
    let idempotent_rollback = tool_success(
        &mut t.server,
        18,
        "rollback_transaction",
        obj(vec![("transaction_id", tx_id.into())]),
    );
    assert!(b(&idempotent_rollback, "data.rolled_back"));

    // Atomic success: both operations apply and create one Undo entry.
    let good_plan = obj(vec![
        ("document_id", doc.clone().into()),
        ("label", "two pixels".into()),
        (
            "operations",
            JsonValue::array([
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("x", 4.into()),
                            ("y", 4.into()),
                            ("color", color("#FFFF00FF")),
                        ]),
                    ),
                ]),
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("x", 5.into()),
                            ("y", 4.into()),
                            ("color", color("#00FFFFFF")),
                        ]),
                    ),
                ]),
            ]),
        ),
    ]);
    let applied = tool_success(&mut t.server, 19, "apply_operations", good_plan);
    assert!(b(&applied, "data.atomic"));
    assert_eq!(n(&applied, "data.completed"), 2);
    assert_eq!(n(&applied, "data.failed_count"), 0);
    assert!(b(&applied, "data.results.0.ok"));
    assert!(b(&applied, "data.results.1.ok"));
    assert!(s(&applied, "data.undo_entry_id").starts_with("undo_"));
    let rev_after_atomic = n(&applied, "data.revision");
    assert_eq!(rev_after_atomic, rev_before_plans + 1);

    // Non-atomic: stop_on_error=true stops after the first failure.
    let mixed_plan = obj(vec![
        ("document_id", doc.clone().into()),
        ("atomic", false.into()),
        (
            "operations",
            JsonValue::array([
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("x", 0.into()),
                            ("y", 7.into()),
                            ("color", color("#FF00FFFF")),
                        ]),
                    ),
                ]),
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("x", 999.into()),
                            ("y", 7.into()),
                            ("color", color("#FF00FFFF")),
                        ]),
                    ),
                ]),
                obj(vec![
                    ("op", "draw_pixel".into()),
                    (
                        "params",
                        obj(vec![
                            ("x", 1.into()),
                            ("y", 7.into()),
                            ("color", color("#FF00FFFF")),
                        ]),
                    ),
                ]),
            ]),
        ),
    ]);
    let partial = tool_success(&mut t.server, 20, "apply_operations", mixed_plan.clone());
    assert!(!(b(&partial, "data.atomic")));
    assert_eq!(n(&partial, "data.completed"), 1);
    assert_eq!(n(&partial, "data.failed_count"), 1);
    let results = resolve(&partial, "data.results").as_array().expect("results");
    assert_eq!(results.len(), 2);
    assert!(b(&results[0], "ok"));
    assert!(!(b(&results[1], "ok")));
    assert_eq!(s(&results[1], "error.code"), "OUT_OF_BOUNDS");
    assert_eq!(n(&results[1], "error.operation_index"), 1);
    assert_eq!(n(&partial, "data.results.1.index"), 1);
    assert!(!(b(&partial, "data.results.0.data.no_change")));
    assert_eq!(n(&partial, "data.revision"), rev_after_atomic + 1);

    // Non-atomic with stop_on_error=false continues after failures.
    let mut continue_plan = mixed_plan;
    if let Some(map) = continue_plan.as_object_mut() {
        map.insert("stop_on_error".to_string(), JsonValue::Bool(false));
    }
    let continued = tool_success(&mut t.server, 21, "apply_operations", continue_plan);
    assert_eq!(n(&continued, "data.completed"), 2);
    assert_eq!(n(&continued, "data.failed_count"), 1);
    assert_eq!(
        resolve(&continued, "data.results")
            .as_array()
            .map(|items| items.len()),
        Some(3)
    );
    assert_eq!(n(&continued, "data.results.2.index"), 2);
    assert!(b(&continued, "data.results.2.ok"));
}
