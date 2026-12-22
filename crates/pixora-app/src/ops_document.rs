//! Document lifecycle, workspace, contexts, capabilities and audit queries.

use std::sync::Arc;

use pixora_core::color::{
    indexed_to_rgba, rgba_to_gray, rgba_to_index, ColorMode, ColorValue, Palette, PaletteEntry, PixelFormat,
    PixelValue, Rgba8,
};
use pixora_core::document::DocumentSnapshot;
use pixora_core::history::HistoryEngine;
use pixora_core::model::{
    BackgroundPreference, CanvasSpec, Cel, Document, Frame, Layer, LayerFlags, LayerKind, PixelRatio, Sprite,
};
use pixora_core::pixel::{CelContent, ContentStore, PixelBuffer, TileArena};
use pixora_core::util::{CoreError, CoreResult, ErrorCode, FrameId, JsonValue, PaletteId};

use crate::app::{document_not_found, lease_held_error, PixoraApp};
use crate::params::{
    bool_or, field_error, missing, opt_i64, opt_object, opt_str, parse_color, parse_context_id,
    parse_frame_id, parse_layer_id, req_i64,
};
use crate::types::{scope, CallOptions, EditingContext};

pub(crate) fn context_json(doc: &pixora_core::model::Document, ctx: &EditingContext) -> JsonValue {
    let mut obj = JsonValue::object([
        ("context_id", ctx.id.as_str().to_string().into()),
        ("document_id", ctx.document_id.as_str().to_string().into()),
        ("foreground", ctx.foreground.to_json()),
        ("background", ctx.background.to_json()),
    ]);
    if let Some(layer_id) = &ctx.active_layer_id {
        obj.insert("active_layer_id", layer_id.as_str().to_string());
    }
    if let Some(frame_id) = &ctx.active_frame_id {
        obj.insert("active_frame_id", frame_id.as_str().to_string());
        if let Some(index) = doc.sprite.frame_index(frame_id) {
            obj.insert("active_frame_index", index);
        }
    }
    obj
}

/// Validates/normalizes a color for the document color mode.
pub(crate) fn validate_context_color(
    doc: &Document,
    frame_id: &FrameId,
    color: &ColorValue,
) -> CoreResult<ColorValue> {
    match doc.sprite.color_mode {
        ColorMode::Rgba => {
            let Some(rgba) = color.rgba else {
                return Err(CoreError::new(
                    ErrorCode::InvalidColor,
                    "RGBA documents require a color with hex or rgba components",
                ));
            };
            Ok(ColorValue {
                hex: Some(rgba.to_hex()),
                rgba: Some(rgba),
                palette_index: None,
            })
        }
        ColorMode::Grayscale => {
            let Some(rgba) = color.rgba else {
                return Err(CoreError::new(
                    ErrorCode::InvalidColor,
                    "Grayscale documents require a color with hex or rgba components",
                ));
            };
            let (value, alpha) = rgba_to_gray(rgba);
            let gray = Rgba8::new(value, value, value, alpha);
            Ok(ColorValue {
                hex: Some(gray.to_hex()),
                rgba: Some(gray),
                palette_index: None,
            })
        }
        ColorMode::Indexed => {
            let palette = doc.sprite.active_palette(frame_id).ok_or_else(|| {
                CoreError::new(
                    ErrorCode::InvalidPalette,
                    "No active palette for the context frame",
                )
            })?;
            if let Some(index) = color.palette_index {
                if usize::from(index) >= palette.entries.len() {
                    return Err(CoreError::new(
                        ErrorCode::InvalidPaletteIndex,
                        format!("Palette index {index} is out of range"),
                    ));
                }
                let effective = indexed_to_rgba(index, palette);
                return Ok(ColorValue {
                    hex: Some(effective.to_hex()),
                    rgba: Some(effective),
                    palette_index: Some(index),
                });
            }
            let rgba = color.rgba.ok_or_else(|| {
                CoreError::new(
                    ErrorCode::InvalidColor,
                    "Indexed context colors require palette_index or hex/rgba",
                )
            })?;
            let index = rgba_to_index(rgba, palette)
                .ok_or_else(|| CoreError::new(ErrorCode::InvalidPalette, "Active palette is empty"))?;
            let effective = indexed_to_rgba(index, palette);
            Ok(ColorValue {
                hex: Some(effective.to_hex()),
                rgba: Some(effective),
                palette_index: Some(index),
            })
        }
    }
}

fn default_indexed_palette(id: PaletteId, frame_id: FrameId) -> Palette {
    const COLORS: [Rgba8; 16] = [
        Rgba8::TRANSPARENT,
        Rgba8::opaque(0, 0, 0),
        Rgba8::opaque(255, 255, 255),
        Rgba8::opaque(128, 128, 128),
        Rgba8::opaque(255, 0, 0),
        Rgba8::opaque(0, 255, 0),
        Rgba8::opaque(0, 0, 255),
        Rgba8::opaque(255, 255, 0),
        Rgba8::opaque(0, 255, 255),
        Rgba8::opaque(255, 0, 255),
        Rgba8::opaque(255, 136, 0),
        Rgba8::opaque(128, 0, 255),
        Rgba8::opaque(128, 64, 0),
        Rgba8::opaque(255, 128, 160),
        Rgba8::opaque(128, 255, 0),
        Rgba8::opaque(0, 128, 128),
    ];
    let mut palette = Palette::new(
        id,
        frame_id,
        COLORS.iter().map(|c| PaletteEntry::new(*c)).collect(),
        Some(0),
    );
    palette.name = Some("Default".to_string());
    palette
}

fn parse_palette_entries(
    app: &PixoraApp,
    color_mode: ColorMode,
    entries_json: &JsonValue,
) -> CoreResult<Vec<PaletteEntry>> {
    let Some(items) = entries_json.as_array() else {
        return Err(field_error(
            "initial_palette.entries",
            "entries must be an array of ColorValue objects",
        ));
    };
    let max_entries = app.policy.limits.max_palette_entries as usize;
    if items.is_empty() {
        return Err(CoreError::new(
            ErrorCode::InvalidPalette,
            "Palette must contain at least one entry",
        ));
    }
    if color_mode == ColorMode::Indexed && items.len() > 256 {
        return Err(CoreError::new(
            ErrorCode::InvalidPalette,
            "Indexed palette cannot contain more than 256 entries",
        ));
    }
    if items.len() > max_entries {
        return Err(CoreError::limit_exceeded(format!(
            "Palette entry limit {max_entries} exceeded"
        )));
    }
    let mut entries = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let color = if let Some(hex) = item.as_str() {
            Rgba8::parse_hex(hex)?
        } else {
            let parsed = parse_color(item, &format!("initial_palette.entries[{index}]"))?;
            parsed.rgba.ok_or_else(|| {
                CoreError::new(
                    ErrorCode::InvalidColor,
                    "Palette entries require hex or rgba components",
                )
            })?
        };
        entries.push(PaletteEntry::new(color));
    }
    Ok(entries)
}

#[allow(clippy::too_many_lines)]
pub(crate) fn create_document(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    let limits = &app.policy.limits;
    let width_i = req_i64(params, "width")?;
    let height_i = req_i64(params, "height")?;
    if width_i <= 0 || height_i <= 0 {
        return Err(CoreError::new(
            ErrorCode::ValueOutOfRange,
            "width and height must be positive integers",
        )
        .with_details(JsonValue::object([
            ("field", "width".into()),
            ("width", width_i.into()),
            ("height", height_i.into()),
        ])));
    }
    if width_i > i64::from(limits.max_canvas_side) || height_i > i64::from(limits.max_canvas_side) {
        return Err(
            CoreError::limit_exceeded(format!("Canvas side must be <= {}", limits.max_canvas_side))
                .with_details(JsonValue::object([
                    ("limit", u64::from(limits.max_canvas_side).into()),
                    ("width", width_i.into()),
                    ("height", height_i.into()),
                ])),
        );
    }
    let width = width_i as u32;
    let height = height_i as u32;
    let pixels = u64::from(width) * u64::from(height);
    if pixels > limits.max_canvas_pixels {
        return Err(CoreError::limit_exceeded(format!(
            "Canvas area {pixels} exceeds the limit {}",
            limits.max_canvas_pixels
        ))
        .with_details(JsonValue::object([
            ("limit", limits.max_canvas_pixels.into()),
            ("actual", pixels.into()),
        ])));
    }
    let color_mode = match opt_str(params, "color_mode")? {
        Some(raw) => ColorMode::parse(raw)?,
        None => ColorMode::Rgba,
    };
    let pixel_ratio = match opt_object(params, "pixel_ratio")? {
        Some(obj) => {
            let w = req_i64(obj, "w")?;
            let h = req_i64(obj, "h")?;
            if w <= 0 || h <= 0 || w > 65535 || h > 65535 {
                return Err(CoreError::new(
                    ErrorCode::ValueOutOfRange,
                    "pixel_ratio w/h must be in 1..=65535",
                ));
            }
            PixelRatio::new(w as u16, h as u16)
        }
        None => PixelRatio::SQUARE,
    };
    let duration = match opt_i64(params, "duration_ms")? {
        Some(value) if (1..=65535).contains(&value) => value as u16,
        Some(value) => {
            return Err(CoreError::new(
                ErrorCode::ValueOutOfRange,
                format!("duration_ms must be in 1..=65535, got {value}"),
            ));
        }
        None => 100,
    };
    let name = match opt_str(params, "name")? {
        Some(name) => {
            let max = limits.max_title_len as usize;
            let chars = name.chars().count();
            if chars > max {
                return Err(CoreError::limit_exceeded(format!(
                    "Document name exceeds {max} characters"
                )));
            }
            Some(name.to_string())
        }
        None => None,
    };
    // Background request.
    let background_value = match params.get("background") {
        None | Some(JsonValue::Null) => None,
        Some(JsonValue::String(s)) if s == "transparent" => None,
        Some(value @ JsonValue::Object(_)) => {
            let Some(color_json) = value.get("color") else {
                return Err(missing("background.color"));
            };
            let color = parse_color(color_json, "background.color")?;
            let rgba = color.rgba.ok_or_else(|| {
                CoreError::new(
                    ErrorCode::InvalidColor,
                    "background color requires hex or rgba components",
                )
            })?;
            if rgba.a != 255 {
                return Err(field_error(
                    "background.color",
                    "Background color must be opaque (alpha = 255)",
                ));
            }
            Some((color, rgba.with_alpha(255)))
        }
        Some(_) => {
            return Err(field_error(
                "background",
                "background must be \"transparent\" or {color: ColorValue}",
            ));
        }
    };
    let initial_palette = opt_object(params, "initial_palette")?;
    if color_mode == ColorMode::Indexed && initial_palette.is_none() {
        // Default palette is synthesized below.
    }
    let frame_id = app.ids.next_frame_id();
    let layer_id = app.ids.next_layer_id();
    let palette_id = app.ids.next_palette_id();
    // Build palette (explicit or default for indexed).
    let mut palettes: Vec<Palette> = Vec::new();
    let mut palette_for_background: Option<Palette> = None;
    let mut active_palette_id: Option<PaletteId> = None;
    if let Some(pal) = initial_palette {
        let entries_json = pal
            .get("entries")
            .ok_or_else(|| missing("initial_palette.entries"))?;
        let entries = parse_palette_entries(app, color_mode, entries_json)?;
        let transparent_param = opt_i64(pal, "transparent_index")?;
        let transparent_index = match color_mode {
            ColorMode::Indexed => {
                let idx = transparent_param.unwrap_or(0);
                if idx < 0 || idx as usize >= entries.len() {
                    return Err(CoreError::new(
                        ErrorCode::InvalidPaletteIndex,
                        "transparent_index is out of range for palette entries",
                    ));
                }
                Some(idx as u8)
            }
            _ => {
                if transparent_param.is_some() {
                    return Err(CoreError::new(
                        ErrorCode::UnsupportedColorMode,
                        "transparent_index is only valid for indexed documents",
                    ));
                }
                None
            }
        };
        let mut palette = Palette::new(palette_id.clone(), frame_id.clone(), entries, transparent_index);
        palette.name = opt_str(pal, "name")?.map(str::to_string);
        pixora_core::color::validate_palette(&palette, color_mode, app.policy.limits.max_palette_entries)?;
        active_palette_id = Some(palette.id.clone());
        palette_for_background = Some(palette.clone());
        palettes.push(palette);
    } else if color_mode == ColorMode::Indexed {
        let palette = default_indexed_palette(palette_id.clone(), frame_id.clone());
        pixora_core::color::validate_palette(&palette, color_mode, app.policy.limits.max_palette_entries)?;
        active_palette_id = Some(palette.id.clone());
        palette_for_background = Some(palette.clone());
        palettes.push(palette);
    }
    let format = color_mode.pixel_format();
    let arena = Arc::new(TileArena::new());
    let mut contents = ContentStore::new();
    let mut layers = Vec::new();
    let mut cels = Vec::new();
    if let Some((bg_color, bg_rgba)) = &background_value {
        let (pixel_value, layer_name) = match color_mode {
            ColorMode::Rgba => (PixelValue::Rgba(bg_rgba.with_alpha(255)), "Background"),
            ColorMode::Grayscale => {
                let (v, _) = rgba_to_gray(*bg_rgba);
                (PixelValue::GrayA(v, 255), "Background")
            }
            ColorMode::Indexed => {
                let palette = palette_for_background.as_ref().expect("indexed palette");
                let index = if let Some(idx) = bg_color.palette_index {
                    if usize::from(idx) >= palette.entries.len() {
                        return Err(CoreError::new(
                            ErrorCode::InvalidPaletteIndex,
                            "background palette_index is out of range",
                        ));
                    }
                    idx
                } else {
                    rgba_to_index(bg_rgba.with_alpha(255), palette)
                        .ok_or_else(|| CoreError::new(ErrorCode::InvalidPalette, "Palette is empty"))?
                };
                (PixelValue::Indexed(index), "Background")
            }
        };
        let bpp = format.bytes_per_pixel() as usize;
        let mut raw = vec![0u8; bpp * width as usize * height as usize];
        for chunk in raw.chunks_exact_mut(bpp) {
            pixel_value.write_to(format, chunk);
        }
        let empty_value = if format == PixelFormat::Indexed8 {
            palette_for_background
                .as_ref()
                .and_then(|p| p.transparent_index)
                .unwrap_or(0)
        } else {
            0
        };
        let buffer = PixelBuffer::from_raw(format, width, height, empty_value, &raw, Arc::clone(&arena))?;
        let content_id = app.ids.next_content_id();
        contents.insert(CelContent::new(content_id.clone(), buffer));
        let mut layer = Layer::new(layer_id.clone(), LayerKind::Image, layer_name, 0);
        layer.flags = LayerFlags {
            visible: true,
            locked: true,
            background: true,
            continuous: false,
            collapsed: false,
        };
        layers.push(layer);
        cels.push(Cel::new(layer_id.clone(), frame_id.clone(), content_id, 0, 0));
    } else {
        layers.push(Layer::new(layer_id.clone(), LayerKind::Image, "Layer 1", 0));
    }
    let mut sprite = Sprite::new(
        CanvasSpec::new(width, height).with_pixel_ratio(pixel_ratio),
        color_mode,
    );
    sprite.layers = layers;
    sprite.frames = vec![Frame::new(frame_id.clone(), duration)];
    sprite.cels = cels;
    sprite.palette_set.palettes = palettes;
    sprite.palette_set.active_palette_id = active_palette_id;
    let first_palette_id = sprite.palette_set.palettes.first().map(|p| p.id.clone());
    let document_id = app.ids.next_document_id();
    let mut doc = Document::new(document_id.clone(), sprite, contents, arena);
    doc.metadata.title = name;
    doc.settings.background_preference = match &background_value {
        Some((_, rgba)) => BackgroundPreference::Color(*rgba),
        None => BackgroundPreference::Checker,
    };
    doc.validate(&app.policy)?;
    let snapshot = Arc::new(DocumentSnapshot::new(doc));
    let now = app.now_ms();
    let epoch = app.ids.next_history_epoch_id();
    let engine =
        HistoryEngine::with_clock_and_epoch(snapshot, (*app.policy).clone(), Arc::clone(&app.clock), epoch);
    app.documents.insert(
        document_id.clone(),
        crate::app::DocumentEntry {
            engine,
            source_path: None,
            source_format: None,
            disk_state: None,
            saved_revision: None,
            created_at_ms: now,
            modified_at_ms: now,
            active: None,
        },
    );
    app.active_document_id = Some(document_id.clone());
    app.bump_context_seq();
    let context = app.default_context(&options.principal, &document_id)?;
    app.events.emit(
        "DocumentCreated",
        crate::events::EventCategory::Document,
        now,
        Some(document_id.clone()),
        Some(1),
        None,
        None,
        JsonValue::object([
            ("color_mode", color_mode.as_str().into()),
            ("width", i64::from(width).into()),
            ("height", i64::from(height).into()),
        ]),
    );
    app.events.emit(
        "WorkspaceChanged",
        crate::events::EventCategory::Workspace,
        now,
        None,
        None,
        None,
        None,
        JsonValue::object([("reason", "document_created".into())]),
    );
    let mut data = JsonValue::object([
        ("document_id", document_id.as_str().to_string().into()),
        ("revision", 1i64.into()),
        ("no_change", false.into()),
        ("layer_id", layer_id.as_str().to_string().into()),
        ("frame_id", frame_id.as_str().to_string().into()),
        (
            "canvas",
            JsonValue::object([
                ("width", i64::from(width).into()),
                ("height", i64::from(height).into()),
                (
                    "pixel_ratio",
                    JsonValue::object([
                        ("w", i64::from(pixel_ratio.w).into()),
                        ("h", i64::from(pixel_ratio.h).into()),
                    ]),
                ),
            ]),
        ),
        ("color_mode", color_mode.as_str().into()),
        ("context_id", context.id.as_str().to_string().into()),
    ]);
    if let Some(palette_id) = first_palette_id {
        data.insert("palette_id", palette_id.as_str().to_string());
    }
    Ok(data)
}

fn close_document(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_WRITE)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    if !app.documents.contains_key(&doc_id) {
        return Err(document_not_found(&doc_id));
    }
    let discard = bool_or(params, "discard", false)?;
    let save = bool_or(params, "save", false)?;
    // Foreign active transaction blocks close; the caller's own transaction is rolled back.
    if let Some(active) = app.doc(&doc_id)?.active.as_ref() {
        if active.principal_id != options.principal.id {
            return Err(lease_held_error(active));
        }
        let tx_id = active.id.clone();
        app.rollback_transaction_internal(&tx_id, &options.principal)?;
    }
    let modified = app.doc(&doc_id)?.engine.is_modified();
    let mut saved_on_close = false;
    if modified && !discard {
        if save {
            let save_params = JsonValue::object([
                ("document_id", doc_id.as_str().to_string().into()),
                ("overwrite", true.into()),
            ]);
            crate::ops_files::save_document_internal(app, &save_params, options)?;
            saved_on_close = true;
        } else {
            return Err(CoreError::new(
                ErrorCode::UnsavedChanges,
                "Document has unsaved changes; pass discard=true or save=true",
            )
            .with_details(JsonValue::object([
                ("document_id", doc_id.as_str().into()),
                ("is_modified", true.into()),
            ])));
        }
    }
    app.documents.remove(&doc_id);
    crate::recovery::on_saved_or_closed(app, &doc_id);
    let removed_contexts: Vec<_> = app
        .contexts
        .iter()
        .filter(|(_, ctx)| ctx.document_id == doc_id)
        .map(|(id, _)| id.clone())
        .collect();
    app.contexts.retain(|_, ctx| ctx.document_id != doc_id);
    for context_id in removed_contexts {
        app.playbacks.remove(&context_id);
        app.view_states.remove(&context_id);
    }
    app.default_contexts
        .retain(|_, cid| app.contexts.contains_key(cid));
    // Clean up artifacts/tool sessions bound to the document.
    app.artifacts
        .retain(|_, art| art.document_id.as_ref() != Some(&doc_id));
    let stale_sessions: Vec<_> = app
        .tool_sessions
        .iter()
        .filter(|(_, s)| s.document_id == doc_id)
        .map(|(id, _)| id.clone())
        .collect();
    for id in stale_sessions {
        app.tool_sessions.remove(&id);
    }
    app.render.invalidate_dirty(&doc_id, &empty_full_dirty());
    let now = app.now_ms();
    if app.active_document_id.as_ref() == Some(&doc_id) {
        app.active_document_id = app.documents.keys().next().cloned();
    }
    app.bump_context_seq();
    app.events.emit(
        "DocumentClosed",
        crate::events::EventCategory::Document,
        now,
        Some(doc_id.clone()),
        None,
        None,
        None,
        JsonValue::object([("discarded", discard.into())]),
    );
    app.events.emit(
        "WorkspaceChanged",
        crate::events::EventCategory::Workspace,
        now,
        None,
        None,
        None,
        None,
        JsonValue::object([("reason", "document_closed".into())]),
    );
    Ok(JsonValue::object([
        ("closed", true.into()),
        ("saved", saved_on_close.into()),
        ("document_id", doc_id.as_str().to_string().into()),
    ]))
}

fn empty_full_dirty() -> pixora_core::history::DirtySummary {
    let mut dirty = pixora_core::history::DirtySummary::empty();
    dirty.structure_changed = true;
    dirty
}

fn workspace_state(app: &PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let include_documents = bool_or(params, "include_documents", true)?;
    let include_roots = bool_or(params, "include_roots", true)?;
    let mut documents = Vec::new();
    if include_documents {
        for (doc_id, entry) in &app.documents {
            let snapshot = entry.engine.snapshot();
            let mut obj = JsonValue::object([
                ("document_id", doc_id.as_str().to_string().into()),
                (
                    "title",
                    snapshot
                        .document()
                        .metadata
                        .title
                        .clone()
                        .unwrap_or_default()
                        .into(),
                ),
                ("revision", snapshot.revision().into()),
                ("is_modified", entry.engine.is_modified().into()),
            ]);
            if let Some(path) = &entry.source_path {
                obj.insert("source_path", path.clone());
            }
            if let Some(active) = &entry.active {
                obj.insert(
                    "lease",
                    JsonValue::object([
                        ("holder_kind", active.holder_kind.as_str().into()),
                        ("transaction_id", active.id.as_str().to_string().into()),
                        ("expires_at", active.expires_at_ms.into()),
                    ]),
                );
            }
            documents.push(obj);
        }
    }
    let mut data = JsonValue::object([
        ("documents", JsonValue::Array(documents)),
        ("server_time", app.now_ms().into()),
    ]);
    if let Some(active) = &app.active_document_id {
        data.insert("active_document_id", active.as_str().to_string());
    } else {
        data.insert("active_document_id", JsonValue::Null);
    }
    if include_roots {
        data.insert("roots", crate::files::roots_json(app));
    }
    Ok(data)
}

fn create_context(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let doc_id = app.doc_id_from_params(params, false)?;
    let base = app.default_context(&options.principal, &doc_id)?;
    let count = app
        .contexts
        .values()
        .filter(|c| c.principal_id == options.principal.id && c.document_id == doc_id)
        .count();
    if count >= app.policy.context.max_per_document as usize {
        return Err(CoreError::limit_exceeded(format!(
            "Context limit {} per principal/document reached",
            app.policy.context.max_per_document
        )));
    }
    let snapshot = app.doc(&doc_id)?.engine.snapshot();
    let doc = snapshot.document();
    let frame_id = base
        .active_frame_id
        .clone()
        .or_else(|| doc.sprite.frames.first().map(|f| f.id.clone()))
        .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, "Document has no frames"))?;
    let mut ctx = EditingContext {
        id: app.ids.next_context_id(),
        principal_id: options.principal.id.clone(),
        document_id: doc_id.clone(),
        foreground: base.foreground.clone(),
        background: base.background.clone(),
        active_layer_id: base.active_layer_id.clone(),
        active_frame_id: Some(frame_id.clone()),
        created_at_ms: app.now_ms(),
        expires_at_ms: app.now_ms() + app.policy.context.ttl_ms,
    };
    if let Some(value) = params.get("foreground").filter(|v| !v.is_null()) {
        let color = parse_color(value, "foreground")?;
        ctx.foreground = validate_context_color(doc, &frame_id, &color)?;
    }
    if let Some(value) = params.get("background").filter(|v| !v.is_null()) {
        let color = parse_color(value, "background")?;
        ctx.background = validate_context_color(doc, &frame_id, &color)?;
    }
    if let Some(raw) = opt_str(params, "active_layer_id")? {
        let layer_id = parse_layer_id(raw)?;
        if doc.sprite.layer(&layer_id).is_none() {
            return Err(CoreError::new(
                ErrorCode::LayerNotFound,
                format!("Layer {layer_id} not found"),
            ));
        }
        ctx.active_layer_id = Some(layer_id);
    }
    match (
        opt_str(params, "active_frame_id")?,
        opt_i64(params, "active_frame_index")?,
    ) {
        (Some(_), Some(_)) => {
            return Err(field_error(
                "active_frame_id",
                "active_frame_id and active_frame_index are mutually exclusive",
            ));
        }
        (Some(raw), None) => {
            let id = parse_frame_id(raw)?;
            if doc.sprite.frame_index(&id).is_none() {
                return Err(CoreError::new(
                    ErrorCode::FrameNotFound,
                    format!("Frame {id} not found"),
                ));
            }
            ctx.active_frame_id = Some(id);
        }
        (None, Some(index)) => {
            if index < 0 || index as usize >= doc.sprite.frames.len() {
                return Err(CoreError::new(
                    ErrorCode::FrameNotFound,
                    format!("Frame index {index} is out of range"),
                ));
            }
            ctx.active_frame_id = Some(doc.sprite.frames[index as usize].id.clone());
        }
        (None, None) => {}
    }
    let context_value = context_json(doc, &ctx);
    let expires_at = ctx.expires_at_ms;
    let id = ctx.id.clone();
    app.contexts.insert(id.clone(), ctx);
    app.bump_context_seq();
    app.emit_context_changed(&doc_id, "context_created");
    Ok(JsonValue::object([
        ("context_id", id.as_str().to_string().into()),
        ("context", context_value),
        ("is_default", false.into()),
        ("expires_at", expires_at.into()),
    ]))
}

fn get_context(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    let requested = match opt_str(params, "context_id")? {
        Some(raw) => Some(parse_context_id(raw)?),
        None => app.combine_context_id(params, options)?,
    };
    let ctx = app.context_for(&options.principal, &doc_id, requested.as_ref())?;
    let snapshot = app.doc(&doc_id)?.engine.snapshot();
    let is_default = app
        .default_contexts
        .get(&(options.principal.id.clone(), doc_id.clone()))
        .is_some_and(|id| id == &ctx.id);
    Ok(JsonValue::object([
        ("context_id", ctx.id.as_str().to_string().into()),
        ("context", context_json(snapshot.document(), &ctx)),
        ("is_default", is_default.into()),
        ("expires_at", ctx.expires_at_ms.into()),
    ]))
}

fn update_context(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let context_id = match opt_str(params, "context_id")? {
        Some(raw) => parse_context_id(raw)?,
        None => app
            .combine_context_id(params, options)?
            .ok_or_else(|| missing("context_id"))?,
    };
    let now = app.now_ms();
    let Some(existing) = app.contexts.get(&context_id).cloned() else {
        return Err(CoreError::new(
            ErrorCode::ContextNotFound,
            format!("Context {context_id} not found"),
        ));
    };
    if existing.expires_at_ms <= now {
        app.contexts.remove(&context_id);
        app.bump_context_seq();
        return Err(CoreError::new(
            ErrorCode::ContextNotFound,
            format!("Context {context_id} has expired"),
        ));
    }
    if existing.principal_id != options.principal.id {
        return Err(CoreError::new(
            ErrorCode::PermissionDenied,
            "Context belongs to another principal",
        ));
    }
    let doc_id = existing.document_id.clone();
    let snapshot = app.doc(&doc_id)?.engine.snapshot();
    let doc = snapshot.document();
    let frame_id = existing
        .active_frame_id
        .clone()
        .or_else(|| doc.sprite.frames.first().map(|f| f.id.clone()))
        .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, "Document has no frames"))?;
    let mut updated = existing.clone();
    if let Some(value) = params.get("foreground").filter(|v| !v.is_null()) {
        let color = parse_color(value, "foreground")?;
        updated.foreground = validate_context_color(doc, &frame_id, &color)?;
    }
    if let Some(value) = params.get("background").filter(|v| !v.is_null()) {
        let color = parse_color(value, "background")?;
        updated.background = validate_context_color(doc, &frame_id, &color)?;
    }
    if let Some(raw) = opt_str(params, "active_layer_id")? {
        let layer_id = parse_layer_id(raw)?;
        if doc.sprite.layer(&layer_id).is_none() {
            return Err(CoreError::new(
                ErrorCode::LayerNotFound,
                format!("Layer {layer_id} not found"),
            ));
        }
        updated.active_layer_id = Some(layer_id);
    }
    match (
        opt_str(params, "active_frame_id")?,
        opt_i64(params, "active_frame_index")?,
    ) {
        (Some(_), Some(_)) => {
            return Err(field_error(
                "active_frame_id",
                "active_frame_id and active_frame_index are mutually exclusive",
            ));
        }
        (Some(raw), None) => {
            let id = parse_frame_id(raw)?;
            if doc.sprite.frame_index(&id).is_none() {
                return Err(CoreError::new(
                    ErrorCode::FrameNotFound,
                    format!("Frame {id} not found"),
                ));
            }
            updated.active_frame_id = Some(id);
        }
        (None, Some(index)) => {
            if index < 0 || index as usize >= doc.sprite.frames.len() {
                return Err(CoreError::new(
                    ErrorCode::FrameNotFound,
                    format!("Frame index {index} is out of range"),
                ));
            }
            updated.active_frame_id = Some(doc.sprite.frames[index as usize].id.clone());
        }
        (None, None) => {}
    }
    updated.expires_at_ms = now + app.policy.context.ttl_ms;
    let value = context_json(doc, &updated);
    let expires_at = updated.expires_at_ms;
    app.contexts.insert(context_id.clone(), updated);
    app.bump_context_seq();
    app.emit_context_changed(&doc_id, "context_updated");
    Ok(JsonValue::object([
        ("context_id", context_id.as_str().to_string().into()),
        ("document_id", doc_id.as_str().to_string().into()),
        ("context", value),
        ("expires_at", expires_at.into()),
    ]))
}

pub(crate) fn context_color_update(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
    foreground: bool,
) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    let field = if foreground { "foreground" } else { "background" };
    let value = params.get("color").ok_or_else(|| missing("color"))?;
    let color = parse_color(value, "color")?;
    let explicit_context = match opt_str(params, "context_id")? {
        Some(raw) => Some(parse_context_id(raw)?),
        None => app.combine_context_id(params, options)?,
    };
    let (doc_id, ctx) = if let Some(context_id) = &explicit_context {
        let Some(ctx) = app.contexts.get(context_id).cloned() else {
            return Err(CoreError::new(
                ErrorCode::ContextNotFound,
                format!("Context {context_id} not found"),
            ));
        };
        (ctx.document_id.clone(), ctx)
    } else {
        let doc_id = app.doc_id_from_params(params, true)?;
        let ctx = app.default_context(&options.principal, &doc_id)?;
        (doc_id, ctx)
    };
    if ctx.principal_id != options.principal.id {
        return Err(CoreError::new(
            ErrorCode::PermissionDenied,
            "Context belongs to another principal",
        ));
    }
    let snapshot = app.doc(&doc_id)?.engine.snapshot();
    let doc = snapshot.document();
    let frame_id = ctx
        .active_frame_id
        .clone()
        .or_else(|| doc.sprite.frames.first().map(|f| f.id.clone()))
        .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, "Document has no frames"))?;
    let normalized = validate_context_color(doc, &frame_id, &color)?;
    let mut updated = ctx.clone();
    if foreground {
        updated.foreground = normalized.clone();
    } else {
        updated.background = normalized.clone();
    }
    updated.expires_at_ms = app.now_ms() + app.policy.context.ttl_ms;
    app.contexts.insert(ctx.id.clone(), updated);
    app.bump_context_seq();
    app.emit_context_changed(
        &doc_id,
        if foreground {
            "foreground_changed"
        } else {
            "background_changed"
        },
    );
    Ok(JsonValue::object([
        ("context_id", ctx.id.as_str().to_string().into()),
        ("document_id", doc_id.as_str().to_string().into()),
        (field, normalized.to_json()),
        ("no_change", false.into()),
    ]))
}

fn capabilities(app: &PixoraApp) -> JsonValue {
    JsonValue::object([
        ("api_version", "1.0".into()),
        (
            "operations",
            JsonValue::array(
                crate::operations::all_operations()
                    .iter()
                    .map(|spec| JsonValue::String(spec.name.to_string())),
            ),
        ),
        ("tools", app.tools.to_json()),
        (
            "preview_targets",
            JsonValue::array(
                ["document", "frame", "layer", "region", "spritesheet"]
                    .into_iter()
                    .map(Into::into),
            ),
        ),
        (
            "scopes",
            JsonValue::array(
                scope::ALL
                    .iter()
                    .map(|name| JsonValue::String((*name).to_string())),
            ),
        ),
        (
            "confirmation_policy",
            app.policy.mcp.confirmation_policy.as_str().into(),
        ),
        ("catalog_version", app.tools.catalog_version().to_string().into()),
        (
            "ai_context",
            JsonValue::object([
                ("context_version", "1.0".into()),
                (
                    "sections",
                    JsonValue::array(
                        crate::context::ContextSection::ALL
                            .iter()
                            .map(|s| JsonValue::String(s.as_str().to_string())),
                    ),
                ),
                (
                    "details",
                    JsonValue::array(["summary", "standard", "full"].into_iter().map(Into::into)),
                ),
                ("token_estimator", "pixora-token-v1".into()),
                (
                    "default_token_budget",
                    app.policy.ai_context.default_token_budget.into(),
                ),
                ("min_token_budget", app.policy.ai_context.min_token_budget.into()),
                ("max_token_budget", app.policy.ai_context.max_token_budget.into()),
                (
                    "max_revision_history",
                    app.policy.ai_context.max_revision_history.into(),
                ),
                (
                    "max_revision_history_bytes",
                    app.policy.ai_context.max_revision_history_bytes.into(),
                ),
                (
                    "default_delta_max_changes",
                    app.policy.ai_context.default_delta_max_changes.into(),
                ),
                (
                    "max_delta_max_changes",
                    app.policy.ai_context.max_delta_max_changes.into(),
                ),
                (
                    "max_palette_entry_changes",
                    app.policy.ai_context.max_palette_entry_changes.into(),
                ),
                (
                    "default_region_colors",
                    app.policy.ai_context.default_region_colors.into(),
                ),
                (
                    "max_region_colors",
                    app.policy.ai_context.max_region_colors.into(),
                ),
                (
                    "max_region_pixels",
                    app.policy.ai_context.max_region_pixels.into(),
                ),
                ("max_diff_pixels", app.policy.ai_context.max_diff_pixels.into()),
                (
                    "default_max_changed_regions",
                    app.policy.ai_context.default_max_changed_regions.into(),
                ),
                (
                    "max_changed_regions",
                    app.policy.ai_context.max_changed_regions.into(),
                ),
                ("preview_revisions", true.into()),
                ("image_diff", true.into()),
                ("region_inspection", true.into()),
            ]),
        ),
    ])
}

fn audit_log(app: &PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::AUDIT_READ)?;
    let limit = opt_i64(params, "limit")?.unwrap_or(50);
    let max = i64::from(app.policy.limits.max_page_size);
    if limit < 1 || limit > max {
        return Err(CoreError::new(
            ErrorCode::ValueOutOfRange,
            format!("limit must be in 1..={max}"),
        ));
    }
    let offset = match opt_i64(params, "offset")? {
        Some(v) if v >= 0 => v as usize,
        Some(_) => return Err(field_error("offset", "offset must be >= 0")),
        None => 0,
    };
    let records: Vec<JsonValue> = app
        .audit
        .iter()
        .skip(offset)
        .take(limit as usize)
        .map(|r| r.to_json())
        .collect();
    Ok(JsonValue::object([("records", JsonValue::Array(records))]))
}

pub(crate) fn dispatch(
    app: &mut PixoraApp,
    op: &str,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    match op {
        "close_document" => close_document(app, params, options),
        "recovery_list" => crate::recovery::list(app, params, options),
        "recovery_restore" => crate::recovery::restore(app, params, options),
        "recovery_discard" => crate::recovery::discard(app, params, options),
        "get_workspace_state" => workspace_state(app, params, options),
        "list_roots" => crate::ops_files::dispatch(app, "list_roots", params, options),
        "set_active_document" => {
            app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
            let doc_id = app.doc_id_from_params(params, false)?;
            if !app.documents.contains_key(&doc_id) {
                return Err(document_not_found(&doc_id));
            }
            app.active_document_id = Some(doc_id.clone());
            app.bump_context_seq();
            let now = app.now_ms();
            app.events.emit(
                "WorkspaceChanged",
                crate::events::EventCategory::Workspace,
                now,
                None,
                None,
                None,
                None,
                JsonValue::object([
                    ("reason", "active_document_changed".into()),
                    ("document_id", doc_id.as_str().to_string().into()),
                ]),
            );
            Ok(JsonValue::object([(
                "active_document_id",
                doc_id.as_str().to_string().into(),
            )]))
        }
        "create_context" => create_context(app, params, options),
        "get_context" => get_context(app, params, options),
        "update_context" => update_context(app, params, options),
        "get_capabilities" => {
            app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
            Ok(capabilities(app))
        }
        "get_audit_log" => audit_log(app, params, options),
        other => Err(CoreError::new(
            ErrorCode::UnsupportedOperation,
            format!("Unknown document operation: {other}"),
        )),
    }
}
