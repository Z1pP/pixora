//! Ephemeral playback control and view-state operations (`playback_*`,
//! `get_playback_state`, `apply_view_intent`).
//!
//! None of these operations mutate the document or create history entries.

use pixora_core::animation::{
    start_state, PlaybackEvent, PlaybackMode, PlaybackPlan, PlaybackSession, PlaybackState, PlaybackStatus,
    Timeline,
};
use pixora_core::util::{ContextId, CoreError, CoreResult, DocumentId, ErrorCode, FrameId, JsonValue, TagId};

use crate::app::{PixoraApp, PlaybackRuntime};
use crate::params::{field_error, opt_f64, opt_str, parse_tag_id};
use crate::types::{scope, CallOptions, EditingContext};

const MIN_VIEW_ZOOM: f64 = 0.05;
const MAX_VIEW_ZOOM: f64 = 64.0;
const DEFAULT_ZOOM_FACTOR: f64 = 1.25;

fn conflict(reason: &str, message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::Conflict, message).with_details(JsonValue::object([(
        "reason",
        JsonValue::String(reason.to_string()),
    )]))
}

fn no_playback() -> CoreError {
    conflict("no_playback", "No active playback session for this context")
}

fn document_not_found(doc_id: &DocumentId) -> CoreError {
    CoreError::new(
        ErrorCode::DocumentNotFound,
        format!("Document {doc_id} not found"),
    )
    .with_details(JsonValue::object([
        ("entity", "document".into()),
        ("id", doc_id.as_str().into()),
    ]))
}

fn timeline_for(app: &PixoraApp, doc_id: &DocumentId) -> CoreResult<Timeline> {
    let snapshot = app.doc(doc_id)?.engine.snapshot();
    Ok(Timeline::from_document(snapshot.document()))
}

fn resolve_context(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<(DocumentId, EditingContext)> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    if !app.documents.contains_key(&doc_id) {
        return Err(document_not_found(&doc_id));
    }
    let context = app.context_for(
        &options.principal,
        &doc_id,
        app.combine_context_id(params, options)?.as_ref(),
    )?;
    Ok((doc_id, context))
}

fn frame_index_of(doc: &pixora_core::model::Document, context: &EditingContext) -> usize {
    context
        .active_frame_id
        .as_ref()
        .and_then(|id| doc.sprite.frame_index(id))
        .unwrap_or(0)
}

fn sync_context_frame(app: &mut PixoraApp, context_id: &ContextId, frame_id: &FrameId) {
    if let Some(ctx) = app.contexts.get_mut(context_id) {
        ctx.active_frame_id = Some(frame_id.clone());
    }
}

fn direction_name(direction: i8) -> &'static str {
    if direction >= 0 {
        "forward"
    } else {
        "reverse"
    }
}

fn playback_state_json(
    doc_id: &DocumentId,
    context: &EditingContext,
    timeline: &Timeline,
    state: &PlaybackState,
) -> JsonValue {
    let frame_index = state.current_index();
    let frame_id = timeline
        .frames
        .get(frame_index)
        .map_or(JsonValue::Null, |frame| frame.id.as_str().to_string().into());
    let duration_ms = timeline
        .frames
        .get(frame_index)
        .map_or(0i64, |frame| i64::from(frame.duration_ms));
    let active_layer = context
        .active_layer_id
        .as_ref()
        .map_or(JsonValue::Null, |id| id.as_str().to_string().into());
    JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("context_id", context.id.as_str().to_string().into()),
        ("status", state.status.as_str().into()),
        ("mode", state.plan.mode.as_str().into()),
        ("speed", JsonValue::Float(state.speed)),
        ("current_frame_id", frame_id),
        ("current_frame_index", (frame_index as u64).into()),
        ("current_frame_duration_ms", duration_ms.into()),
        ("direction", direction_name(state.direction).into()),
        (
            "tag_id",
            state
                .plan
                .tag_id
                .as_ref()
                .map_or(JsonValue::Null, |id| id.as_str().to_string().into()),
        ),
        ("loop", state.plan.loop_forever.into()),
        (
            "passes_total",
            state
                .plan
                .total_passes
                .map_or(JsonValue::Null, |passes| i64::from(passes).into()),
        ),
        ("passes_done", i64::from(state.passes_done).into()),
        ("sequence_length", (state.plan.sequence.len() as u64).into()),
        ("position", (state.position as u64).into()),
        ("frame_count", (timeline.frames.len() as u64).into()),
        ("total_duration_ms", timeline.total_duration_ms().into()),
        ("active_layer_id", active_layer),
        ("no_change", true.into()),
    ])
}

fn events_json(events: &[PlaybackEvent]) -> JsonValue {
    let items: Vec<JsonValue> = events
        .iter()
        .map(|event| match event {
            PlaybackEvent::FrameChanged {
                frame_id,
                index,
                reason,
            } => JsonValue::object([
                ("type", "frame_changed".into()),
                ("frame_id", frame_id.as_str().to_string().into()),
                ("frame_index", (*index as u64).into()),
                ("index", (*index as u64).into()),
                ("reason", reason.clone().into()),
            ]),
            PlaybackEvent::StateChanged { status, reason } => JsonValue::object([
                ("type", "state_changed".into()),
                ("status", status.as_str().into()),
                ("reason", reason.clone().into()),
            ]),
            PlaybackEvent::Finished => JsonValue::object([("type", "finished".into())]),
        })
        .collect();
    JsonValue::array(items)
}

fn response(
    doc_id: &DocumentId,
    context: &EditingContext,
    timeline: &Timeline,
    state: &PlaybackState,
    events: &[PlaybackEvent],
) -> JsonValue {
    JsonValue::object([
        ("playback", playback_state_json(doc_id, context, timeline, state)),
        ("events", events_json(events)),
    ])
}

fn playback_play(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    let (doc_id, context) = resolve_context(app, params, options)?;
    if params.get("subtags").is_some_and(|value| !value.is_null()) {
        return Err(CoreError::new(
            ErrorCode::UnsupportedParameter,
            "Nested subtag playback is not supported in v1.0",
        )
        .with_details(JsonValue::object([("field", "subtags".into())])));
    }
    let snapshot = app.doc(&doc_id)?.engine.snapshot();
    let doc = snapshot.document();
    let timeline = Timeline::from_document(doc);
    if timeline.frames.is_empty() {
        return Err(CoreError::invalid_argument("Timeline has no frames"));
    }
    let mode = match opt_str(params, "mode")? {
        Some(raw) => PlaybackMode::parse(raw)?,
        None => PlaybackMode::Loop,
    };
    let speed = opt_f64(params, "speed")?.unwrap_or(1.0);
    let tag_id: Option<TagId> = match opt_str(params, "tag_id")? {
        Some(raw) => Some(parse_tag_id(raw)?),
        None => None,
    };
    if let Some(tag_id) = &tag_id {
        if timeline.tag(tag_id).is_none() {
            return Err(
                CoreError::new(ErrorCode::TagNotFound, format!("Tag {tag_id} not found"))
                    .with_details(JsonValue::object([("tag_id", tag_id.as_str().into())])),
            );
        }
    }
    let now = app.clock.monotonic_ms();
    let mut selector = JsonValue::empty_object();
    if let Some(value) = params
        .get("start_frame_id")
        .filter(|value| !value.is_null())
        .or_else(|| params.get("frame_id").filter(|value| !value.is_null()))
    {
        selector.insert("frame_id", value.clone());
    }
    if let Some(value) = params
        .get("start_frame_index")
        .filter(|value| !value.is_null())
        .or_else(|| params.get("frame_index").filter(|value| !value.is_null()))
    {
        selector.insert("frame_index", value.clone());
    }
    let explicit_frame = selector.get("frame_id").is_some() || selector.get("frame_index").is_some();
    let (_, start_index) =
        crate::mutations::resolve_frame_in(doc, &selector, context.active_frame_id.as_ref(), true)?
            .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, "Document has no frames"))?;
    drop(snapshot);
    if let Some(existing) = app.playbacks.get(&context.id) {
        if existing.document_id == doc_id {
            match existing.session.state().status {
                PlaybackStatus::Playing => {
                    return Err(conflict(
                        "playback_already_active",
                        "Playback is already active for this context",
                    ));
                }
                PlaybackStatus::Paused if !explicit_frame => {
                    // `playback_play` on a paused context resumes the same session.
                    let mut runtime = app
                        .playbacks
                        .remove(&context.id)
                        .expect("existing playback checked");
                    let mut events = runtime.session.tick(&timeline, now);
                    if let Some(value) = opt_f64(params, "speed")? {
                        if let Err(error) = runtime.session.set_speed(value) {
                            app.playbacks.insert(context.id.clone(), runtime);
                            return Err(error);
                        }
                    }
                    if params.get("mode").is_some_and(|v| !v.is_null())
                        || params.get("tag_id").is_some_and(|v| !v.is_null())
                    {
                        let resume_mode = if params.get("mode").is_some_and(|v| !v.is_null()) {
                            mode
                        } else {
                            runtime.session.state().plan.mode
                        };
                        let resume_tag = if params.get("tag_id").is_some_and(|v| !v.is_null()) {
                            tag_id.clone()
                        } else {
                            runtime.session.state().plan.tag_id.clone()
                        };
                        match runtime
                            .session
                            .set_loop_mode(&timeline, resume_mode, resume_tag.as_ref())
                        {
                            Ok(mode_events) => events.extend(mode_events),
                            Err(error) => {
                                app.playbacks.insert(context.id.clone(), runtime);
                                return Err(error);
                            }
                        }
                    }
                    events.extend(runtime.session.resume(now));
                    let state = runtime.session.state().clone();
                    let frame_id = runtime.session.current_frame_id().cloned();
                    let data = response(&doc_id, &context, &timeline, &state, &events);
                    if let Some(frame_id) = frame_id {
                        sync_context_frame(app, &context.id, &frame_id);
                    }
                    app.playbacks.insert(context.id.clone(), runtime);
                    return Ok(data);
                }
                PlaybackStatus::Paused | PlaybackStatus::Finished | PlaybackStatus::Stopped => {}
            }
        }
    }
    let session = PlaybackSession::start(
        timeline.clone(),
        mode,
        tag_id.as_ref(),
        Some(start_index),
        speed,
        now,
    )?;
    let frame_id = timeline.frames[session.current_index()].id.clone();
    sync_context_frame(app, &context.id, &frame_id);
    let data = response(&doc_id, &context, &timeline, session.state(), &[]);
    app.playbacks.insert(
        context.id.clone(),
        PlaybackRuntime {
            document_id: doc_id,
            session,
        },
    );
    Ok(data)
}

fn playback_pause(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    let (doc_id, context) = resolve_context(app, params, options)?;
    let timeline = timeline_for(app, &doc_id)?;
    let now = app.clock.monotonic_ms();
    let Some(runtime) = app.playbacks.get_mut(&context.id) else {
        return Err(no_playback());
    };
    if runtime.document_id != doc_id {
        return Err(no_playback());
    }
    let mut events = runtime.session.tick(&timeline, now);
    let status = runtime.session.state().status;
    if status == PlaybackStatus::Playing {
        events.extend(runtime.session.pause(now));
    } else if status != PlaybackStatus::Paused {
        return Err(no_playback());
    }
    let state = runtime.session.state().clone();
    let frame_id = runtime.session.current_frame_id().cloned();
    let data = response(&doc_id, &context, &timeline, &state, &events);
    if let Some(frame_id) = frame_id {
        sync_context_frame(app, &context.id, &frame_id);
    }
    Ok(data)
}

fn playback_stop(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    let (doc_id, context) = resolve_context(app, params, options)?;
    let timeline = timeline_for(app, &doc_id)?;
    let Some(mut runtime) = app.playbacks.remove(&context.id) else {
        return Err(no_playback());
    };
    if runtime.document_id != doc_id {
        app.playbacks.insert(context.id.clone(), runtime);
        return Err(no_playback());
    }
    let events = runtime.session.stop();
    let state = runtime.session.state().clone();
    let frame_id = runtime.session.current_frame_id().cloned();
    let data = response(&doc_id, &context, &timeline, &state, &events);
    if let Some(frame_id) = frame_id {
        sync_context_frame(app, &context.id, &frame_id);
    }
    Ok(data)
}

fn playback_step(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    let (doc_id, context) = resolve_context(app, params, options)?;
    let direction = match opt_str(params, "direction")? {
        Some("next") => 1i8,
        Some("prev") => -1i8,
        Some(other) => {
            return Err(field_error(
                "direction",
                format!("Unsupported step direction: {other:?}; expected next or prev"),
            ));
        }
        None => return Err(field_error("direction", "Missing required field 'direction'")),
    };
    let tag_id: Option<TagId> = match opt_str(params, "tag_id")? {
        Some(raw) => Some(parse_tag_id(raw)?),
        None => None,
    };
    let timeline = timeline_for(app, &doc_id)?;
    if timeline.frames.is_empty() {
        return Err(CoreError::invalid_argument("Timeline has no frames"));
    }
    let now = app.clock.monotonic_ms();
    if let Some(runtime) = app.playbacks.get(&context.id) {
        if runtime.document_id == doc_id && runtime.session.state().status == PlaybackStatus::Playing {
            return Err(conflict(
                "playback_playing",
                "Playback is running; pause or stop it before stepping",
            ));
        }
    }
    let runtime = match app.playbacks.remove(&context.id) {
        Some(runtime) if runtime.document_id == doc_id => Some(runtime),
        Some(runtime) => {
            app.playbacks.insert(context.id.clone(), runtime);
            None
        }
        None => None,
    };
    let mut session = match runtime {
        Some(runtime) => runtime.session,
        None => {
            let snapshot = app.doc(&doc_id)?.engine.snapshot();
            let start = frame_index_of(snapshot.document(), &context);
            drop(snapshot);
            let mut session =
                PlaybackSession::start(timeline.clone(), PlaybackMode::Loop, None, Some(start), 1.0, now)?;
            let _ = session.pause(now);
            session
        }
    };
    let events = session.step(&timeline, direction, tag_id.as_ref())?;
    let state = session.state().clone();
    let frame_id = session.current_frame_id().cloned();
    let data = response(&doc_id, &context, &timeline, &state, &events);
    if let Some(frame_id) = frame_id {
        sync_context_frame(app, &context.id, &frame_id);
    }
    app.playbacks.insert(
        context.id.clone(),
        PlaybackRuntime {
            document_id: doc_id,
            session,
        },
    );
    Ok(data)
}

fn playback_set_speed(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    let (doc_id, context) = resolve_context(app, params, options)?;
    let Some(speed) = opt_f64(params, "speed")? else {
        return Err(field_error("speed", "Missing required field 'speed'"));
    };
    let timeline = timeline_for(app, &doc_id)?;
    let now = app.clock.monotonic_ms();
    let runtime = match app.playbacks.remove(&context.id) {
        Some(runtime) if runtime.document_id == doc_id => runtime,
        Some(runtime) => {
            app.playbacks.insert(context.id.clone(), runtime);
            return Err(no_playback());
        }
        None => {
            let snapshot = app.doc(&doc_id)?.engine.snapshot();
            let start = frame_index_of(snapshot.document(), &context);
            drop(snapshot);
            let mut session = PlaybackSession::start(
                timeline.clone(),
                PlaybackMode::Loop,
                None,
                Some(start),
                speed,
                now,
            )?;
            let _ = session.stop();
            PlaybackRuntime {
                document_id: doc_id.clone(),
                session,
            }
        }
    };
    let mut session = runtime.session;
    let events = if session.state().status == PlaybackStatus::Playing {
        session.tick(&timeline, now)
    } else {
        Vec::new()
    };
    if let Err(error) = session.set_speed(speed) {
        app.playbacks.insert(
            context.id.clone(),
            PlaybackRuntime {
                document_id: doc_id.clone(),
                session,
            },
        );
        return Err(error);
    }
    let state = session.state().clone();
    let frame_id = session.current_frame_id().cloned();
    let data = response(&doc_id, &context, &timeline, &state, &events);
    if let Some(frame_id) = frame_id {
        sync_context_frame(app, &context.id, &frame_id);
    }
    app.playbacks.insert(
        context.id.clone(),
        PlaybackRuntime {
            document_id: doc_id,
            session,
        },
    );
    Ok(data)
}

fn playback_set_loop_mode(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    let (doc_id, context) = resolve_context(app, params, options)?;
    let timeline = timeline_for(app, &doc_id)?;
    if timeline.frames.is_empty() {
        return Err(CoreError::invalid_argument("Timeline has no frames"));
    }
    let now = app.clock.monotonic_ms();
    let requested_mode = match opt_str(params, "mode")? {
        Some(raw) => Some(PlaybackMode::parse(raw)?),
        None => None,
    };
    let requested_tag: Option<TagId> = match opt_str(params, "tag_id")? {
        Some(raw) => {
            let tag_id = parse_tag_id(raw)?;
            if timeline.tag(&tag_id).is_none() {
                return Err(
                    CoreError::new(ErrorCode::TagNotFound, format!("Tag {tag_id} not found"))
                        .with_details(JsonValue::object([("tag_id", tag_id.as_str().into())])),
                );
            }
            Some(tag_id)
        }
        None => None,
    };
    let existing = match app.playbacks.remove(&context.id) {
        Some(runtime) if runtime.document_id == doc_id => Some(runtime),
        Some(runtime) => {
            app.playbacks.insert(context.id.clone(), runtime);
            return Err(no_playback());
        }
        None => None,
    };
    let mode = requested_mode.unwrap_or_else(|| {
        existing
            .as_ref()
            .map_or(PlaybackMode::Loop, |runtime| runtime.session.state().plan.mode)
    });
    let tag_id: Option<TagId> = requested_tag.or_else(|| {
        existing
            .as_ref()
            .and_then(|runtime| runtime.session.state().plan.tag_id.clone())
    });
    let mut session = match existing {
        Some(runtime) => runtime.session,
        None => {
            let snapshot = app.doc(&doc_id)?.engine.snapshot();
            let start = frame_index_of(snapshot.document(), &context);
            drop(snapshot);
            let mut session =
                PlaybackSession::start(timeline.clone(), mode, tag_id.as_ref(), Some(start), 1.0, now)?;
            let _ = session.stop();
            session
        }
    };
    let mut events = if session.state().status == PlaybackStatus::Playing {
        session.tick(&timeline, now)
    } else {
        Vec::new()
    };
    events.extend(session.set_loop_mode(&timeline, mode, tag_id.as_ref())?);
    let state = session.state().clone();
    let frame_id = session.current_frame_id().cloned();
    let data = response(&doc_id, &context, &timeline, &state, &events);
    if let Some(frame_id) = frame_id {
        sync_context_frame(app, &context.id, &frame_id);
    }
    app.playbacks.insert(
        context.id.clone(),
        PlaybackRuntime {
            document_id: doc_id,
            session,
        },
    );
    Ok(data)
}

fn get_playback_state(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    let (doc_id, context) = resolve_context(app, params, options)?;
    let timeline = timeline_for(app, &doc_id)?;
    let now = app.clock.monotonic_ms();
    if app.playbacks.contains_key(&context.id) {
        let Some(runtime) = app.playbacks.get_mut(&context.id) else {
            return Err(no_playback());
        };
        if runtime.document_id != doc_id {
            return Err(no_playback());
        }
        let events = runtime.session.tick(&timeline, now);
        let state = runtime.session.state().clone();
        let frame_id = runtime.session.current_frame_id().cloned();
        let data = response(&doc_id, &context, &timeline, &state, &events);
        if let Some(frame_id) = frame_id {
            sync_context_frame(app, &context.id, &frame_id);
        }
        return Ok(data);
    }
    // No runtime yet: synthesize a stopped view at the context's active frame.
    let snapshot = app.doc(&doc_id)?.engine.snapshot();
    let start = frame_index_of(snapshot.document(), &context);
    drop(snapshot);
    let plan = PlaybackPlan::build(&timeline, PlaybackMode::Loop, None, start)?;
    let mut state = start_state(plan, Some(start), 1.0);
    state.status = PlaybackStatus::Stopped;
    Ok(response(&doc_id, &context, &timeline, &state, &[]))
}

fn parse_pan_delta(value: &JsonValue) -> CoreResult<(f64, f64)> {
    let Some(obj) = value.as_object() else {
        return Err(field_error("intent.pan", "pan must be an object {x?, y?}"));
    };
    for key in obj.keys() {
        if !matches!(key.as_str(), "x" | "y" | "dx" | "dy") {
            return Err(field_error(&format!("intent.pan.{key}"), "Unknown pan field"));
        }
    }
    let x = obj.get("x").or_else(|| obj.get("dx")).map_or(Ok(0.0), |value| {
        value
            .as_f64()
            .ok_or_else(|| field_error("intent.pan.x", "pan offset must be a number"))
    })?;
    let y = obj.get("y").or_else(|| obj.get("dy")).map_or(Ok(0.0), |value| {
        value
            .as_f64()
            .ok_or_else(|| field_error("intent.pan.y", "pan offset must be a number"))
    })?;
    Ok((x, y))
}

fn apply_view_intent(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let intent = params
        .get("intent")
        .filter(|value| !value.is_null())
        .ok_or_else(|| field_error("intent", "Missing required field 'intent'"))?;
    if intent.as_object().is_none() {
        return Err(field_error("intent", "intent must be an object"));
    }
    let intent_type = opt_str(intent, "type")?.unwrap_or("");
    if intent_type != "zoom" {
        return Err(CoreError::new(
            ErrorCode::UnsupportedParameter,
            format!("Unsupported view intent type: {intent_type:?}"),
        )
        .with_details(JsonValue::object([
            ("field", "intent.type".into()),
            ("value", intent_type.into()),
        ])));
    }
    let (doc_id, context) = match app.combine_context_id(params, options)? {
        Some(context_id) => {
            let now = app.now_ms();
            let Some(ctx) = app.contexts.get(&context_id).cloned() else {
                return Err(CoreError::new(
                    ErrorCode::ContextNotFound,
                    format!("Context {context_id} not found"),
                ));
            };
            if ctx.principal_id != options.principal.id {
                return Err(CoreError::new(
                    ErrorCode::PermissionDenied,
                    "Context belongs to another principal",
                ));
            }
            if ctx.expires_at_ms <= now {
                app.contexts.remove(&context_id);
                return Err(CoreError::new(
                    ErrorCode::ContextNotFound,
                    format!("Context {context_id} has expired"),
                ));
            }
            (ctx.document_id.clone(), ctx)
        }
        None => {
            let doc_id = app.doc_id_from_params(params, true)?;
            if !app.documents.contains_key(&doc_id) {
                return Err(document_not_found(&doc_id));
            }
            let context = app.context_for(&options.principal, &doc_id, None)?;
            (doc_id, context)
        }
    };
    let mut view = app.view_states.get(&context.id).copied().unwrap_or_default();
    let fit = intent.get("fit").and_then(JsonValue::as_bool).unwrap_or(false);
    if fit {
        view.zoom = 1.0;
        view.pan_x = 0.0;
        view.pan_y = 0.0;
    }
    let set_zoom = intent
        .get("set")
        .or_else(|| intent.get("zoom"))
        .filter(|value| !value.is_null());
    if let Some(value) = set_zoom {
        let zoom = value
            .as_f64()
            .ok_or_else(|| field_error("intent.set", "zoom value must be a number"))?;
        if !zoom.is_finite() || zoom <= 0.0 {
            return Err(CoreError::new(
                ErrorCode::ValueOutOfRange,
                "zoom must be a positive finite number",
            )
            .with_details(JsonValue::object([("field", "intent.set".into())])));
        }
        view.zoom = zoom.clamp(MIN_VIEW_ZOOM, MAX_VIEW_ZOOM);
    } else {
        let direction = opt_str(intent, "direction")?;
        let explicit_factor = match intent.get("factor").filter(|value| !value.is_null()) {
            Some(value) => Some(
                value
                    .as_f64()
                    .ok_or_else(|| field_error("intent.factor", "factor must be a number"))?,
            ),
            None => None,
        };
        if let Some(factor) = explicit_factor {
            if !factor.is_finite() || factor <= 0.0 {
                return Err(CoreError::new(
                    ErrorCode::ValueOutOfRange,
                    "factor must be a positive finite number",
                )
                .with_details(JsonValue::object([("field", "intent.factor".into())])));
            }
        }
        let delta = match intent.get("delta").filter(|value| !value.is_null()) {
            Some(value) => Some(
                value
                    .as_f64()
                    .ok_or_else(|| field_error("intent.delta", "delta must be a number"))?,
            ),
            None => None,
        };
        if let Some(delta) = delta {
            if !delta.is_finite() {
                return Err(
                    CoreError::new(ErrorCode::ValueOutOfRange, "delta must be a finite number")
                        .with_details(JsonValue::object([("field", "intent.delta".into())])),
                );
            }
            // `delta` is a binary zoom exponent; it scales the zoom directly.
            let factor = explicit_factor.unwrap_or_else(|| 2f64.powf(delta));
            view.zoom = (view.zoom * factor).clamp(MIN_VIEW_ZOOM, MAX_VIEW_ZOOM);
        } else {
            let factor = explicit_factor.unwrap_or(DEFAULT_ZOOM_FACTOR);
            match direction {
                Some("in") => view.zoom = (view.zoom * factor).clamp(MIN_VIEW_ZOOM, MAX_VIEW_ZOOM),
                Some("out") => view.zoom = (view.zoom / factor).clamp(MIN_VIEW_ZOOM, MAX_VIEW_ZOOM),
                Some("set") => view.zoom = factor.clamp(MIN_VIEW_ZOOM, MAX_VIEW_ZOOM),
                Some(other) => {
                    return Err(field_error(
                        "intent.direction",
                        format!("Unsupported zoom direction: {other:?}"),
                    ));
                }
                None => {
                    if explicit_factor.is_some() {
                        view.zoom = (view.zoom * factor).clamp(MIN_VIEW_ZOOM, MAX_VIEW_ZOOM);
                    }
                }
            }
        }
    }
    if let Some(pan) = intent.get("pan").filter(|value| !value.is_null()) {
        let (dx, dy) = parse_pan_delta(pan)?;
        if !dx.is_finite() || !dy.is_finite() {
            return Err(field_error("intent.pan", "pan values must be finite"));
        }
        view.pan_x += dx;
        view.pan_y += dy;
    }
    app.view_states.insert(context.id.clone(), view);
    Ok(JsonValue::object([
        ("context_id", context.id.as_str().to_string().into()),
        ("document_id", doc_id.as_str().to_string().into()),
        (
            "view_state",
            JsonValue::object([
                ("zoom", JsonValue::Float(view.zoom)),
                (
                    "pan",
                    JsonValue::object([
                        ("x", JsonValue::Float(view.pan_x)),
                        ("y", JsonValue::Float(view.pan_y)),
                    ]),
                ),
            ]),
        ),
        ("no_change", true.into()),
    ]))
}

pub(crate) fn dispatch(
    app: &mut PixoraApp,
    op: &str,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    let mutates = !matches!(op, "get_playback_state");
    let result = match op {
        "playback_play" => playback_play(app, params, options),
        "playback_pause" => playback_pause(app, params, options),
        "playback_stop" => playback_stop(app, params, options),
        "playback_step" => playback_step(app, params, options),
        "playback_set_speed" => playback_set_speed(app, params, options),
        "playback_set_loop_mode" => playback_set_loop_mode(app, params, options),
        "get_playback_state" => get_playback_state(app, params, options),
        "apply_view_intent" => apply_view_intent(app, params, options),
        other => Err(CoreError::new(
            ErrorCode::UnsupportedOperation,
            format!("Unknown playback operation: {other}"),
        )),
    };
    if result.is_ok() && mutates {
        app.bump_context_seq();
    }
    result
}
