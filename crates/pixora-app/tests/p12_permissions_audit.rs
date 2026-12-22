//! Stage 2 permission registry and audit tests: fail-closed scope gate,
//! audit:read access control, audit record fields/digests, adapter security
//! events and bounded audit retention.

mod common;

use common::*;
use pixora_app::{
    all_operations, operation_spec, scope, AuditEvent, CallOptions, JsonValue, OriginMeta, Principal,
    AUDIT_LOG_CAPACITY,
};

fn audit_flag(record: &JsonValue) -> &str {
    record.get("decision").and_then(JsonValue::as_str).unwrap_or("")
}

#[test]
fn registry_gate_and_audit_access_are_fail_closed() {
    let mut t = test_app();
    let operations = all_operations();
    assert_eq!(operations.len(), 126);
    assert_eq!(
        operations
            .iter()
            .map(|spec| spec.name)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        operations.len()
    );
    assert!(operation_spec("draw_pixels").is_some());
    assert!(operation_spec("transform_region").is_some());
    assert!(operation_spec("get_audit_log").is_some_and(|spec| spec.required_scopes == [scope::AUDIT_READ]));

    // Capabilities come from the same registry/scopes.
    let capabilities = assert_ok(&call(&mut t.app, "get_capabilities", obj(vec![]), &ui())).clone();
    let listed_ops = capabilities
        .get("operations")
        .and_then(JsonValue::as_array)
        .expect("operations");
    assert_eq!(listed_ops.len(), operations.len());
    let listed_scopes = capabilities
        .get("scopes")
        .and_then(JsonValue::as_array)
        .expect("scopes");
    assert!(listed_scopes
        .iter()
        .any(|value| value.as_str() == Some(scope::AUDIT_READ)));
    assert!(listed_ops
        .iter()
        .any(|value| value.as_str() == Some("draw_pixels")));
    assert!(listed_ops
        .iter()
        .any(|value| value.as_str() == Some("transform_region")));

    // Unknown operations fail closed before any dispatch.
    let unknown = call(&mut t.app, "not_a_real_operation", obj(vec![]), &ui());
    assert_err(&unknown, "UNSUPPORTED_OPERATION");

    // No scopes: read and write operations are denied.
    let no_scopes = Principal::mcp("nobody").with_scopes(Vec::<String>::new());
    assert_err(
        &call(&mut t.app, "get_document_info", obj(vec![]), &no_scopes),
        "PERMISSION_DENIED",
    );
    assert_err(
        &call(
            &mut t.app,
            "create_document",
            obj(vec![("width", 4.into()), ("height", 4.into())]),
            &no_scopes,
        ),
        "PERMISSION_DENIED",
    );

    let created = assert_ok(&call(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 4.into()),
            ("height", 4.into()),
            ("color_mode", "rgba".into()),
        ]),
        &ui(),
    ))
    .clone();
    let doc = s(&created, "document_id").to_string();

    // Read-only MCP profile is rejected for mutations, takeover and audit.
    assert_err(
        &call(
            &mut t.app,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("x", 0.into()),
                ("y", 0.into()),
                ("color", color("#FF0000FF")),
            ]),
            &read_only(),
        ),
        "READ_ONLY_PRINCIPAL",
    );
    assert_err(
        &call(
            &mut t.app,
            "revoke_write_lease",
            obj(vec![("document_id", doc.clone().into())]),
            &mcp(),
        ),
        "PERMISSION_DENIED",
    );
    assert_err(
        &call(&mut t.app, "get_audit_log", obj(vec![]), &mcp()),
        "PERMISSION_DENIED",
    );
    assert_err(
        &call(&mut t.app, "get_audit_log", obj(vec![]), &read_only()),
        "PERMISSION_DENIED",
    );

    // UI principal holds audit:read and sees all records, including the denied calls.
    let audit = assert_ok(&call(
        &mut t.app,
        "get_audit_log",
        obj(vec![("limit", 50.into())]),
        &ui(),
    ))
    .clone();
    let records = audit
        .get("records")
        .and_then(JsonValue::as_array)
        .expect("records");
    let denied_audit = records
        .iter()
        .find(|record| {
            record.get("operation").and_then(JsonValue::as_str) == Some("get_audit_log")
                && record.get("principal_id").and_then(JsonValue::as_str) == Some("agent-1")
                && record.get("outcome").and_then(JsonValue::as_str) == Some("error")
        })
        .expect("denied get_audit_log audit record");
    assert_eq!(s(denied_audit, "error_code"), "PERMISSION_DENIED");
    assert_eq!(s(denied_audit, "principal_kind"), "mcp");
    assert_eq!(s(denied_audit, "category"), "api_call");
    assert!(denied_audit
        .get("args_digest")
        .and_then(JsonValue::as_str)
        .is_some_and(|digest| digest.len() == 64));
    assert!(records.iter().any(|record| {
        record.get("operation").and_then(JsonValue::as_str) == Some("revoke_write_lease")
            && record.get("error_code").and_then(JsonValue::as_str) == Some("PERMISSION_DENIED")
    }));
}

#[test]
fn api_audit_records_digest_origin_revision_and_do_not_leak_args() {
    let mut t = test_app();
    let mut options = CallOptions::new(ui());
    options.origin = OriginMeta {
        agent: Some("audit-agent/1.0".into()),
        task_id: None,
        correlation_id: Some("corr-42".into()),
    };
    let secret_title = "AUDIT_SECRET_TITLE_9f3b2c";
    let first = assert_ok(&call_opts(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 4.into()),
            ("height", 4.into()),
            ("color_mode", "rgba".into()),
            ("name", secret_title.into()),
        ]),
        &options,
    ))
    .clone();
    let doc = s(&first, "document_id").to_string();
    let first_record = t.app.audit_records().last().expect("audit record").clone();
    let first_json = first_record.to_json();
    assert_eq!(s(&first_json, "principal_id"), "user-1");
    assert_eq!(s(&first_json, "principal_kind"), "ui");
    assert_eq!(s(&first_json, "principal_display_name"), "Artist");
    assert_eq!(s(&first_json, "category"), "api_call");
    assert_eq!(s(&first_json, "operation"), "create_document");
    assert_eq!(s(&first_json, "outcome"), "ok");
    assert_eq!(s(&first_json, "origin.agent"), "audit-agent/1.0");
    assert_eq!(s(&first_json, "origin.correlation_id"), "corr-42");
    assert_eq!(n(&first_json, "revision"), 1);
    assert_eq!(s(&first_json, "document_id"), doc.as_str());
    assert!(first_json
        .get("duration_ms")
        .and_then(JsonValue::as_i64)
        .is_some());
    let first_digest = s(&first_json, "args_digest").to_string();
    assert_eq!(first_digest.len(), 64);
    assert!(first_digest.chars().all(|ch| ch.is_ascii_hexdigit()));
    let record_text = first_json.to_json_string();
    assert!(
        !record_text.contains(secret_title),
        "raw document title leaked into audit record: {record_text}"
    );

    // Same canonical args -> same digest; changed args -> different digest.
    assert_ok(&call_opts(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 4.into()),
            ("height", 4.into()),
            ("color_mode", "rgba".into()),
            ("name", secret_title.into()),
        ]),
        &options,
    ));
    let same_digest = s(&t.app.audit_records().last().unwrap().to_json(), "args_digest").to_string();
    assert_eq!(same_digest, first_digest);
    assert_ok(&call_opts(
        &mut t.app,
        "create_document",
        obj(vec![
            ("width", 5.into()),
            ("height", 4.into()),
            ("color_mode", "rgba".into()),
            ("name", secret_title.into()),
        ]),
        &options,
    ));
    let other_digest = s(&t.app.audit_records().last().unwrap().to_json(), "args_digest").to_string();
    assert_ne!(other_digest, first_digest);

    // Failed call still records digest, principal, fallback document id and error.
    let denied = call(
        &mut t.app,
        "get_document_info",
        obj(vec![("document_id", doc.clone().into())]),
        &no_scopes_placeholder(),
    );
    assert_err(&denied, "PERMISSION_DENIED");
    let denied_json = t.app.audit_records().last().unwrap().to_json();
    assert_eq!(s(&denied_json, "outcome"), "error");
    assert_eq!(s(&denied_json, "error_code"), "PERMISSION_DENIED");
    assert_eq!(s(&denied_json, "document_id"), doc.as_str());
    assert_eq!(s(&denied_json, "principal_id"), "nobody");
    assert_eq!(s(&denied_json, "args_digest").len(), 64);
    assert!(denied_json.get("origin").is_none());
}

fn no_scopes_placeholder() -> Principal {
    Principal::mcp("nobody").with_scopes(Vec::<String>::new())
}

#[test]
fn adapter_audit_events_are_recorded_and_capacity_is_bounded() {
    let mut t = test_app();
    let principal = Principal::mcp("mcp_viewer").with_display_name("pixora-mcp (profile: viewer)");
    let digest = "a".repeat(64);
    t.app.record_audit_event(
        &principal,
        &AuditEvent {
            category: "authorization".into(),
            operation: "draw_pixel".into(),
            request_id: "req_mcp_000001".into(),
            origin: OriginMeta {
                agent: Some("test-agent/1.0".into()),
                task_id: None,
                correlation_id: Some("mcp:7".into()),
            },
            args_digest: Some(digest.clone()),
            outcome: "denied".into(),
            error_code: Some("READ_ONLY_PRINCIPAL".into()),
            decision: Some("scope_denied".into()),
            duration_ms: 7,
            document_id: Some("doc_000001".into()),
            transaction_id: None,
            task_id: None,
        },
    );
    let record = t.app.audit_records().last().unwrap().to_json();
    assert_eq!(s(&record, "principal_id"), "mcp_viewer");
    assert_eq!(s(&record, "principal_kind"), "mcp");
    assert_eq!(s(&record, "category"), "authorization");
    assert_eq!(s(&record, "operation"), "draw_pixel");
    assert_eq!(s(&record, "request_id"), "req_mcp_000001");
    assert_eq!(s(&record, "outcome"), "denied");
    assert_eq!(s(&record, "error_code"), "READ_ONLY_PRINCIPAL");
    assert_eq!(audit_flag(&record), "scope_denied");
    assert_eq!(s(&record, "args_digest"), digest);
    assert_eq!(s(&record, "origin.agent"), "test-agent/1.0");
    assert_eq!(n(&record, "duration_ms"), 7);
    assert_eq!(s(&record, "document_id"), "doc_000001");

    // Control characters are stripped and bounded lengths enforced.
    t.app.record_audit_event(
        &principal,
        &AuditEvent {
            category: "policy\n".into(),
            operation: format!("{}\u{0007}", "x".repeat(200)),
            request_id: "req\nbad".into(),
            outcome: "denied".into(),
            ..AuditEvent::default()
        },
    );
    let bounded = t.app.audit_records().last().unwrap().to_json();
    assert_eq!(s(&bounded, "category"), "policy");
    assert_eq!(s(&bounded, "operation").chars().count(), 128);
    assert_eq!(s(&bounded, "request_id"), "reqbad");

    // Audit retention is bounded; oldest records are dropped first.
    let before = t.app.audit_records().len();
    for index in 0..AUDIT_LOG_CAPACITY + 5 {
        t.app.record_audit_event(
            &principal,
            &AuditEvent {
                category: "policy".into(),
                operation: "rate_limited".into(),
                request_id: format!("r{index}"),
                outcome: "denied".into(),
                ..AuditEvent::default()
            },
        );
    }
    let records = t.app.audit_records();
    assert_eq!(records.len(), AUDIT_LOG_CAPACITY);
    assert!(records.len() >= before);
    assert_eq!(
        records.last().unwrap().request_id,
        format!("r{}", AUDIT_LOG_CAPACITY + 4)
    );
}
