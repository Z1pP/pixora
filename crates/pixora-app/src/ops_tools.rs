//! Interactive tool sessions (API-level `begin_tool_session` / `tool_pointer` /
//! `tool_end` / `tool_cancel`), context colour setters and artifact deletion.
//!
//! Sessions accumulate normalized pointer events (including nested `event`
//! payloads, pressure and modifiers), emit live previews with the derived
//! primitive, and translate the finished gesture into the same programmatic
//! API primitives (`draw_polyline`, `draw_line`, `draw_rectangle`,
//! `draw_ellipse`, `fill_area`, `erase_stroke`, `create_selection`,
//! `move_layer_content`/`move_selection`, `sample_color`, `ViewIntent`).

use pixora_core::geometry::{IntRect, Rect};
use pixora_core::tools::{
    snap_to_angle, Brush, BrushShape, PointerEvent, PointerEventKind, ToolPreview, ToolSession,
};
use pixora_core::util::{CoreError, CoreResult, DocumentId, ErrorCode, JsonValue, SessionId, TransactionId};

use crate::app::{PixoraApp, ToolSessionRuntime};
use crate::mutations;
use crate::mutations::draw::parse_brush;
use crate::ops_document::context_color_update;
use crate::params::{
    bool_or, field_error, opt_f64, opt_i64, opt_str, parse_artifact_id, parse_session_id, req_str,
};
use crate::types::{scope, CallOptions, PrincipalKind, TxState};

const SESSION_KEYS: &[&str] = &[
    "brush",
    "size",
    "shape",
    "modifiers",
    "pointer",
    "event",
    "pressure_size",
    "angle_snap",
    "points",
    "pixel_perfect",
];

fn session_id_from_params(params: &JsonValue) -> CoreResult<SessionId> {
    parse_session_id(req_str(params, "session_id")?)
}

fn point_json(point: &PointerEvent) -> JsonValue {
    JsonValue::object([("x", point.x.into()), ("y", point.y.into())])
}

fn rect_json(rect: Rect) -> JsonValue {
    JsonValue::object([
        ("x", i64::from(rect.x).into()),
        ("y", i64::from(rect.y).into()),
        ("width", i64::from(rect.width).into()),
        ("height", i64::from(rect.height).into()),
    ])
}

fn brush_json(brush: &Brush) -> JsonValue {
    JsonValue::object([
        ("size", i64::from(brush.size).into()),
        ("shape", brush.shape.as_str().into()),
    ])
}

fn strip_keys(params: &mut JsonValue, keys: &[&str]) {
    if let Some(obj) = params.as_object_mut() {
        for key in keys {
            obj.remove(*key);
        }
    }
}

fn modifier_flag(value: &JsonValue, key: &str) -> bool {
    match value {
        JsonValue::Object(map) => map.get(key).and_then(JsonValue::as_bool).unwrap_or(false),
        JsonValue::Array(items) => items
            .iter()
            .any(|item| item.as_str().is_some_and(|text| text.eq_ignore_ascii_case(key))),
        _ => false,
    }
}

fn last_modifier(points: &[PointerEvent], key: &str) -> bool {
    points
        .iter()
        .rev()
        .find_map(|point| point.modifiers.as_ref().map(|mods| modifier_flag(mods, key)))
        .unwrap_or(false)
}

fn parse_pointer_object(value: &JsonValue, default_kind: &str) -> CoreResult<PointerEvent> {
    let Some(obj) = value.as_object() else {
        return Err(field_error("pointer", "pointer must be an object"));
    };
    let kind_raw = obj
        .get("kind")
        .or_else(|| obj.get("type"))
        .and_then(JsonValue::as_str)
        .unwrap_or(default_kind);
    let kind = PointerEventKind::parse(kind_raw)?;
    if kind == PointerEventKind::Cancel {
        return Ok(PointerEvent::new(kind, 0, 0));
    }
    let x = obj
        .get("x")
        .and_then(JsonValue::as_i64)
        .ok_or_else(|| field_error("pointer.x", "pointer x must be an integer"))?;
    let y = obj
        .get("y")
        .and_then(JsonValue::as_i64)
        .ok_or_else(|| field_error("pointer.y", "pointer y must be an integer"))?;
    let pressure = match obj.get("pressure").filter(|value| !value.is_null()) {
        Some(value) => Some(
            value
                .as_f64()
                .ok_or_else(|| field_error("pointer.pressure", "pressure must be a number"))?,
        ),
        None => None,
    };
    let modifiers = obj.get("modifiers").filter(|value| !value.is_null()).cloned();
    Ok(PointerEvent {
        kind,
        x,
        y,
        pressure,
        modifiers,
    })
}

fn pointer_from_params(params: &JsonValue) -> CoreResult<PointerEvent> {
    if let Some(nested) = params.get("event").filter(|value| !value.is_null()) {
        if nested.as_object().is_none() {
            return Err(field_error("event", "event must be an object"));
        }
        return parse_pointer_object(nested, "move");
    }
    parse_pointer_object(params, "move")
}

const CONTROL_KEYS: &[&str] = &[
    "tool_id",
    "document_id",
    "parameters",
    "session_id",
    "transaction_id",
    "expected_revision",
    "context_id",
    "idempotency_key",
    "id",
];

/// Extracts the tool parameter object from a session begin/pointer payload.
fn tool_base_params(params: &JsonValue) -> JsonValue {
    let mut out = JsonValue::empty_object();
    if let Some(JsonValue::Object(inner)) = params.get("parameters") {
        for (key, value) in inner {
            out.insert(key.clone(), value.clone());
        }
    }
    if let Some(obj) = params.as_object() {
        for (key, value) in obj {
            if CONTROL_KEYS.contains(&key.as_str()) {
                continue;
            }
            out.insert(key.clone(), value.clone());
        }
    }
    out
}

fn tool_operation_base(document_id: &DocumentId, stored_params: &JsonValue) -> JsonValue {
    let mut base = tool_base_params(stored_params);
    base.insert("document_id", document_id.as_str().to_string());
    if let Some(context_id) = stored_params.get("context_id").filter(|v| !v.is_null()) {
        base.insert("context_id", context_id.clone());
    }
    base
}

/// Rebuilds the transaction overlay from the committed base using the current
/// gesture as a live preview. Preview failures are ignored; the overlay is
/// reset again before the authoritative `tool_end` mutation.
fn stage_tool_preview(
    app: &mut PixoraApp,
    document_id: &DocumentId,
    tx_id: &TransactionId,
    tool_id: &str,
    stored_params: &JsonValue,
    points: &[PointerEvent],
    options: &CallOptions,
) {
    let base = tool_operation_base(document_id, stored_params);
    let Ok((operation, op_params)) = derive_primitive(tool_id, &base, points) else {
        return;
    };
    let Ok(context_id) = app.combine_context_id(&op_params, options) else {
        return;
    };
    let Ok(env) = app.op_env(&options.principal, document_id, context_id.as_ref()) else {
        return;
    };
    let Some(doc) = app.documents.get_mut(document_id) else {
        return;
    };
    let Some(active) = doc.active.as_mut().filter(|active| &active.id == tx_id) else {
        return;
    };
    if active.scope.reset_staged().is_err() {
        return;
    }
    let applied = match active.scope.mutator_mut() {
        Ok(mutator) => mutations::apply(&env, mutator, &operation, &op_params).is_ok(),
        Err(_) => false,
    };
    if !applied {
        let _ = active.scope.reset_staged();
    }
}

fn nice_bounds(points: &[PointerEvent]) -> Option<IntRect> {
    let mut bounds: Option<IntRect> = None;
    for point in points {
        let cell = IntRect {
            x0: point.x,
            y0: point.y,
            x1: point.x + 1,
            y1: point.y + 1,
        };
        bounds = Some(match bounds {
            Some(b) => b.union(&cell),
            None => cell,
        });
    }
    bounds
}

fn rect_from_two(a: &PointerEvent, b: &PointerEvent) -> Rect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = a.x.max(b.x);
    let y1 = a.y.max(b.y);
    Rect::new(x0 as i32, y0 as i32, (x1 - x0 + 1) as u32, (y1 - y0 + 1) as u32)
}

fn rect_from_coords(ax: i64, ay: i64, bx: i64, by: i64) -> Rect {
    let x0 = ax.min(bx);
    let y0 = ay.min(by);
    let x1 = ax.max(bx);
    let y1 = ay.max(by);
    Rect::new(x0 as i32, y0 as i32, (x1 - x0 + 1) as u32, (y1 - y0 + 1) as u32)
}

fn points_to_json(points: &[PointerEvent]) -> JsonValue {
    JsonValue::Array(points.iter().map(point_json).collect())
}

/// Drops consecutive duplicate positions (e.g. an `up` event repeating the
/// last `move` coordinate) so a stroke never stamps the same pixel twice.
fn unique_positions(points: &[PointerEvent]) -> Vec<PointerEvent> {
    let mut out: Vec<PointerEvent> = Vec::with_capacity(points.len());
    for point in points {
        if out
            .last()
            .is_some_and(|last| last.x == point.x && last.y == point.y)
        {
            continue;
        }
        out.push(point.clone());
    }
    out
}

fn build_view_intent(params: &JsonValue, points: &[PointerEvent]) -> JsonValue {
    let mut obj = JsonValue::object([("type", "zoom".into())]);
    let direction = opt_str(params, "direction").ok().flatten().unwrap_or("in");
    obj.insert("direction", direction.to_string());
    let factor = opt_f64(params, "factor").ok().flatten();
    let delta = opt_f64(params, "delta").ok().flatten();
    let set = opt_f64(params, "zoom")
        .ok()
        .flatten()
        .or_else(|| opt_f64(params, "set").ok().flatten());
    if let Some(factor) = factor {
        obj.insert("factor", JsonValue::Float(factor));
    } else if let Some(delta) = delta {
        obj.insert("delta", JsonValue::Float(delta));
    } else if let Some(set) = set {
        obj.insert("set", JsonValue::Float(set));
    } else if matches!(direction, "in" | "out") {
        obj.insert("factor", JsonValue::Float(1.25));
    }
    if let Some(anchor) = params.get("anchor").filter(|v| !v.is_null()) {
        obj.insert("anchor", anchor.clone());
    } else if let Some(last) = points.last() {
        obj.insert(
            "anchor",
            JsonValue::object([("x", last.x.into()), ("y", last.y.into())]),
        );
    }
    if let Some(fit) = params.get("fit").and_then(JsonValue::as_bool) {
        obj.insert("fit", fit);
    }
    if let Some(pan) = params.get("pan").filter(|v| !v.is_null()) {
        obj.insert("pan", pan.clone());
    }
    obj
}

fn preview_params_summary(params: &JsonValue) -> JsonValue {
    let mut summary = params.clone();
    if let Some(obj) = summary.as_object_mut() {
        obj.remove("points");
        obj.remove("color");
        obj.remove("brush");
        obj.remove("context_id");
        obj.remove("expected_revision");
        obj.remove("idempotency_key");
    }
    summary
}

fn derive_primitive(
    tool_id: &str,
    base: &JsonValue,
    points: &[PointerEvent],
) -> CoreResult<(String, JsonValue)> {
    let first = points.first();
    let last = points.last();
    match tool_id {
        "pencil" => {
            let brush = parse_brush(base, 1)?;
            let unique = unique_positions(points);
            let Some(start) = unique.first() else {
                return Err(CoreError::invalid_argument(
                    "pencil gesture requires at least one pointer point",
                ));
            };
            let mut params = base.clone();
            strip_keys(&mut params, SESSION_KEYS);
            strip_keys(&mut params, &["width"]);
            let shift_line = last_modifier(points, "shift") || bool_or(base, "line_mode", false)?;
            if shift_line && unique.len() >= 2 {
                let end = unique.last().expect("non-empty");
                params.insert("from", point_json(start));
                params.insert("to", point_json(end));
                params.insert("brush", brush_json(&brush));
                params.insert("width", i64::from(brush.size));
                return Ok(("draw_line".into(), params));
            }
            if unique.len() == 1 {
                if brush.shape == BrushShape::Pixel || brush.size <= 1 {
                    params.insert("x", start.x);
                    params.insert("y", start.y);
                    return Ok(("draw_pixel".into(), params));
                }
                params.insert("points", JsonValue::array([point_json(start), point_json(start)]));
                params.insert("brush", brush_json(&brush));
                params.insert("width", i64::from(brush.size));
                return Ok(("draw_polyline".into(), params));
            }
            params.insert("points", points_to_json(&unique));
            params.insert("brush", brush_json(&brush));
            params.insert("width", i64::from(brush.size));
            Ok(("draw_polyline".into(), params))
        }
        "eraser" => {
            let brush = parse_brush(base, 1)?;
            let unique = unique_positions(points);
            if unique.is_empty() {
                return Err(CoreError::invalid_argument(
                    "eraser gesture requires pointer points",
                ));
            }
            let mut params = base.clone();
            strip_keys(&mut params, SESSION_KEYS);
            strip_keys(&mut params, &["width"]);
            params.insert("points", points_to_json(&unique));
            params.insert("brush", brush_json(&brush));
            params.insert("width", i64::from(brush.size));
            Ok(("erase_stroke".into(), params))
        }
        "line" => {
            let brush = parse_brush(base, 1)?;
            let Some(start) = first else {
                return Err(CoreError::invalid_argument(
                    "line gesture requires pointer points",
                ));
            };
            let mut end = last.unwrap_or(start).clone();
            let snap = bool_or(base, "angle_snap", false)? || last_modifier(points, "shift");
            if snap {
                let snapped = snap_to_angle(
                    pixora_core::geometry::Point::new(start.x as i32, start.y as i32),
                    pixora_core::geometry::Point::new(end.x as i32, end.y as i32),
                );
                end.x = i64::from(snapped.x);
                end.y = i64::from(snapped.y);
            }
            let mut params = base.clone();
            strip_keys(&mut params, SESSION_KEYS);
            strip_keys(&mut params, &["width"]);
            params.insert("from", point_json(start));
            params.insert("to", point_json(&end));
            params.insert("brush", brush_json(&brush));
            params.insert("width", i64::from(brush.size));
            Ok(("draw_line".into(), params))
        }
        "rectangle" | "filled_rectangle" | "ellipse" | "filled_ellipse" => {
            let (Some(first), Some(last)) = (first, last) else {
                return Err(CoreError::invalid_argument(
                    "shape gesture requires pointer points",
                ));
            };
            let brush = parse_brush(base, 1)?;
            let rect = rect_from_two(first, last);
            let mut params = base.clone();
            strip_keys(&mut params, SESSION_KEYS);
            strip_keys(&mut params, &["width"]);
            params.insert("rect", rect_json(rect));
            params.insert("width", i64::from(brush.size));
            if tool_id == "filled_rectangle" || tool_id == "filled_ellipse" {
                params.insert("filled", true);
            }
            let op = if tool_id.contains("rectangle") {
                "draw_rectangle"
            } else {
                "draw_ellipse"
            };
            Ok((op.into(), params))
        }
        "paint_bucket" => {
            let x = first
                .map(|point| point.x)
                .or_else(|| base.get("x").and_then(JsonValue::as_i64))
                .ok_or_else(|| {
                    CoreError::invalid_argument("paint_bucket gesture requires a pointer point or x/y")
                })?;
            let y = first
                .map(|point| point.y)
                .or_else(|| base.get("y").and_then(JsonValue::as_i64))
                .ok_or_else(|| {
                    CoreError::invalid_argument("paint_bucket gesture requires a pointer point or x/y")
                })?;
            let mut params = base.clone();
            strip_keys(&mut params, SESSION_KEYS);
            strip_keys(&mut params, &["width", "x", "y"]);
            params.insert("x", x);
            params.insert("y", y);
            let sample_merged = bool_or(base, "sample_merged", false)?;
            if let Some(obj) = params.as_object_mut() {
                obj.remove("sample_merged");
            }
            if sample_merged && params.get("source").is_none() {
                params.insert("source", JsonValue::String("visible_composite".into()));
            }
            Ok(("fill_area".into(), params))
        }
        "move" => {
            let dx_dy = opt_i64(base, "dx")?.zip(opt_i64(base, "dy")?);
            let (dx, dy) = match dx_dy {
                Some((dx, dy)) => (dx, dy),
                None => match (first, last) {
                    (Some(first), Some(last)) => (last.x - first.x, last.y - first.y),
                    _ => {
                        return Err(CoreError::invalid_argument(
                            "move gesture requires dx/dy or at least two pointer points",
                        ));
                    }
                },
            };
            let mode = opt_str(base, "mode")?.unwrap_or("cel");
            let mut params = base.clone();
            strip_keys(&mut params, SESSION_KEYS);
            strip_keys(&mut params, &["width", "dx", "dy", "mode"]);
            params.insert("dx", dx);
            params.insert("dy", dy);
            match mode {
                "cel" => Ok(("move_layer_content".into(), params)),
                "pixels" => Ok(("move_selection".into(), params)),
                other => Err(field_error("mode", format!("Unsupported move mode: {other:?}"))),
            }
        }
        "selection" => {
            // `shape` here is the selection shape (not the brush shape), so it
            // must survive key stripping.
            let mut params = base.clone();
            if let Some(obj) = params.as_object_mut() {
                for key in [
                    "brush",
                    "size",
                    "modifiers",
                    "pointer",
                    "event",
                    "pressure_size",
                    "angle_snap",
                    "points",
                    "pixel_perfect",
                    "width",
                ] {
                    obj.remove(key);
                }
            }
            if params.get("shape").is_some_and(|v| !v.is_null()) {
                return Ok(("create_selection".into(), params));
            }
            let (Some(first), Some(last)) = (first, last) else {
                return Err(CoreError::invalid_argument(
                    "selection gesture requires a shape parameter or pointer points",
                ));
            };
            let rect = rect_from_two(first, last);
            params.insert(
                "shape",
                JsonValue::object([
                    ("type", "rectangle".into()),
                    ("x", i64::from(rect.x).into()),
                    ("y", i64::from(rect.y).into()),
                    ("width", i64::from(rect.width).into()),
                    ("height", i64::from(rect.height).into()),
                ]),
            );
            Ok(("create_selection".into(), params))
        }
        "zoom" | "eyedropper" => Err(CoreError::invalid_argument(format!(
            "Tool {tool_id:?} is view/read-only and has no mutation primitive"
        ))),
        other => Err(CoreError::invalid_argument(format!(
            "Tool {other:?} does not support pointer sessions"
        ))),
    }
}

#[allow(clippy::too_many_arguments)]
fn begin_tool_session(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let tool_id = req_str(params, "tool_id")?.to_string();
    let Some(descriptor) = app.tools.get(&tool_id).cloned() else {
        return Err(field_error("tool_id", format!("Unknown tool: {tool_id}")));
    };
    if !descriptor.supports_pointer_stream {
        return Err(field_error(
            "tool_id",
            format!("Tool {tool_id} does not support interactive sessions"),
        ));
    }
    if params.get("transaction_id").is_some_and(|v| !v.is_null()) {
        return Err(field_error(
            "transaction_id",
            "Interactive tool sessions manage their own transaction",
        ));
    }
    let doc_id = app.doc_id_from_params(params, true)?;
    if !app.documents.contains_key(&doc_id) {
        return Err(crate::app::document_not_found(&doc_id));
    }
    let expected = PixoraApp::combine_expected_revision(params, options)?;
    if descriptor.mutates_document {
        app.require_scope(&options.principal, scope::DOCUMENTS_WRITE)?;
    }
    let label = format!("tool:{tool_id}");
    let tx_id: Option<TransactionId> = if descriptor.mutates_document {
        let (tx, ..) = app.start_transaction_internal(
            &doc_id,
            &options.principal,
            Some(label.clone()),
            None,
            expected,
            true,
        )?;
        Some(tx)
    } else {
        None
    };
    let mut core = ToolSession::new(tool_id.clone());
    if let Err(error) = core.begin(params.clone()) {
        if let Some(tx) = &tx_id {
            rollback_failed_session(app, tx, &options.principal);
        }
        return Err(error);
    }
    let stored_params = params.clone();
    let initial_pointer = params
        .get("pointer")
        .filter(|value| !value.is_null())
        .or_else(|| params.get("event").filter(|value| !value.is_null()));
    if let Some(raw) = initial_pointer {
        let result = parse_pointer_object(raw, "down").and_then(|event| core.pointer(event));
        if let Err(error) = result {
            if let Some(tx) = &tx_id {
                rollback_failed_session(app, tx, &options.principal);
            }
            return Err(error);
        }
    }
    let mut preview_json = None;
    if !core.points().is_empty() {
        let points = core.points().to_vec();
        let (preview, json) = preview_for_pointer(&tool_id, &points, &stored_params);
        core.set_preview(preview);
        if tool_id == "zoom" {
            core.set_view_intent(build_view_intent(&stored_params, &points));
        }
        preview_json = Some(json);
    }
    if let Some(tx) = &tx_id {
        let initial_points = core.points().to_vec();
        if !initial_points.is_empty() {
            stage_tool_preview(
                app,
                &doc_id,
                tx,
                &tool_id,
                &stored_params,
                &initial_points,
                options,
            );
        }
    }
    let session_id = app.ids.next_session_id();
    let runtime = ToolSessionRuntime {
        principal_id: options.principal.id.clone(),
        document_id: doc_id.clone(),
        tool_id: tool_id.clone(),
        tx_id: tx_id.clone(),
        core,
        last_preview: preview_json.clone(),
        stored_params,
    };
    app.tool_sessions.insert(session_id.clone(), runtime);
    let mut data = JsonValue::object([
        ("session_id", session_id.as_str().to_string().into()),
        ("tool_id", tool_id.into()),
        ("state", "active".into()),
        ("document_id", doc_id.as_str().to_string().into()),
        ("mutates_document", descriptor.mutates_document.into()),
        ("no_change", false.into()),
    ]);
    if let Some(tx) = &tx_id {
        data.insert("transaction_id", tx.as_str().to_string());
        if let Some(record) = app.transactions.get(tx) {
            let mut lease = JsonValue::object([
                ("transaction_id", tx.as_str().to_string().into()),
                ("holder_kind", record.holder_kind.as_str().into()),
                ("expires_at", record.expires_at_ms.into()),
            ]);
            if let Some(obj) = lease.as_object_mut() {
                obj.insert("kind".to_string(), record.holder_kind.as_str().into());
            }
            data.insert("lease", lease);
        }
    }
    if let Some(preview) = preview_json {
        data.insert("preview", preview);
    }
    if let Some(intent) = app
        .tool_sessions
        .get(&session_id)
        .and_then(|runtime| runtime.core.view_intent().cloned())
    {
        data.insert("view_intent", intent);
    }
    app.emit_context_changed(&doc_id, "tool_session_started");
    Ok(data)
}

fn preview_for_pointer(
    tool_id: &str,
    points: &[PointerEvent],
    params: &JsonValue,
) -> (ToolPreview, JsonValue) {
    let derived = derive_primitive(tool_id, params, points).ok();
    let (kind, mut bounds) = match tool_id {
        "pencil" | "eraser" => ("stroke", nice_bounds(points).and_then(|b| b.to_rect())),
        "line" => {
            let bounds = match (points.first(), points.last()) {
                (Some(first), Some(last)) => Some(rect_from_two(first, last)),
                _ => None,
            };
            ("shape", bounds)
        }
        "rectangle" | "filled_rectangle" | "ellipse" | "filled_ellipse" | "selection" => {
            let bounds = match (points.first(), points.last()) {
                (Some(first), Some(last)) => Some(rect_from_two(first, last)),
                _ => None,
            };
            ("shape", bounds)
        }
        "zoom" => ("view", None),
        "eyedropper" => ("pick", None),
        _ => ("pointer", None),
    };
    if tool_id == "line" {
        if let Some((op, op_params)) = &derived {
            if op == "draw_line" {
                let from = op_params.get("from").and_then(|v| v.get("x").zip(v.get("y")));
                let to = op_params.get("to").and_then(|v| v.get("x").zip(v.get("y")));
                if let (Some((fx, fy)), Some((tx, ty))) = (from, to) {
                    if let (Some(fx), Some(fy), Some(tx), Some(ty)) =
                        (fx.as_i64(), fy.as_i64(), tx.as_i64(), ty.as_i64())
                    {
                        bounds = Some(rect_from_coords(fx, fy, tx, ty));
                    }
                }
            }
        }
    }
    let mut data = JsonValue::object([
        ("point_count", points.len().into()),
        (
            "last",
            points.last().map_or(JsonValue::Null, |p| {
                JsonValue::object([("x", p.x.into()), ("y", p.y.into())])
            }),
        ),
    ]);
    if let Some((op, op_params)) = &derived {
        data.insert("primitive", JsonValue::String(op.clone()));
        data.insert("derived", preview_params_summary(op_params));
    }
    if tool_id == "zoom" {
        data.insert("view_intent", build_view_intent(params, points));
    }
    let preview = ToolPreview {
        tool_id: tool_id.to_string(),
        kind: kind.to_string(),
        bounds,
        point_count: points.len(),
        data: data.clone(),
    };
    let json = preview.to_json();
    (preview, json)
}

fn rollback_failed_session(app: &mut PixoraApp, tx_id: &TransactionId, principal: &crate::types::Principal) {
    if let Some(record) = app.transactions.get(tx_id) {
        if record.principal_id != principal.id {
            return;
        }
    }
    let _ = app.rollback_transaction_internal(tx_id, principal);
}

fn tool_pointer(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let session_id = session_id_from_params(params)?;
    let Some(runtime) = app.tool_sessions.get_mut(&session_id) else {
        return Err(CoreError::new(
            ErrorCode::SessionNotFound,
            format!("Tool session {session_id} not found"),
        )
        .with_details(JsonValue::object([
            ("entity", "session".into()),
            ("id", session_id.as_str().into()),
        ])));
    };
    if runtime.principal_id != options.principal.id {
        return Err(CoreError::new(
            ErrorCode::PermissionDenied,
            "Tool session belongs to another principal",
        ));
    }
    let event = pointer_from_params(params)?;
    let existing = runtime.core.points().to_vec();
    if event.kind != PointerEventKind::Cancel {
        if existing.is_empty() && event.kind != PointerEventKind::Down {
            let tx_id = runtime.tx_id.clone();
            app.tool_sessions.remove(&session_id);
            if let Some(tx) = tx_id {
                rollback_failed_session(app, &tx, &options.principal);
            }
            return Err(field_error(
                "kind",
                "Gesture must start with a 'down' pointer event",
            ));
        }
        if existing
            .last()
            .is_some_and(|point| point.kind == PointerEventKind::Up)
        {
            let tx_id = runtime.tx_id.clone();
            app.tool_sessions.remove(&session_id);
            if let Some(tx) = tx_id {
                rollback_failed_session(app, &tx, &options.principal);
            }
            return Err(field_error("kind", "Pointer gesture already ended with 'up'"));
        }
    }
    let cancelling = event.kind == PointerEventKind::Cancel;
    let stage_preview = matches!(event.kind, PointerEventKind::Down | PointerEventKind::Move);
    if let Err(error) = runtime.core.pointer(event) {
        let tx_id = runtime.tx_id.clone();
        app.tool_sessions.remove(&session_id);
        if let Some(tx) = tx_id {
            rollback_failed_session(app, &tx, &options.principal);
        }
        return Err(error);
    }
    if cancelling {
        let runtime = app.tool_sessions.remove(&session_id).expect("checked");
        let tx_id = runtime.tx_id;
        let mut rolled_back = false;
        let mut revision = app.doc(&runtime.document_id)?.engine.snapshot().revision();
        if let Some(tx) = tx_id {
            let outcome = app.rollback_transaction_internal(&tx, &options.principal)?;
            rolled_back = outcome
                .get("rolled_back")
                .and_then(JsonValue::as_bool)
                .unwrap_or(false);
            revision = outcome
                .get("revision")
                .and_then(JsonValue::as_i64)
                .unwrap_or(revision as i64) as u64;
        }
        return Ok(JsonValue::object([
            ("session_id", session_id.as_str().to_string().into()),
            ("tool_id", runtime.tool_id.into()),
            ("state", "cancelled".into()),
            ("rolled_back", rolled_back.into()),
            ("revision", revision.into()),
            ("no_change", true.into()),
        ]));
    }
    let points: Vec<PointerEvent> = runtime.core.points().to_vec();
    let (preview, preview_json) = preview_for_pointer(&runtime.tool_id, &points, &runtime.stored_params);
    runtime.core.set_preview(preview);
    runtime.last_preview = Some(preview_json.clone());
    if runtime.tool_id == "zoom" {
        runtime
            .core
            .set_view_intent(build_view_intent(&runtime.stored_params, &points));
    }
    let state = runtime.core.state().as_str().to_string();
    let tool_id = runtime.tool_id.clone();
    let document_id = runtime.document_id.clone();
    let tx_id = runtime.tx_id.clone();
    let stored_params = if stage_preview {
        Some(runtime.stored_params.clone())
    } else {
        None
    };
    let view_intent = runtime.core.view_intent().cloned();
    if let (Some(tx_id), Some(stored_params)) = (tx_id.as_ref(), stored_params.as_ref()) {
        stage_tool_preview(
            app,
            &document_id,
            tx_id,
            &tool_id,
            stored_params,
            &points,
            options,
        );
    }
    let mut data = JsonValue::object([
        ("session_id", session_id.as_str().to_string().into()),
        ("tool_id", tool_id.into()),
        ("state", state.into()),
        ("preview", preview_json),
        ("no_change", true.into()),
    ]);
    if let Some(intent) = view_intent {
        data.insert("view_intent", intent);
    }
    Ok(data)
}

fn add_active_to_doc(
    app: &mut PixoraApp,
    doc_id: &pixora_core::util::DocumentId,
    active: crate::app::ActiveTransaction,
) {
    if let Some(doc) = app.documents.get_mut(doc_id) {
        doc.active = Some(active);
    }
}

fn tool_end(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let session_id = session_id_from_params(params)?;
    let Some(runtime) = app.tool_sessions.remove(&session_id) else {
        return Err(CoreError::new(
            ErrorCode::SessionNotFound,
            format!("Tool session {session_id} not found"),
        )
        .with_details(JsonValue::object([
            ("entity", "session".into()),
            ("id", session_id.as_str().into()),
        ])));
    };
    if runtime.principal_id != options.principal.id {
        app.tool_sessions.insert(session_id, runtime);
        return Err(CoreError::new(
            ErrorCode::PermissionDenied,
            "Tool session belongs to another principal",
        ));
    }
    let ToolSessionRuntime {
        tool_id,
        document_id,
        tx_id,
        mut core,
        stored_params,
        ..
    } = runtime;
    if let Some(tx_id) = &tx_id {
        if let Some(record) = app.transactions.get(tx_id) {
            let expired = match record.state {
                TxState::Expired => Some(
                    CoreError::new(
                        ErrorCode::TransactionExpired,
                        format!("Transaction {tx_id} has expired"),
                    )
                    .with_details(JsonValue::object([
                        ("transaction_id", tx_id.as_str().into()),
                        ("state", "expired".into()),
                    ])),
                ),
                TxState::Revoked => Some(
                    CoreError::new(
                        ErrorCode::LeaseRevoked,
                        format!("Transaction {tx_id} was revoked"),
                    )
                    .with_details(JsonValue::object([
                        ("transaction_id", tx_id.as_str().into()),
                        ("state", "revoked".into()),
                    ])),
                ),
                TxState::Committed | TxState::RolledBack => Some(
                    CoreError::new(
                        ErrorCode::Conflict,
                        format!("Transaction {tx_id} is already {}", record.state.as_str()),
                    )
                    .with_details(JsonValue::object([
                        ("transaction_id", tx_id.as_str().into()),
                        ("state", record.state.as_str().into()),
                    ])),
                ),
                _ => None,
            };
            if let Some(error) = expired {
                return Err(error);
            }
        }
    }
    core.finish()?;
    let base = tool_operation_base(&document_id, &stored_params);
    let points: Vec<PointerEvent> = core.points().to_vec();
    if tx_id.is_none() {
        // Read-only tools: zoom returns a ViewIntent; eyedropper picks a colour.
        if tool_id == "zoom" {
            let intent = build_view_intent(&stored_params, &points);
            app.emit_context_changed(&document_id, "tool_session_ended");
            return Ok(JsonValue::object([
                ("session_id", session_id.as_str().to_string().into()),
                ("tool_id", tool_id.clone().into()),
                ("state", "committed".into()),
                ("view_intent", intent),
                ("no_change", true.into()),
            ]));
        }
        if tool_id == "eyedropper" {
            let mut sample_params = base.clone();
            if let Some(last) = points.last() {
                sample_params.insert("x", last.x);
                sample_params.insert("y", last.y);
            }
            if sample_params.get("x").is_none() || sample_params.get("y").is_none() {
                return Err(CoreError::invalid_argument(
                    "eyedropper session requires a pointer point or x/y",
                ));
            }
            strip_keys(&mut sample_params, &["pointer", "event", "modifiers"]);
            let sample = mutations::read_only_ops(app, "sample_color", &sample_params, options)?;
            app.emit_context_changed(&document_id, "tool_session_ended");
            return Ok(JsonValue::object([
                ("session_id", session_id.as_str().to_string().into()),
                ("tool_id", tool_id.clone().into()),
                ("state", "committed".into()),
                ("sample", sample),
                ("no_change", true.into()),
            ]));
        }
        app.emit_context_changed(&document_id, "tool_session_ended");
        return Ok(JsonValue::object([
            ("session_id", session_id.as_str().to_string().into()),
            ("tool_id", tool_id.clone().into()),
            ("state", "committed".into()),
            ("no_change", true.into()),
        ]));
    }
    app.require_scope(&options.principal, scope::DOCUMENTS_WRITE)?;
    let tx_id = tx_id.expect("checked");
    let (operation, op_params) = match derive_primitive(&tool_id, &base, &points) {
        Ok(value) => value,
        Err(error) => {
            rollback_failed_session(app, &tx_id, &options.principal);
            return Err(error);
        }
    };
    let context_id = match app.combine_context_id(&op_params, options) {
        Ok(value) => value,
        Err(error) => {
            rollback_failed_session(app, &tx_id, &options.principal);
            return Err(error);
        }
    };
    let env = match app.op_env(&options.principal, &document_id, context_id.as_ref()) {
        Ok(env) => env,
        Err(error) => {
            rollback_failed_session(app, &tx_id, &options.principal);
            return Err(error);
        }
    };
    let Some(mut active) = app
        .documents
        .get_mut(&document_id)
        .and_then(|doc| doc.active.take())
        .filter(|a| a.id == tx_id)
    else {
        return Err(CoreError::new(
            ErrorCode::TransactionExpired,
            "Tool session transaction is no longer active",
        ));
    };
    let op_result = {
        if let Err(error) = active.scope.reset_staged() {
            active.state = TxState::Failed;
            add_active_to_doc(app, &document_id, active);
            rollback_failed_session(app, &tx_id, &options.principal);
            return Err(error);
        }
        let mutator = active.scope.mutator_mut()?;
        mutations::apply(&env, mutator, &operation, &op_params)
    };
    let op_data = match op_result {
        Ok(data) => data,
        Err(error) => {
            active.state = TxState::Failed;
            add_active_to_doc(app, &document_id, active);
            rollback_failed_session(app, &tx_id, &options.principal);
            return Err(error);
        }
    };
    active.state = if active.scope.mutator().is_some_and(|m| m.has_changes()) {
        TxState::Staging
    } else {
        TxState::Open
    };
    add_active_to_doc(app, &document_id, active);
    if let Some(record) = app.transactions.get_mut(&tx_id) {
        record.state = TxState::Staging;
    }
    let label = format!("tool:{tool_id}");
    let commit_data =
        app.commit_transaction_internal(&tx_id, &options.principal, options, Some(label), None)?;
    let revision = commit_data.get("revision").cloned().unwrap_or(JsonValue::Null);
    let undo_entry_id = commit_data
        .get("undo_entry_id")
        .cloned()
        .unwrap_or(JsonValue::Null);
    let no_change = commit_data
        .get("no_change")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    app.emit_context_changed(&document_id, "tool_session_ended");
    Ok(JsonValue::object([
        ("session_id", session_id.as_str().to_string().into()),
        ("tool_id", tool_id.into()),
        ("state", "committed".into()),
        ("primitive", operation.into()),
        ("document_id", document_id.as_str().to_string().into()),
        ("transaction_id", tx_id.as_str().to_string().into()),
        ("revision", revision),
        ("undo_entry_id", undo_entry_id),
        ("no_change", no_change.into()),
        ("result", op_data),
    ]))
}

fn tool_cancel(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let session_id = session_id_from_params(params)?;
    let Some(runtime) = app.tool_sessions.remove(&session_id) else {
        return Err(CoreError::new(
            ErrorCode::SessionNotFound,
            format!("Tool session {session_id} not found"),
        )
        .with_details(JsonValue::object([
            ("entity", "session".into()),
            ("id", session_id.as_str().into()),
        ])));
    };
    if runtime.principal_id != options.principal.id {
        app.tool_sessions.insert(session_id, runtime);
        return Err(CoreError::new(
            ErrorCode::PermissionDenied,
            "Tool session belongs to another principal",
        ));
    }
    let mut rolled_back = false;
    let mut revision = app.doc(&runtime.document_id)?.engine.snapshot().revision();
    if let Some(tx_id) = &runtime.tx_id {
        let outcome = app.rollback_transaction_internal(tx_id, &options.principal)?;
        rolled_back = outcome
            .get("rolled_back")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false);
        revision = outcome
            .get("revision")
            .and_then(JsonValue::as_i64)
            .unwrap_or(revision as i64) as u64;
    }
    let doc_id = runtime.document_id.clone();
    app.emit_context_changed(&doc_id, "tool_session_cancelled");
    Ok(JsonValue::object([
        ("session_id", session_id.as_str().to_string().into()),
        ("tool_id", runtime.tool_id.into()),
        ("state", "cancelled".into()),
        ("rolled_back", rolled_back.into()),
        ("revision", revision.into()),
        ("no_change", true.into()),
    ]))
}

fn delete_artifact(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::EXPORT)?;
    let artifact_id = parse_artifact_id(req_str(params, "artifact_id")?)?;
    let Some(artifact) = app.artifacts.get(&artifact_id) else {
        return Err(CoreError::new(
            ErrorCode::ArtifactNotFound,
            format!("Artifact {artifact_id} not found"),
        ));
    };
    if !matches!(options.principal.kind, PrincipalKind::Ui | PrincipalKind::System)
        && artifact.owner_id != options.principal.id
    {
        return Err(CoreError::new(
            ErrorCode::PermissionDenied,
            "Artifact belongs to another principal",
        ));
    }
    crate::ops_query::delete_artifact(app, params, options)
}

pub(crate) fn dispatch(
    app: &mut PixoraApp,
    op: &str,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    let session_op = matches!(
        op,
        "begin_tool_session" | "tool_pointer" | "tool_end" | "tool_cancel"
    );
    let result = match op {
        "begin_tool_session" => begin_tool_session(app, params, options),
        "tool_pointer" => tool_pointer(app, params, options),
        "tool_end" => tool_end(app, params, options),
        "tool_cancel" => tool_cancel(app, params, options),
        "delete_artifact" => delete_artifact(app, params, options),
        "set_foreground_color" => context_color_update(app, params, options, true),
        "set_background_color" => context_color_update(app, params, options, false),
        other => Err(CoreError::new(
            ErrorCode::UnsupportedOperation,
            format!("Unknown tool operation: {other}"),
        )),
    };
    if result.is_ok() && session_op {
        app.bump_context_seq();
    }
    result
}
