//! P9 deterministic soak test: long random edit/undo/redo session through the
//! Application API with a reference model, checking pixels, revisions and
//! history consistency without leaks/panics or drift.

mod common;

use std::sync::Arc;

use common::*;
use pixora_app::{PixoraApp, Policy};
use pixora_testkit::{DeterministicIdGenerator, TempWorkspace, VirtualClock};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

#[derive(Clone)]
struct PixelOp {
    x: i64,
    y: i64,
    prev: String,
    next: String,
}

fn alpha_of(app: &mut pixora_app::PixoraApp, doc: &str, x: i64, y: i64) -> i64 {
    let result = call(
        app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.into()),
            ("x", x.into()),
            ("y", y.into()),
        ]),
        &ui(),
    );
    n(assert_ok(&result), "pixel.alpha")
}

fn hex_of(app: &mut pixora_app::PixoraApp, doc: &str, x: i64, y: i64) -> String {
    let result = call(
        app,
        "get_pixel",
        obj(vec![
            ("document_id", doc.into()),
            ("x", x.into()),
            ("y", y.into()),
        ]),
        &ui(),
    );
    s(assert_ok(&result), "pixel.color.hex").to_string()
}

fn soak_app() -> TestApp {
    let mut policy = Policy::for_tests();
    policy.history.max_entries = 2000;
    policy.history.checkpoint_every = 10_000;
    policy.history.soft_bytes = 256 * 1024 * 1024;
    policy.history.hard_bytes = 512 * 1024 * 1024;
    policy.history.max_branch_entries = 2000;
    let clock = VirtualClock::new(1_700_000_000_000);
    let ids = Arc::new(DeterministicIdGenerator::new());
    let app = PixoraApp::with_event_log_capacity(policy, Arc::new(clock.clone()), ids.clone(), 16_384);
    TestApp { app, clock, ids }
}

#[test]
fn soak_random_draw_undo_redo_matches_reference_model() {
    let mut t = soak_app();
    let (doc, _layer, _frame) = create_rgba(&mut t.app, 16, 16);
    let palette = ["#FF0000", "#00FF00", "#0000FF", "#FFFF00", "#00FFFF", "#FF00FF"];
    let mut model: Vec<Vec<Option<&'static str>>> = vec![vec![None; 16]; 16];
    let mut undo_stack: Vec<PixelOp> = Vec::new();
    let mut redo_stack: Vec<PixelOp> = Vec::new();
    let mut rng = Rng(0x5EED_FA11_2026_0001);

    for step in 0..350u32 {
        let action = rng.below(10);
        match action {
            0..=5 => {
                let x = rng.below(16) as i64;
                let y = rng.below(16) as i64;
                let next = palette[rng.below(palette.len() as u64) as usize];
                let prev = model[y as usize][x as usize].unwrap_or("#00000000").to_string();
                let result = call(
                    &mut t.app,
                    "draw_pixel",
                    obj(vec![
                        ("document_id", doc.clone().into()),
                        ("x", x.into()),
                        ("y", y.into()),
                        ("color", color(next)),
                    ]),
                    &ui(),
                );
                assert_ok(&result);
                if prev != next {
                    undo_stack.push(PixelOp {
                        x,
                        y,
                        prev,
                        next: next.to_string(),
                    });
                    redo_stack.clear();
                }
                model[y as usize][x as usize] = Some(next);
            }
            6..=7 => {
                if let Some(op) = undo_stack.pop() {
                    let result = call(
                        &mut t.app,
                        "undo",
                        obj(vec![("document_id", doc.clone().into())]),
                        &ui(),
                    );
                    assert_ok(&result);
                    model[op.y as usize][op.x as usize] = if op.prev == "#00000000" {
                        None
                    } else {
                        Some(
                            palette
                                .iter()
                                .copied()
                                .find(|hex| *hex == op.prev)
                                .expect("previous colour from palette"),
                        )
                    };
                    redo_stack.push(op);
                }
            }
            8 => {
                if let Some(op) = redo_stack.pop() {
                    let result = call(
                        &mut t.app,
                        "redo",
                        obj(vec![("document_id", doc.clone().into())]),
                        &ui(),
                    );
                    assert_ok(&result);
                    model[op.y as usize][op.x as usize] = Some(
                        palette
                            .iter()
                            .copied()
                            .find(|hex| *hex == op.next)
                            .expect("next colour from palette"),
                    );
                    undo_stack.push(op);
                }
            }
            _ => {
                // Periodic full verification of all 256 pixels and history state.
                for y in 0..16i64 {
                    for x in 0..16i64 {
                        match model[y as usize][x as usize] {
                            Some(hex) => {
                                assert_eq!(alpha_of(&mut t.app, &doc, x, y), 255);
                                assert_eq!(hex_of(&mut t.app, &doc, x, y), hex, "step {step} ({x},{y})");
                            }
                            None => assert_eq!(alpha_of(&mut t.app, &doc, x, y), 0, "step {step} ({x},{y})"),
                        }
                    }
                }
                let history = assert_ok(&call(
                    &mut t.app,
                    "get_history",
                    obj(vec![("document_id", doc.clone().into()), ("limit", 50.into())]),
                    &ui(),
                ))
                .clone();
                let state = history.get("state").unwrap();
                assert_eq!(b(state, "can_undo"), !undo_stack.is_empty());
                assert_eq!(b(state, "can_redo"), !redo_stack.is_empty());
            }
        }
    }

    // Final undo-all / redo-all pass must remain consistent with the model.
    let final_model = model.clone();
    while let Some(op) = undo_stack.pop() {
        assert_ok(&call(
            &mut t.app,
            "undo",
            obj(vec![("document_id", doc.clone().into())]),
            &ui(),
        ));
        model[op.y as usize][op.x as usize] = if op.prev == "#00000000" {
            None
        } else {
            Some(
                palette
                    .iter()
                    .copied()
                    .find(|hex| *hex == op.prev)
                    .expect("previous colour"),
            )
        };
        redo_stack.push(op);
    }
    for y in 0..16i64 {
        for x in 0..16i64 {
            assert_eq!(alpha_of(&mut t.app, &doc, x, y), 0);
        }
    }
    while let Some(op) = redo_stack.pop() {
        assert_ok(&call(
            &mut t.app,
            "redo",
            obj(vec![("document_id", doc.clone().into())]),
            &ui(),
        ));
        model[op.y as usize][op.x as usize] = Some(
            palette
                .iter()
                .copied()
                .find(|hex| *hex == op.next)
                .expect("next colour"),
        );
        undo_stack.push(op);
    }
    assert_eq!(model, final_model);
    for y in 0..16i64 {
        for x in 0..16i64 {
            match final_model[y as usize][x as usize] {
                Some(hex) => assert_eq!(hex_of(&mut t.app, &doc, x, y), hex),
                None => assert_eq!(alpha_of(&mut t.app, &doc, x, y), 0),
            }
        }
    }
    // A soak document also survives save/reopen with identical preview.
    let ws = TempWorkspace::new("p9-soak");
    t.app.set_workspace_root(ws.root()).expect("root");
    let preview_before = assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("target", "document".into()),
            ("scale", 1.into()),
        ]),
        &ui(),
    ))
    .clone();
    assert_ok(&call(
        &mut t.app,
        "save_document",
        obj(vec![
            ("document_id", doc.clone().into()),
            ("path", "soak.pixora".into()),
        ]),
        &ui(),
    ));
    assert_ok(&call(
        &mut t.app,
        "close_document",
        obj(vec![("document_id", doc.clone().into())]),
        &ui(),
    ));
    let reopened = assert_ok(&call(
        &mut t.app,
        "open_document",
        obj(vec![("path", "soak.pixora".into())]),
        &ui(),
    ))
    .clone();
    let reopened_id = s(&reopened, "document_id").to_string();
    let preview_after = assert_ok(&call(
        &mut t.app,
        "get_document_preview",
        obj(vec![
            ("document_id", reopened_id.into()),
            ("target", "document".into()),
            ("scale", 1.into()),
        ]),
        &ui(),
    ))
    .clone();
    assert_eq!(
        s(&preview_before, "preview.bytes_base64"),
        s(&preview_after, "preview.bytes_base64")
    );
}
