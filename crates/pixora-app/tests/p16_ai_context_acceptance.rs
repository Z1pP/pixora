//! Stage 7 acceptance/hardening tests for the AI Context + operation planner
//! contract: deterministic budget matrix, malformed plan/guard fault matrix
//! with side-effect checks, transaction expiry, and two-phase concurrency.

mod common;

use std::thread;

use common::*;
use pixora_app::{CallOptions, PixoraApp};
use pixora_core::util::JsonValue;

type GuardCase<'a> = (&'a str, Vec<(&'a str, JsonValue)>, Option<&'a str>);

const CONTEXT_SECTIONS: [&str; 12] = [
    "document",
    "animation",
    "layers",
    "frames",
    "tags",
    "palette",
    "selection",
    "history",
    "lease",
    "editing_context",
    "cels",
    "analysis",
];

fn context_call(app: &mut PixoraApp, doc: &str, extra: Vec<(&str, JsonValue)>) -> JsonValue {
    let mut params = vec![("document_id", doc.into())];
    params.extend(extra);
    call(app, "get_document_context", obj(params), &ui())
}

fn context_ok(app: &mut PixoraApp, doc: &str, extra: Vec<(&str, JsonValue)>) -> JsonValue {
    let response = context_call(app, doc, extra);
    assert_ok(&response).clone()
}

fn draw_op(layer: &str, frame: &str, x: i64, y: i64, hex: &str) -> JsonValue {
    obj(vec![
        ("op", "draw_pixel".into()),
        (
            "params",
            obj(vec![
                ("layer_id", layer.into()),
                ("frame_id", frame.into()),
                ("x", x.into()),
                ("y", y.into()),
                ("color", color(hex)),
            ]),
        ),
    ])
}

fn rename_op(layer: &str, name: &str) -> JsonValue {
    obj(vec![
        ("op", "rename_layer".into()),
        (
            "params",
            obj(vec![("layer_id", layer.into()), ("name", name.into())]),
        ),
    ])
}

fn rich_document(app: &mut PixoraApp) -> (String, String, String, String, String) {
    let (doc, layer, frame) = create_rgba(app, 16, 16);
    for (x, y, hex) in [
        (1, 1, "#FF0000"),
        (2, 2, "#00FF00"),
        (3, 3, "#0000FF"),
        (4, 4, "#11223380"),
    ] {
        assert_ok(&call(
            app,
            "draw_pixel",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("layer_id", layer.clone().into()),
                ("frame_id", frame.clone().into()),
                ("x", x.into()),
                ("y", y.into()),
                ("color", color(hex)),
            ]),
            &ui(),
        ));
    }
    let extra_layer = s(
        assert_ok(&call(
            app,
            "create_layer",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("name", "Overlay".into()),
            ]),
            &ui(),
        )),
        "layer_id",
    )
    .to_string();
    assert_ok(&call(
        app,
        "draw_line",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", extra_layer.clone().into()),
            ("frame_id", frame.clone().into()),
            ("from", point(0, 10)),
            ("to", point(12, 10)),
            ("color", color("#FFAA00")),
        ]),
        &ui(),
    ));
    let frame2 = s(
        assert_ok(&call(
            app,
            "create_frame",
            obj(vec![
                ("document_id", doc.clone().into()),
                ("at_index", 1.into()),
                ("duration_ms", 90.into()),
            ]),
            &ui(),
        )),
        "frame_id",
    )
    .to_string();
    assert_ok(&call(
        app,
        "draw_rectangle",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", extra_layer.clone().into()),
            ("frame_id", frame2.clone().into()),
            (
                "rect",
                obj(vec![
                    ("x", 6.into()),
                    ("y", 6.into()),
                    ("width", 4.into()),
                    ("height", 4.into()),
                ]),
            ),
            ("filled", true.into()),
            ("color", color("#00FFFF")),
        ]),
        &ui(),
    ));
    assert_ok(&call(
        app,
        "create_animation_tag",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("name", "idle".into()),
            ("start_frame_index", 0.into()),
            ("end_frame_index", 1.into()),
            ("direction", "forward".into()),
            ("repeat", 0.into()),
        ]),
        &ui(),
    ));
    (doc, layer, frame, extra_layer, frame2)
}

#[test]
fn context_budget_matrix_is_deterministic_bounded_and_redacted() {
    let mut t = test_app();
    let (doc, _layer, _frame, _extra_layer, _frame2) = rich_document(&mut t.app);
    // Warm up the lazy default editing context so repeated reads are stable.
    let warmup = context_ok(&mut t.app, &doc, vec![]);
    let context_id = s(&warmup, "editing_context.context_id").to_string();
    assert_ok(&call(
        &mut t.app,
        "set_foreground_color",
        obj(vec![
            ("context_id", context_id.into()),
            ("color", color("#ABCDEF")),
        ]),
        &ui(),
    ));
    // Warm up after the explicit context update too.
    let _ = context_ok(&mut t.app, &doc, vec![]);

    let details = ["summary", "standard", "full"];
    let budgets = [
        128i64, 144, 160, 192, 224, 256, 300, 400, 600, 800, 1200, 2000, 2800, 3200, 4000,
    ];
    let mut rng: u64 = 0x5EED_CAFE_1234_5678;
    let mut next = || {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (rng >> 33) as usize
    };
    let mut successes = 0usize;
    let mut limit_errors = 0usize;
    for case in 0..48 {
        let detail = details[next() % details.len()];
        let budget = budgets[next() % budgets.len()];
        let mut requested: Vec<&str> = Vec::new();
        if case % 3 != 0 {
            let count = 1 + next() % 6;
            for _ in 0..count {
                let name = CONTEXT_SECTIONS[next() % CONTEXT_SECTIONS.len()];
                if !requested.contains(&name) {
                    requested.push(name);
                }
            }
        }
        let mut extra: Vec<(&str, JsonValue)> =
            vec![("detail", detail.into()), ("token_budget", budget.into())];
        if !requested.is_empty() {
            extra.push((
                "sections",
                JsonValue::array(requested.iter().map(|name| JsonValue::String((*name).into()))),
            ));
        }
        let response = context_call(&mut t.app, &doc, extra);
        if response.get("ok").and_then(JsonValue::as_bool) != Some(true) {
            let error = assert_err(&response, "LIMIT_EXCEEDED");
            assert!(n(error, "details.minimum_required_tokens") > 0);
            limit_errors += 1;
            continue;
        }
        successes += 1;
        let data = response.get("data").expect("ok data");
        assert_eq!(s(data, "context_version"), "1.0");
        assert_eq!(s(data, "budget.detail"), detail);
        assert_eq!(n(data, "budget.requested_tokens"), budget);
        let estimated = n(data, "budget.estimated_tokens");
        assert!(
            estimated > 0 && estimated <= budget,
            "case {case}: estimated={estimated} budget={budget}"
        );
        let without_budget = {
            let mut copy = data.clone();
            if let Some(obj) = copy.as_object_mut() {
                obj.remove("budget");
            }
            copy
        };
        assert_eq!(
            estimated,
            ((without_budget.to_json_string().len() as i64) + 3) / 4,
            "case {case}: token estimator mismatch"
        );
        assert_eq!(s(data, "budget.estimator"), "pixora-token-v1");
        let requested_sorted: Option<Vec<String>> = if requested.is_empty() {
            None
        } else {
            // `pixora-app` sorts requested sections in canonical ContextSection order.
            let sorted = CONTEXT_SECTIONS
                .iter()
                .filter(|name| requested.contains(name))
                .map(|name| (*name).to_string())
                .collect::<Vec<_>>();
            Some(sorted)
        };
        match requested_sorted {
            None => {
                assert!(resolve_path_opt(data, "budget.sections_requested").is_some_and(JsonValue::is_null))
            }
            Some(sorted) => {
                let actual = data
                    .get("budget")
                    .and_then(|b| b.get("sections_requested"))
                    .and_then(JsonValue::as_array)
                    .expect("sections_requested");
                assert_eq!(
                    actual
                        .iter()
                        .map(|v| v.as_str().unwrap_or("").to_string())
                        .collect::<Vec<_>>(),
                    sorted,
                    "case {case}"
                );
            }
        }
        let included: Vec<String> = data
            .get("budget")
            .and_then(|b| b.get("sections_included"))
            .and_then(JsonValue::as_array)
            .expect("sections_included")
            .iter()
            .map(|v| v.as_str().unwrap_or("").to_string())
            .collect();
        let omitted: Vec<String> = data
            .get("budget")
            .and_then(|b| b.get("omitted_sections"))
            .and_then(JsonValue::as_array)
            .expect("omitted_sections")
            .iter()
            .map(|v| v.as_str().unwrap_or("").to_string())
            .collect();
        if !requested.is_empty() {
            let requested_set: std::collections::BTreeSet<&str> = requested.iter().copied().collect();
            for section in included.iter().chain(omitted.iter()) {
                assert!(
                    requested_set.contains(section.as_str()),
                    "case {case}: unrequested section {section} in budget"
                );
            }
        }
        for section in &CONTEXT_SECTIONS {
            let key_present = data.get(section).is_some();
            let listed = included.iter().any(|s| s == section);
            assert_eq!(
                key_present, listed,
                "case {case}: section {section} key_present={key_present} listed={listed}"
            );
        }
        if let Some(analysis) = data.get("analysis") {
            assert!(b(analysis, "advisory"));
            assert_eq!(s(analysis, "kind"), "derived");
        }
        let reductions = data
            .get("budget")
            .and_then(|b| b.get("reductions"))
            .and_then(JsonValue::as_array)
            .expect("reductions");
        assert_eq!(b(data, "budget.truncated"), !reductions.is_empty());
        // Determinism: an identical request produces the identical snapshot.
        let mut extra_repeat: Vec<(&str, JsonValue)> =
            vec![("detail", detail.into()), ("token_budget", budget.into())];
        if !requested.is_empty() {
            extra_repeat.push((
                "sections",
                JsonValue::array(requested.iter().map(|name| JsonValue::String((*name).into()))),
            ));
        }
        let repeated = context_call(&mut t.app, &doc, extra_repeat);
        assert_ok(&repeated);
        assert_eq!(
            repeated.get("data").unwrap(),
            data,
            "case {case}: non-deterministic context"
        );
        let serialized = data.to_json_string();
        assert!(!serialized.contains("bytes_base64"));
        assert!(!serialized.contains("user_data"));
        assert!(!serialized.contains("source_path"));
    }
    assert!(successes >= 10, "too few successful context cases: {successes}");
    assert!(
        limit_errors >= 1,
        "matrix should include at least one LIMIT_EXCEEDED case"
    );

    // API validation errors from the same matrix inputs.
    for (extra, expected_code) in [
        (vec![("detail", "verbose".into())], "INVALID_ARGUMENT"),
        (
            vec![("sections", JsonValue::array(["nope".into()]))],
            "INVALID_ARGUMENT",
        ),
        (
            vec![("sections", JsonValue::array(["layers".into(), "layers".into()]))],
            "INVALID_ARGUMENT",
        ),
        (vec![("token_budget", 127.into())], "VALUE_OUT_OF_RANGE"),
        (vec![("token_budget", 4001.into())], "VALUE_OUT_OF_RANGE"),
        (vec![("token_budget", "2000".into())], "INVALID_ARGUMENT"),
    ] {
        let response = context_call(&mut t.app, &doc, extra);
        assert_err(&response, expected_code);
    }
}

fn resolve_path_opt<'a>(value: &'a JsonValue, path: &str) -> Option<&'a JsonValue> {
    let mut current = value;
    for part in path.split('.') {
        current = current.as_object().and_then(|map| map.get(part))?;
    }
    Some(current)
}

#[test]
fn plan_and_guard_malformed_matrix_has_no_side_effects() {
    let mut t = test_app();
    let (doc, layer, frame) = create_rgba(&mut t.app, 16, 16);
    let base = context_ok(&mut t.app, &doc, vec![]);
    let rev = n(&base, "revision");
    let epoch = s(&base, "revision_epoch").to_string();
    let hash = s(&base, "state_hash").to_string();

    let check_unchanged = |app: &mut PixoraApp| {
        let ctx = context_ok(app, &doc, vec![]);
        assert_eq!(n(&ctx, "revision"), rev);
        assert_eq!(s(&ctx, "revision_epoch"), epoch);
        assert_eq!(s(&ctx, "state_hash"), hash);
    };

    // Structural malformed plans: errors without any side effects.
    let max_ops = 64usize;
    let oversized_ops = JsonValue::array(
        (0..=max_ops)
            .map(|i| rename_op(&layer, &format!("x{i}")))
            .collect::<Vec<_>>(),
    );
    let mut malformed: Vec<(String, JsonValue, &str)> = vec![
        (
            "missing operations".into(),
            JsonValue::empty_object(),
            "INVALID_ARGUMENT",
        ),
        (
            "operations non-array".into(),
            obj(vec![("operations", "nope".into())]),
            "INVALID_ARGUMENT",
        ),
        (
            "empty operations".into(),
            obj(vec![("operations", JsonValue::array([]))]),
            "INVALID_ARGUMENT",
        ),
        (
            "oversized plan".into(),
            obj(vec![("operations", oversized_ops)]),
            "LIMIT_EXCEEDED",
        ),
        (
            "item non-object".into(),
            obj(vec![(
                "operations",
                JsonValue::array([JsonValue::String("x".into())]),
            )]),
            "INVALID_ARGUMENT",
        ),
        (
            "missing op".into(),
            obj(vec![(
                "operations",
                JsonValue::array([obj(vec![("params", JsonValue::empty_object())])]),
            )]),
            "INVALID_ARGUMENT",
        ),
        (
            "op non-string".into(),
            obj(vec![(
                "operations",
                JsonValue::array([obj(vec![("op", 5.into())])]),
            )]),
            "INVALID_ARGUMENT",
        ),
        (
            "params non-object".into(),
            obj(vec![(
                "operations",
                JsonValue::array([obj(vec![
                    ("op", "rename_layer".into()),
                    ("params", "nope".into()),
                ])]),
            )]),
            "INVALID_ARGUMENT",
        ),
        (
            "unknown op".into(),
            obj(vec![(
                "operations",
                JsonValue::array([obj(vec![("op", "bogus_op".into())])]),
            )]),
            "UNSUPPORTED_OPERATION",
        ),
        (
            "read-only op".into(),
            obj(vec![(
                "operations",
                JsonValue::array([obj(vec![("op", "get_document_info".into())])]),
            )]),
            "UNSUPPORTED_OPERATION",
        ),
    ];
    for forbidden in [
        "document_id",
        "transaction_id",
        "expected_revision",
        "expected_revision_epoch",
        "expected_state_hash",
        "idempotency_key",
        "context_id",
    ] {
        let mut params = obj(vec![
            ("layer_id", layer.clone().into()),
            ("name", "Nested".into()),
        ]);
        params.insert(forbidden, JsonValue::String("x".into()));
        malformed.push((
            format!("forbidden nested {forbidden}"),
            obj(vec![(
                "operations",
                JsonValue::array([obj(vec![("op", "rename_layer".into()), ("params", params)])]),
            )]),
            "INVALID_ARGUMENT",
        ));
    }
    for (label, mut params, expected_code) in malformed {
        if params.get("document_id").is_none() {
            params.insert("document_id", JsonValue::String(doc.clone()));
        }
        let response = call(&mut t.app, "plan_operations", params, &ui());
        assert_err(&response, expected_code);
        let _ = label;
        check_unchanged(&mut t.app);
    }

    // Malformed guard formats are rejected by both planner and apply.
    let valid_ops = JsonValue::array([
        rename_op(&layer, "Renamed"),
        draw_op(&layer, &frame, 2, 3, "#FF0000"),
    ]);
    let apply_ops = JsonValue::array([draw_op(&layer, &frame, 2, 3, "#FF0000")]);
    let malformed_guards: [(&str, JsonValue); 5] = [
        ("expected_revision_epoch", "not-an-epoch".into()),
        ("expected_state_hash", "ABCDEF0123456789".into()),
        ("expected_state_hash", "abc".into()),
        ("expected_state_hash", "zzzzzzzzzzzzzzzz".into()),
        ("expected_state_hash", "0123456789abcdef0".into()),
    ];
    for (field, value) in malformed_guards {
        for op in ["plan_operations", "apply_operations"] {
            let mut params = obj(vec![
                ("document_id", doc.clone().into()),
                ("operations", apply_ops.clone()),
            ]);
            if op == "plan_operations" {
                params.insert("operations", valid_ops.clone());
            }
            params.insert(field, value.clone());
            let response = call(&mut t.app, op, params, &ui());
            assert_err(&response, "INVALID_ARGUMENT");
            check_unchanged(&mut t.app);
        }
    }

    // Guard mismatches: epoch, revision and state hash each fail without mutation.
    let wrong_epoch = "ep_01J9Z3K7Q8F5N2M4T6V8W0X1Y2";
    let plan = assert_ok(&call(
        &mut t.app,
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", apply_ops.clone()),
            ("expected_revision", rev.into()),
            ("expected_revision_epoch", epoch.clone().into()),
            ("expected_state_hash", hash.clone().into()),
            ("include_preview", false.into()),
        ]),
        &ui(),
    ))
    .clone();
    assert!(b(&plan, "valid"));
    assert_eq!(n(&plan, "revision"), rev);
    assert_eq!(s(&plan, "revision_epoch"), epoch);
    assert_eq!(s(&plan, "state_hash_before"), hash);
    check_unchanged(&mut t.app);

    let guard_cases: Vec<GuardCase> = vec![
        (
            "epoch",
            vec![
                ("expected_revision", rev.into()),
                ("expected_revision_epoch", wrong_epoch.into()),
                ("expected_state_hash", hash.clone().into()),
            ],
            Some("revision_epoch_mismatch"),
        ),
        (
            "revision",
            vec![
                ("expected_revision", (rev + 1).into()),
                ("expected_revision_epoch", epoch.clone().into()),
                ("expected_state_hash", hash.clone().into()),
            ],
            None,
        ),
        (
            "state hash",
            vec![
                ("expected_revision", rev.into()),
                ("expected_revision_epoch", epoch.clone().into()),
                ("expected_state_hash", "0000000000000000".into()),
            ],
            Some("state_hash_mismatch"),
        ),
    ];
    for (label, extra, expected_reason) in guard_cases {
        // Planner guard errors.
        let mut plan_params = obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", apply_ops.clone()),
        ]);
        for (k, v) in &extra {
            plan_params.insert(*k, v.clone());
        }
        let plan_res = call(&mut t.app, "plan_operations", plan_params, &ui());
        let plan_err = assert_err(&plan_res, "REVISION_CONFLICT");
        if let Some(reason) = expected_reason {
            assert_eq!(s(plan_err, "details.reason"), reason, "plan {label}");
        }
        // Apply guard errors (atomic, non-atomic and background paths all
        // validate guards before any mutation or task creation).
        let apply_modes: [(&str, Vec<(&str, JsonValue)>); 3] = [
            ("atomic", Vec::new()),
            ("partial", vec![("atomic", false.into())]),
            ("background", vec![("background", true.into())]),
        ];
        for (mode, mode_params) in apply_modes {
            let mut apply_params = obj(vec![
                ("document_id", doc.clone().into()),
                ("operations", apply_ops.clone()),
            ]);
            for (k, v) in &extra {
                apply_params.insert(*k, v.clone());
            }
            for (k, v) in mode_params {
                apply_params.insert(k, v);
            }
            let apply_res = call(&mut t.app, "apply_operations", apply_params, &ui());
            let apply_err = assert_err(&apply_res, "REVISION_CONFLICT");
            if let Some(reason) = expected_reason {
                assert_eq!(s(apply_err, "details.reason"), reason, "apply {label} ({mode})");
            }
            check_unchanged(&mut t.app);
        }
    }

    // Valid guarded apply creates exactly one revision and one Undo entry;
    // undo/redo restore the exact state hashes.
    let applied = assert_ok(&call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", apply_ops.clone()),
            ("expected_revision", plan.get("revision").unwrap().clone()),
            (
                "expected_revision_epoch",
                plan.get("revision_epoch").unwrap().clone(),
            ),
            (
                "expected_state_hash",
                plan.get("state_hash_before").unwrap().clone(),
            ),
            ("label", "Stage 7 guarded apply".into()),
        ]),
        &ui(),
    ))
    .clone();
    assert_eq!(n(&applied, "revision"), rev + 1);
    assert_eq!(n(&applied, "completed"), 1);
    assert!(s(&applied, "undo_entry_id").starts_with("undo_"));
    let after_apply = context_ok(&mut t.app, &doc, vec![]);
    let applied_hash = s(&after_apply, "state_hash").to_string();
    assert_ne!(applied_hash, hash);
    assert_eq!(n(&after_apply, "revision"), rev + 1);

    assert_ok(&call(
        &mut t.app,
        "undo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    ));
    let after_undo = context_ok(&mut t.app, &doc, vec![]);
    assert_eq!(s(&after_undo, "state_hash"), hash);
    assert_ok(&call(
        &mut t.app,
        "redo",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    ));
    let after_redo = context_ok(&mut t.app, &doc, vec![]);
    assert_eq!(s(&after_redo, "state_hash"), applied_hash);

    // Expired transactions cannot be planned or applied via staged overlay.
    let begin = assert_ok(&call(
        &mut t.app,
        "begin_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("ttl_ms", 100.into()),
            ("label", "short lease".into()),
        ]),
        &ui(),
    ))
    .clone();
    let tx = s(&begin, "transaction_id").to_string();
    t.clock.advance_ms(200);
    for op in ["plan_operations", "apply_operations"] {
        let stale = call(
            &mut t.app,
            op,
            obj(vec![
                ("document_id", doc.clone().into()),
                ("transaction_id", tx.clone().into()),
                ("operations", apply_ops.clone()),
            ]),
            &ui(),
        );
        assert_err(&stale, "TRANSACTION_EXPIRED");
    }
    // Rollback after expiry is also rejected and state stays at the last commit.
    let rollback = call(
        &mut t.app,
        "rollback_transaction",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
        ]),
        &ui(),
    );
    let rollback_data = assert_ok(&rollback);
    assert_eq!(s(rollback_data, "transaction_id"), tx);
    assert!(b(rollback_data, "rolled_back"));
    let after_expiry = context_ok(&mut t.app, &doc, vec![]);
    assert_eq!(s(&after_expiry, "state_hash"), applied_hash);
}

#[test]
fn two_phase_context_and_plan_snapshots_are_send_and_isolated() {
    fn assert_send<T: Send>() {}
    assert_send::<pixora_app::PreparedOperation>();

    let mut t = test_app();
    let (doc, layer, frame) = create_rgba(&mut t.app, 16, 16);
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("frame_id", frame.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", color("#FF0000")),
        ]),
        &ui(),
    ));
    let base = context_ok(&mut t.app, &doc, vec![]);
    let rev = n(&base, "revision");
    let epoch = s(&base, "revision_epoch").to_string();
    let hash = s(&base, "state_hash").to_string();
    let options = CallOptions::new(ui());

    let ops = JsonValue::array([
        rename_op(&layer, "Prepared"),
        draw_op(&layer, &frame, 3, 4, "#00FF00"),
    ]);
    let plan_prepared = t.app.prepare_operation(
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", ops.clone()),
            ("include_preview", true.into()),
        ]),
        &options,
    );
    let context_prepared = t.app.prepare_operation(
        "get_document_context",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("detail", "full".into()),
        ]),
        &options,
    );
    let delta_prepared = t.app.prepare_operation(
        "get_document_changes",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("since_revision", rev.into()),
            ("revision_epoch", epoch.clone().into()),
            ("since_state_hash", hash.clone().into()),
        ]),
        &options,
    );
    let inspect_prepared = t.app.prepare_operation(
        "inspect_region",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("x", 0.into()),
            ("y", 0.into()),
            ("width", 8.into()),
            ("height", 8.into()),
            ("include_image", true.into()),
        ]),
        &options,
    );
    let diff_prepared = t.app.prepare_operation(
        "get_image_diff",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "base",
                obj(vec![
                    ("revision", rev.into()),
                    ("revision_epoch", epoch.clone().into()),
                ]),
            ),
            (
                "target",
                obj(vec![
                    ("revision", rev.into()),
                    ("revision_epoch", epoch.clone().into()),
                ]),
            ),
            ("include_preview", true.into()),
        ]),
        &options,
    );

    // Mutate the live document between Phase A captures and Phase B runs.
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("layer_id", layer.clone().into()),
            ("frame_id", frame.clone().into()),
            ("x", 7.into()),
            ("y", 7.into()),
            ("color", color("#0000FF")),
        ]),
        &ui(),
    ));
    let cache_before = t.app.render_cache_stats();
    let prepared = vec![
        ("plan", plan_prepared),
        ("context", context_prepared),
        ("delta", delta_prepared),
        ("inspect", inspect_prepared),
        ("diff", diff_prepared),
    ];
    let handles: Vec<_> = prepared
        .into_iter()
        .map(|(name, prepared)| {
            thread::spawn(move || {
                let outcome = prepared.run();
                (name, prepared, outcome)
            })
        })
        .collect();
    let results: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().expect("Phase B thread panicked"))
        .collect();
    let mut finished = std::collections::BTreeMap::new();
    for (name, prepared, outcome) in results {
        let envelope = t.app.finish_operation(prepared, outcome);
        let data = assert_ok(&envelope).clone();
        finished.insert(name.to_string(), data);
    }
    // All Phase B results reflect the Phase A snapshot, not the later draw.
    let plan = finished.get("plan").expect("plan result");
    assert!(b(plan, "valid"));
    assert_eq!(n(plan, "revision"), rev);
    assert_eq!(s(plan, "revision_epoch"), epoch);
    assert_eq!(s(plan, "state_hash_before"), hash);
    assert_eq!(n(plan, "predicted_revision"), rev + 1);
    assert!(s(plan, "preview.media_type") == "image/png");
    assert!(s(plan, "artifact_id").starts_with("art_"));
    let context = finished.get("context").expect("context result");
    assert_eq!(n(context, "revision"), rev);
    assert_eq!(s(context, "state_hash"), hash);
    assert!(!b(context, "staged"));
    let delta = finished.get("delta").expect("delta result");
    assert_eq!(n(delta, "to_revision"), rev);
    assert!(b(delta, "no_change"));
    let inspect = finished.get("inspect").expect("inspect result");
    assert_eq!(n(inspect, "revision"), rev);
    assert_eq!(s(inspect, "state_hash"), hash);
    assert_eq!(n(inspect, "opaque_pixels"), 1);
    assert!(s(inspect, "image.artifact_id").starts_with("art_"));
    let diff = finished.get("diff").expect("diff result");
    assert_eq!(n(diff, "revision"), rev);
    assert!(b(diff, "identical"));
    assert_eq!(n(diff, "changed_pixels"), 0);
    assert!(s(diff, "preview.artifact_id").starts_with("art_"));

    // Phase C stored artifacts/audit but did not render through app caches or
    // roll the live document back to the captured revision.
    assert_eq!(t.app.render_cache_stats(), cache_before);
    let live = context_ok(&mut t.app, &doc, vec![]);
    assert_eq!(n(&live, "revision"), rev + 1);
    let live_hash = s(&live, "state_hash").to_string();
    assert_ne!(live_hash, hash);
    let applied = assert_ok(&call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", ops),
            ("expected_revision", n(&live, "revision").into()),
            (
                "expected_revision_epoch",
                s(&live, "revision_epoch").to_string().into(),
            ),
            ("expected_state_hash", live_hash.into()),
        ]),
        &ui(),
    ))
    .clone();
    assert_eq!(n(&applied, "completed"), 2);
    assert_eq!(n(&applied, "revision"), rev + 2);

    // Non-two-phase operations are rejected through the prepared path.
    let unsupported = t.app.prepare_operation(
        "get_document_info",
        obj(vec![("document_id", doc.into())]),
        &options,
    );
    let outcome = unsupported.run();
    let envelope = t.app.finish_operation(unsupported, outcome);
    assert_err(&envelope, "UNSUPPORTED_OPERATION");
}
