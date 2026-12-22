//! Stage 2 MCP tests: unified permission registry parity, adapter security
//! audit events (scope denial, confirmation decisions, rate limits) and
//! absence of audit/lease escalation scopes in MCP profiles.

mod common;

use common::*;
use pixora_app::{operation_spec, scope, JsonValue, Policy};
use pixora_mcp::catalog::catalog;
use pixora_mcp::{Profile, ServerConfig};

fn input_required_token(result: &JsonValue) -> String {
    assert_eq!(
        s(result, "resultType"),
        "input_required",
        "expected input_required: {}",
        result.to_json_string()
    );
    let token = s(result, "requestState").to_string();
    assert!(token.contains('.'), "requestState must be signed");
    token
}

fn audit_json(server: &pixora_mcp::McpServer) -> Vec<JsonValue> {
    server
        .app()
        .audit_records()
        .iter()
        .map(|record| record.to_json())
        .collect()
}

#[test]
fn catalog_permission_metadata_comes_from_registry() {
    let tools = catalog();
    assert_eq!(tools.len(), 68);
    let mut names = std::collections::BTreeSet::new();
    for tool in &tools {
        assert!(names.insert(tool.name), "duplicate tool {}", tool.name);
        let spec = operation_spec(tool.name)
            .unwrap_or_else(|| panic!("tool {} missing from operation registry", tool.name));
        assert_eq!(tool.read_only, spec.read_only, "read_only {}", tool.name);
        assert_eq!(tool.destructive, spec.destructive, "destructive {}", tool.name);
        assert_eq!(tool.required_scopes(), Some(spec.required_scopes));
        assert!(!spec.required_scopes.is_empty());
        assert!(!spec.required_scopes.contains(&scope::LEASE_REVOKE));
        assert!(!spec.required_scopes.contains(&scope::AUDIT_READ));
    }

    let policy = Policy::for_tests();
    let viewer = ServerConfig::new(policy.clone())
        .with_profile(Profile::Viewer)
        .principal();
    let editor = ServerConfig::new(policy.clone())
        .with_profile(Profile::Editor)
        .principal();
    let exporter = ServerConfig::new(policy.clone())
        .with_profile(Profile::Exporter)
        .principal();
    let admin = ServerConfig::new(policy.clone())
        .with_profile(Profile::Admin)
        .principal();
    let read_only = ServerConfig::new(policy)
        .with_profile(Profile::Editor)
        .with_read_only(true)
        .principal();
    let visible =
        |principal: &pixora_app::Principal| tools.iter().filter(|tool| tool.allowed_for(principal)).count();
    assert_eq!(visible(&viewer), 19);
    assert_eq!(visible(&editor), 68);
    assert_eq!(visible(&exporter), 24);
    assert_eq!(visible(&admin), 68);
    assert_eq!(visible(&read_only), 19);
    for principal in [&viewer, &editor, &exporter, &admin, &read_only] {
        assert!(!principal.has_scope(scope::LEASE_REVOKE));
        assert!(!principal.has_scope(scope::AUDIT_READ));
    }
}

#[test]
fn adapter_audit_records_scope_denial_confirmation_and_rate_limit() {
    let mut viewer = viewer_server();
    let denied = tool_error(
        &mut viewer.server,
        1,
        "draw_pixel",
        obj(vec![
            ("document_id", "doc_missing".into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("color", color("#123456FF")),
        ]),
    );
    assert_eq!(error_code(&denied), "READ_ONLY_PRINCIPAL");
    let records = audit_json(&viewer.server);
    let last = records.last().expect("scope denial audit record");
    assert_eq!(s(last, "category"), "authorization");
    assert_eq!(s(last, "operation"), "draw_pixel");
    assert_eq!(s(last, "principal_id"), "mcp_viewer");
    assert_eq!(s(last, "principal_kind"), "mcp");
    assert_eq!(s(last, "outcome"), "denied");
    assert_eq!(s(last, "error_code"), "READ_ONLY_PRINCIPAL");
    assert_eq!(s(last, "decision"), "scope_denied");
    assert_eq!(s(last, "args_digest").len(), 64);
    assert!(!last.to_json_string().contains("#123456FF"));

    // Unknown tools are denied and audited without dispatching anything.
    let unknown = tool_call_one(
        &mut viewer.server,
        2,
        "no_such_tool",
        obj(vec![]),
        caps(true, false),
    );
    assert_rpc_error(&unknown, -32602);
    let last = audit_json(&viewer.server).pop().unwrap();
    assert_eq!(s(&last, "category"), "authorization");
    assert_eq!(s(&last, "operation"), "no_such_tool");
    assert_eq!(s(&last, "outcome"), "denied");
    assert_eq!(s(&last, "decision"), "unknown_tool");

    let mut artist = artist_server();
    let created = create_document(
        &mut artist.server,
        1,
        obj(vec![
            ("width", 8.into()),
            ("height", 8.into()),
            ("color_mode", "rgba".into()),
        ]),
    );
    let doc = s(&created, "data.document_id").to_string();
    let layer = tool_success(
        &mut artist.server,
        2,
        "create_layer",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "Layer".into()),
        ]),
    );
    let layer_id = s(&layer, "data.layer_id").to_string();
    let args = obj(vec![
        ("document_id", doc.clone().into()),
        ("layer_id", layer_id.clone().into()),
    ]);

    let challenge = tool_call_one(
        &mut artist.server,
        3,
        "delete_layer",
        args.clone(),
        caps(true, false),
    );
    let token = input_required_token(response_result(&challenge));
    let last = audit_json(&artist.server).pop().unwrap();
    assert_eq!(s(&last, "category"), "confirmation");
    assert_eq!(s(&last, "operation"), "delete_layer");
    assert_eq!(s(&last, "outcome"), "ok");
    assert_eq!(s(&last, "decision"), "needs_confirmation");

    let decline_responses = obj(vec![("confirm", obj(vec![("action", "decline".into())]))]);
    let declined = tool_call_with(
        &mut artist.server,
        4,
        "delete_layer",
        args.clone(),
        caps(true, false),
        vec![
            ("requestState", token.clone().into()),
            ("inputResponses", decline_responses),
        ],
    );
    let declined_response = find_response(&declined, 4);
    let declined_envelope = structured(&declined_response).clone();
    assert_eq!(error_code(&declined_envelope), "CONFIRMATION_DECLINED");
    let last = audit_json(&artist.server).pop().unwrap();
    assert_eq!(s(&last, "category"), "confirmation");
    assert_eq!(s(&last, "outcome"), "denied");
    assert_eq!(s(&last, "error_code"), "CONFIRMATION_DECLINED");
    assert_eq!(s(&last, "decision"), "decline");

    // decline does not consume the nonce: the same token can be accepted once.
    let accept_responses = obj(vec![(
        "confirm",
        obj(vec![
            ("action", "accept".into()),
            ("content", obj(vec![("confirm", true.into())])),
        ]),
    )]);
    let accepted = tool_call_with(
        &mut artist.server,
        5,
        "delete_layer",
        args.clone(),
        caps(true, false),
        vec![
            ("requestState", token.clone().into()),
            ("inputResponses", accept_responses.clone()),
        ],
    );
    let accepted_response = find_response(&accepted, 5);
    assert!(!b(response_result(&accepted_response), "isError"));
    let records = audit_json(&artist.server);
    assert!(records.iter().any(|record| {
        s(record, "category") == "confirmation"
            && s(record, "operation") == "delete_layer"
            && s(record, "decision") == "accept"
            && s(record, "outcome") == "ok"
    }));
    assert!(records.iter().any(|record| {
        s(record, "category") == "api_call"
            && s(record, "operation") == "delete_layer"
            && s(record, "outcome") == "ok"
    }));

    // Replay of the accepted confirmation is rejected and audited.
    let replayed = tool_call_with(
        &mut artist.server,
        6,
        "delete_layer",
        args,
        caps(true, false),
        vec![
            ("requestState", token.into()),
            ("inputResponses", accept_responses),
        ],
    );
    let replayed_response = find_response(&replayed, 6);
    let replayed_envelope = structured(&replayed_response).clone();
    assert_eq!(error_code(&replayed_envelope), "CONFIRMATION_STATE_INVALID");
    assert_eq!(s(&replayed_envelope, "error.details.reason"), "replayed_state");
    let last = audit_json(&artist.server).pop().unwrap();
    assert_eq!(s(&last, "category"), "confirmation");
    assert_eq!(s(&last, "operation"), "delete_layer");
    assert_eq!(s(&last, "outcome"), "denied");
    assert_eq!(s(&last, "error_code"), "CONFIRMATION_STATE_INVALID");
    assert_eq!(s(&last, "decision"), "replayed_state");

    // Category rate limit denial is audited as a policy event.
    let mut limited = build_server(Policy::for_tests(), Profile::Artist, false, |config| {
        config.policy.rate_limit.mutations_per_minute = 1;
    });
    tool_success(
        &mut limited.server,
        1,
        "create_document",
        obj(vec![("width", 4.into()), ("height", 4.into())]),
    );
    let rate_error = tool_error(
        &mut limited.server,
        2,
        "create_document",
        obj(vec![("width", 4.into()), ("height", 4.into())]),
    );
    assert_eq!(error_code(&rate_error), "RATE_LIMITED");
    let last = audit_json(&limited.server).pop().unwrap();
    assert_eq!(s(&last, "category"), "policy");
    assert_eq!(s(&last, "operation"), "create_document");
    assert_eq!(s(&last, "outcome"), "denied");
    assert_eq!(s(&last, "error_code"), "RATE_LIMITED");
    assert_eq!(s(&last, "decision"), "rate_limited");
}
