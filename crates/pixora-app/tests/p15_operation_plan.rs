//! Stage 5 Operation Plan / commit planner integration tests.

mod common;

use common::*;
use pixora_app::PixoraApp;
use pixora_core::util::JsonValue;

fn context_data(app: &mut PixoraApp, doc: &str) -> JsonValue {
    let res = call(
        app,
        "get_document_context",
        obj(vec![("document_id", doc.into())]),
        &ui(),
    );
    assert_ok(&res).clone()
}

fn plan(app: &mut PixoraApp, doc: &str, operations: JsonValue, include_preview: bool) -> JsonValue {
    let res = call(
        app,
        "plan_operations",
        obj(vec![
            ("document_id", doc.into()),
            ("operations", operations),
            ("include_preview", include_preview.into()),
        ]),
        &ui(),
    );
    assert_ok(&res).clone()
}

#[test]
fn plan_operations_dry_run_impact_preview_and_guarded_commit() {
    let mut t = test_app();
    let (doc, layer, frame) = create_rgba(&mut t.app, 16, 16);
    let base = context_data(&mut t.app, &doc);
    let base_rev = n(&base, "revision");
    let epoch = s(&base, "revision_epoch").to_string();
    let hash = s(&base, "state_hash").to_string();
    let operations = JsonValue::array([
        obj(vec![
            ("op", "rename_layer".into()),
            (
                "params",
                obj(vec![("layer_id", layer.clone().into()), ("name", "Body".into())]),
            ),
        ]),
        obj(vec![
            ("op", "draw_rectangle".into()),
            (
                "params",
                obj(vec![
                    ("layer_id", layer.clone().into()),
                    ("frame_id", frame.clone().into()),
                    (
                        "rect",
                        obj(vec![
                            ("x", 2.into()),
                            ("y", 2.into()),
                            ("width", 3.into()),
                            ("height", 3.into()),
                        ]),
                    ),
                    ("filled", true.into()),
                    ("color", color("#FF0000")),
                ]),
            ),
        ]),
    ]);
    let planned = plan(&mut t.app, &doc, operations.clone(), true);
    assert_eq!(s(&planned, "plan_version"), "1.0");
    assert_eq!(s(&planned, "document_id"), doc);
    assert!(b(&planned, "valid"));
    assert!(!b(&planned, "no_change"));
    assert_eq!(n(&planned, "revision"), base_rev);
    assert_eq!(s(&planned, "revision_epoch"), epoch);
    assert_eq!(s(&planned, "state_hash_before"), hash);
    assert_eq!(n(&planned, "predicted_revision"), base_rev + 1);
    assert_eq!(n(&planned, "operations_total"), 2);
    assert_eq!(n(&planned, "completed_count"), 2);
    assert_eq!(n(&planned, "failed_count"), 0);
    assert!(planned.get("failed_step").is_some_and(JsonValue::is_null));
    assert!(b(&planned, "impact.changed"));
    let sections = planned
        .get("impact")
        .unwrap()
        .get("changed_sections")
        .and_then(JsonValue::as_array)
        .unwrap();
    assert!(sections.iter().any(|s| s.as_str() == Some("layers")));
    assert!(sections.iter().any(|s| s.as_str() == Some("cels")));
    assert_eq!(n(&planned, "impact.counts.layers.modified"), 1);
    assert_eq!(n(&planned, "impact.counts.cels.added"), 1);
    assert!(b(&planned, "impact.pixel_changes.changed"));
    assert!(!b(&planned, "contains_destructive"));
    assert_eq!(s(&planned, "preview.media_type"), "image/png");
    assert!(s(&planned, "artifact_id").starts_with("art_"));
    assert_eq!(
        s(&planned, "resource_uri"),
        format!("pixora://artifacts/{}", s(&planned, "artifact_id"))
    );

    // Dry run did not change the document or its revision.
    let unchanged = context_data(&mut t.app, &doc);
    assert_eq!(n(&unchanged, "revision"), base_rev);
    assert_eq!(s(&unchanged, "state_hash"), hash);

    // Deterministic plan output (without preview artifact ids).
    let planned2 = plan(&mut t.app, &doc, operations.clone(), false);
    let planned3 = plan(&mut t.app, &doc, operations, false);
    assert_eq!(planned2, planned3);

    // Apply with the plan's guards succeeds and creates one revision.
    let applied = assert_ok(&call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "operations",
                JsonValue::array([
                    obj(vec![
                        ("op", "rename_layer".into()),
                        (
                            "params",
                            obj(vec![("layer_id", layer.clone().into()), ("name", "Body".into())]),
                        ),
                    ]),
                    obj(vec![
                        ("op", "draw_rectangle".into()),
                        (
                            "params",
                            obj(vec![
                                ("layer_id", layer.clone().into()),
                                ("frame_id", frame.clone().into()),
                                (
                                    "rect",
                                    obj(vec![
                                        ("x", 2.into()),
                                        ("y", 2.into()),
                                        ("width", 3.into()),
                                        ("height", 3.into()),
                                    ]),
                                ),
                                ("filled", true.into()),
                                ("color", color("#FF0000")),
                            ]),
                        ),
                    ]),
                ]),
            ),
            ("expected_revision", base_rev.into()),
            ("expected_revision_epoch", epoch.clone().into()),
            ("expected_state_hash", hash.clone().into()),
            ("label", "Stage 5 plan".into()),
        ]),
        &ui(),
    ))
    .clone();
    assert_eq!(n(&applied, "revision"), base_rev + 1);
    assert_eq!(n(&applied, "completed"), 2);
    assert!(s(&applied, "undo_entry_id").starts_with("undo_"));
    let after = context_data(&mut t.app, &doc);
    assert_eq!(n(&after, "revision"), base_rev + 1);
    assert_eq!(s(&after, "layers.0.name"), "Body");
    assert!(b(&after, "analysis.advisory"));

    // Guard failures: epoch mismatch, state hash mismatch, revision conflict.
    let wrong_epoch = call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "operations",
                JsonValue::array([obj(vec![
                    ("op", "rename_layer".into()),
                    (
                        "params",
                        obj(vec![("layer_id", layer.clone().into()), ("name", "Nope".into())]),
                    ),
                ])]),
            ),
            ("expected_revision_epoch", "ep_01J9Z3K7Q8F5N2M4T6V8W0X1Y2".into()),
        ]),
        &ui(),
    );
    let err = assert_err(&wrong_epoch, "REVISION_CONFLICT");
    assert_eq!(s(err, "details.reason"), "revision_epoch_mismatch");

    let stale_hash = call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "operations",
                JsonValue::array([obj(vec![
                    ("op", "rename_layer".into()),
                    (
                        "params",
                        obj(vec![("layer_id", layer.clone().into()), ("name", "Stale".into())]),
                    ),
                ])]),
            ),
            ("expected_revision", (base_rev + 1).into()),
            ("expected_state_hash", hash.clone().into()),
        ]),
        &ui(),
    );
    let err = assert_err(&stale_hash, "REVISION_CONFLICT");
    assert_eq!(s(err, "details.reason"), "state_hash_mismatch");

    let stale_rev = call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "operations",
                JsonValue::array([obj(vec![
                    ("op", "rename_layer".into()),
                    (
                        "params",
                        obj(vec![("layer_id", layer.clone().into()), ("name", "Stale".into())]),
                    ),
                ])]),
            ),
            ("expected_revision", base_rev.into()),
        ]),
        &ui(),
    );
    assert_err(&stale_rev, "REVISION_CONFLICT");
    // Failed guards did not mutate the document.
    let after_guards = context_data(&mut t.app, &doc);
    assert_eq!(n(&after_guards, "revision"), base_rev + 1);
    assert_eq!(s(&after_guards, "layers.0.name"), "Body");
}

#[test]
fn invalid_plan_preview_and_destructive_steps_do_not_mutate() {
    let mut t = test_app();
    let (doc, layer, _frame) = create_rgba(&mut t.app, 8, 8);
    let extra = assert_ok(&call(
        &mut t.app,
        "create_layer",
        obj(vec![("document_id", doc.clone().into()), ("name", "Temp".into())]),
        &ui(),
    ))
    .clone();
    let extra_layer = s(&extra, "layer_id").to_string();
    let base = context_data(&mut t.app, &doc);
    let base_rev = n(&base, "revision");
    let hash = s(&base, "state_hash").to_string();

    // Step 1 fails at runtime -> valid=false, completed step preserved in results.
    let bad_ops = JsonValue::array([
        obj(vec![
            ("op", "rename_layer".into()),
            (
                "params",
                obj(vec![
                    ("layer_id", layer.clone().into()),
                    ("name", "Renamed".into()),
                ]),
            ),
        ]),
        obj(vec![
            ("op", "delete_layer".into()),
            ("params", obj(vec![("layer_id", "lyr_missing1".into())])),
        ]),
    ]);
    let bad = plan(&mut t.app, &doc, bad_ops, true);
    assert!(!b(&bad, "valid"));
    assert_eq!(n(&bad, "completed_count"), 1);
    assert_eq!(n(&bad, "failed_count"), 1);
    assert_eq!(n(&bad, "predicted_revision"), base_rev);
    assert!(bad.get("impact").is_some_and(JsonValue::is_null));
    assert!(bad.get("preview").is_some_and(JsonValue::is_null));
    assert!(bad.get("failed_step").is_some_and(|v| !v.is_null()));
    assert_eq!(n(&bad, "failed_step.index"), 1);
    assert_eq!(s(&bad, "failed_step.op"), "delete_layer");
    assert_eq!(s(&bad, "failed_step.error.code"), "LAYER_NOT_FOUND");
    assert_eq!(n(&bad, "failed_step.error.details.operation_index"), 1);
    let results = bad.get("results").and_then(JsonValue::as_array).unwrap();
    assert_eq!(results.len(), 2);
    assert!(b(&results[0], "ok"));
    assert!(!b(&results[1], "ok"));
    assert_eq!(s(&results[1], "error.code"), "LAYER_NOT_FOUND");
    let unchanged = context_data(&mut t.app, &doc);
    assert_eq!(n(&unchanged, "revision"), base_rev);
    assert_eq!(s(&unchanged, "state_hash"), hash);
    assert_eq!(s(&unchanged, "layers.0.name"), "Layer 1");

    // Destructive plan is flagged but not applied.
    let destructive = plan(
        &mut t.app,
        &doc,
        JsonValue::array([obj(vec![
            ("op", "delete_layer".into()),
            (
                "params",
                obj(vec![
                    ("layer_id", extra_layer.clone().into()),
                    ("confirm", true.into()),
                ]),
            ),
        ])]),
        false,
    );
    assert!(b(&destructive, "valid"));
    assert!(b(&destructive, "contains_destructive"));
    let flagged = destructive
        .get("destructive_steps")
        .and_then(JsonValue::as_array)
        .unwrap();
    assert_eq!(flagged.len(), 1);
    assert_eq!(s(&flagged[0], "op"), "delete_layer");
    assert_eq!(n(&flagged[0], "index"), 0);
    assert_eq!(n(&destructive, "impact.counts.layers.removed"), 1);
    assert!(destructive.get("preview").is_some_and(JsonValue::is_null));
    let unchanged = context_data(&mut t.app, &doc);
    assert_eq!(n(&unchanged, "revision"), base_rev);
    assert_eq!(n(&unchanged, "document.layer_count"), 2);

    // Structural plan errors are ordinary error envelopes.
    let empty = call(
        &mut t.app,
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("operations", JsonValue::array([])),
        ]),
        &ui(),
    );
    assert_err(&empty, "INVALID_ARGUMENT");
    let unsupported = call(
        &mut t.app,
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "operations",
                JsonValue::array([obj(vec![("op", "save_document".into())])]),
            ),
        ]),
        &ui(),
    );
    assert_err(&unsupported, "UNSUPPORTED_OPERATION");
    let forbidden = call(
        &mut t.app,
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            (
                "operations",
                JsonValue::array([obj(vec![
                    ("op", "rename_layer".into()),
                    (
                        "params",
                        obj(vec![
                            ("document_id", doc.into()),
                            ("layer_id", layer.into()),
                            ("name", "X".into()),
                        ]),
                    ),
                ])]),
            ),
        ]),
        &ui(),
    );
    assert_err(&forbidden, "INVALID_ARGUMENT");
}

#[test]
fn plan_on_staged_transaction_and_guarded_stage_apply() {
    let mut t = test_app();
    let (doc, layer, frame) = create_rgba(&mut t.app, 8, 8);
    let base = context_data(&mut t.app, &doc);
    let base_rev = n(&base, "revision");
    let epoch = s(&base, "revision_epoch").to_string();
    let begin = assert_ok(&call(
        &mut t.app,
        "begin_transaction",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    ))
    .clone();
    let tx = s(&begin, "transaction_id").to_string();
    assert_ok(&call(
        &mut t.app,
        "draw_pixel",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            ("layer_id", layer.clone().into()),
            ("frame_id", frame.clone().into()),
            ("x", 1.into()),
            ("y", 1.into()),
            ("color", color("#00FF00")),
        ]),
        &ui(),
    ));
    let staged_plan = assert_ok(&call(
        &mut t.app,
        "plan_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            (
                "operations",
                JsonValue::array([obj(vec![
                    ("op", "rename_layer".into()),
                    (
                        "params",
                        obj(vec![
                            ("layer_id", layer.clone().into()),
                            ("name", "Staged".into()),
                        ]),
                    ),
                ])]),
            ),
            ("include_preview", false.into()),
        ]),
        &ui(),
    ))
    .clone();
    assert!(b(&staged_plan, "staged"));
    assert_eq!(s(&staged_plan, "transaction_id"), tx);
    assert_eq!(n(&staged_plan, "revision"), base_rev);
    assert_eq!(n(&staged_plan, "predicted_revision"), base_rev);
    let staged_hash_before = s(&staged_plan, "state_hash_before").to_string();
    assert_ne!(staged_hash_before, s(&base, "state_hash").to_string());

    // Apply into the existing transaction with staged guard succeeds.
    let staged = assert_ok(&call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            (
                "operations",
                JsonValue::array([obj(vec![
                    ("op", "rename_layer".into()),
                    (
                        "params",
                        obj(vec![
                            ("layer_id", layer.clone().into()),
                            ("name", "Staged".into()),
                        ]),
                    ),
                ])]),
            ),
            ("expected_revision", base_rev.into()),
            ("expected_revision_epoch", epoch.clone().into()),
            ("expected_state_hash", staged_hash_before.clone().into()),
        ]),
        &ui(),
    ))
    .clone();
    assert_eq!(n(&staged, "revision"), base_rev);
    assert_eq!(n(&staged, "completed"), 1);
    assert_eq!(s(&staged, "transaction_id"), tx);

    // The staged overlay changed, so the old state guard is now stale.
    let stale = call(
        &mut t.app,
        "apply_operations",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("transaction_id", tx.clone().into()),
            (
                "operations",
                JsonValue::array([obj(vec![
                    ("op", "rename_layer".into()),
                    (
                        "params",
                        obj(vec![("layer_id", layer.clone().into()), ("name", "Again".into())]),
                    ),
                ])]),
            ),
            ("expected_revision", base_rev.into()),
            ("expected_state_hash", staged_hash_before.into()),
        ]),
        &ui(),
    );
    let err = assert_err(&stale, "REVISION_CONFLICT");
    assert_eq!(s(err, "details.reason"), "state_hash_mismatch");
}
