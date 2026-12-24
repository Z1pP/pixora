//! File operations: `open_document`, `save_document`/`save_document_as`,
//! `list_roots`, `import_palette` and `export_palette`.

use std::collections::BTreeMap;
use std::sync::Arc;

use pixora_core::color::{ColorMode, Palette, PaletteEntry, PixelFormat, Rgba8};
use pixora_core::document::DocumentSnapshot;
use pixora_core::formats::ase::{read_ase, AseReadOptions};
use pixora_core::formats::gif::{parse_gif_with_limits, DecodedGif};
use pixora_core::formats::palette_codecs::{
    decode_palette, encode_palette, probe_palette_format, PaletteFormat,
};
use pixora_core::formats::pixora::{read_pixora, write_pixora, PixoraWriteOptions, PIXORA_MAGIC};
use pixora_core::formats::png::{decode_png, PNG_SIGNATURE};
use pixora_core::history::HistoryEngine;
use pixora_core::model::{
    BackgroundPreference, CanvasSpec, Cel, ColorSpace, Document, DocumentMetadata, DocumentSettings, Frame,
    GridSpec, Layer, LayerKind, ModelIr, Sprite,
};
use pixora_core::pixel::{CelContent, ContentStore, PixelBuffer, TileArena};
use pixora_core::util::{
    ContentId, CoreError, CoreResult, DocumentId, ErrorCode, FrameId, JsonValue, LayerId, PaletteId,
};

use crate::app::{DocumentEntry, PixoraApp};
use crate::files::{self, FileDiskState};
use crate::ops_preview::store_artifact;
use crate::params::{
    bool_or, field_error, missing, opt_i64, opt_object, opt_str, parse_frame_id, parse_palette_id, req_str,
    warning_json,
};
use crate::types::{scope, CallOptions};

fn unsupported(message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::FormatUnsupported, message.into())
}

fn invalid_import(message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::InvalidImportResult, message.into())
}

fn canvas_json(doc: &Document) -> JsonValue {
    JsonValue::object([
        ("width", i64::from(doc.sprite.canvas.width).into()),
        ("height", i64::from(doc.sprite.canvas.height).into()),
        (
            "pixel_ratio",
            JsonValue::object([
                ("w", i64::from(doc.sprite.canvas.pixel_ratio.w).into()),
                ("h", i64::from(doc.sprite.canvas.pixel_ratio.h).into()),
            ]),
        ),
    ])
}

fn require_doc_scope(app: &PixoraApp, options: &CallOptions, scope_name: &str) -> CoreResult<()> {
    app.require_scope(&options.principal, scope_name)
}

/// Builds a PNG-import `ModelIr` + `ContentStore` (deterministic temp IDs).
fn png_to_model(
    app: &PixoraApp,
    decoded: &pixora_core::formats::png::PngDecoded,
    preserve_indexed: bool,
) -> CoreResult<(ModelIr, ContentStore, Vec<JsonValue>)> {
    let policy = &app.policy;
    let width = decoded.width;
    let height = decoded.height;
    if width > policy.limits.max_canvas_side || height > policy.limits.max_canvas_side {
        return Err(CoreError::limit_exceeded(format!(
            "PNG dimensions {width}x{height} exceed max canvas side {}",
            policy.limits.max_canvas_side
        )));
    }
    if u64::from(width) * u64::from(height) > policy.limits.max_canvas_pixels {
        return Err(CoreError::limit_exceeded("PNG exceeds max canvas pixels"));
    }
    let mut warnings = Vec::new();
    let arena = Arc::new(TileArena::new());
    let content_id = ContentId::parse("cnt_000001").map_err(|e| invalid_import(e.to_string()))?;
    let mut contents = ContentStore::new();
    let mut palettes = Vec::new();
    let mut active_palette = None;
    let (color_mode, raw, format, transparent_index) =
        if let Some(indexed) = decoded.indexed.as_ref().filter(|_| preserve_indexed) {
            let mut palette_entries: Vec<PaletteEntry> =
                indexed.palette.iter().map(|c| PaletteEntry::new(*c)).collect();
            if palette_entries.is_empty() {
                palette_entries.push(PaletteEntry::new(Rgba8::TRANSPARENT));
            }
            let transparent = if let Some(index) = indexed.transparent_index {
                Some(index)
            } else if palette_entries.len() < 256 {
                let idx = palette_entries.len() as u8;
                palette_entries.push(PaletteEntry::new(Rgba8::TRANSPARENT));
                Some(idx)
            } else {
                None
            };
            if let Some(transparent) = transparent {
                let palette = Palette::new(
                    PaletteId::parse("pal_000001").map_err(|e| invalid_import(e.to_string()))?,
                    FrameId::parse("frm_000001").map_err(|e| invalid_import(e.to_string()))?,
                    palette_entries,
                    Some(transparent),
                );
                active_palette = Some(palette.id.clone());
                palettes.push(palette);
                (
                    ColorMode::Indexed,
                    indexed.indices.clone(),
                    PixelFormat::Indexed8,
                    transparent,
                )
            } else {
                warnings.push(warning_json(
                    "INDEXED_TRANSPARENCY_UNAVAILABLE",
                    "Indexed PNG has a full 256-entry opaque palette; imported as RGBA8",
                    None,
                ));
                let mut raw_rgba = Vec::with_capacity(decoded.rgba.len());
                for val in &decoded.rgba {
                    raw_rgba.push(*val);
                }
                (ColorMode::Rgba, raw_rgba, PixelFormat::Rgba8, 0)
            }
        } else if decoded.color_type == 0 || decoded.color_type == 4 {
            if let Some((values, alphas)) = &decoded.gray {
                let mut raw = Vec::with_capacity(values.len() * 2);
                for (v, a) in values.iter().zip(alphas.iter()) {
                    raw.push(*v);
                    raw.push(*a);
                }
                (ColorMode::Grayscale, raw, PixelFormat::Gray8a, 0)
            } else {
                (ColorMode::Rgba, decoded.rgba.clone(), PixelFormat::Rgba8, 0)
            }
        } else {
            (ColorMode::Rgba, decoded.rgba.clone(), PixelFormat::Rgba8, 0)
        };
    let buffer = PixelBuffer::from_raw(format, width, height, transparent_index, &raw, arena)
        .map_err(|e| invalid_import(e.message))?;
    contents.insert(CelContent::new(content_id.clone(), buffer));
    let layer_id = LayerId::parse("lyr_000001").map_err(|e| invalid_import(e.to_string()))?;
    let frame_id = FrameId::parse("frm_000001").map_err(|e| invalid_import(e.to_string()))?;
    let mut sprite = Sprite::new(CanvasSpec::new(width, height), color_mode);
    sprite.color_space = ColorSpace::Srgb;
    sprite.layers = vec![Layer::new(layer_id.clone(), LayerKind::Image, "Layer 1", 0)];
    sprite.frames = vec![Frame::new(frame_id.clone(), 100)];
    sprite.cels = vec![Cel::new(layer_id, frame_id.clone(), content_id, 0, 0)];
    sprite.palette_set.palettes = palettes;
    sprite.palette_set.active_palette_id = active_palette;
    sprite.grid = GridSpec {
        width: 16,
        height: 16,
        origin_x: 0,
        origin_y: 0,
    };
    let doc_id = DocumentId::parse("doc_000001").map_err(|e| invalid_import(e.to_string()))?;
    let mut doc = Document::new(doc_id, sprite, contents, Arc::new(TileArena::new()));
    doc.metadata = DocumentMetadata {
        title: None,
        created_at: None,
        modified_at: None,
        app_version: None,
        custom: None,
        extensions: if decoded.text.is_empty() {
            None
        } else {
            let mut text_obj = JsonValue::empty_object();
            for (key, value) in &decoded.text {
                text_obj.insert(key.clone(), JsonValue::String(value.clone()));
            }
            Some(JsonValue::object([(
                "png",
                JsonValue::object([("text", text_obj)]),
            )]))
        },
    };
    doc.settings = DocumentSettings {
        snap_to_grid: false,
        background_preference: BackgroundPreference::Checker,
        user_data: None,
    };
    doc.validate(policy)
        .map_err(|e| invalid_import(format!("PNG import produced an invalid document: {}", e.message)))?;
    let model = ModelIr::from_document(&doc);
    Ok((model, doc.contents, warnings))
}

/// Builds an animated RGBA8 `ModelIr` + `ContentStore` from decoded GIF frames.
/// Each composited GIF frame becomes one animation frame on a single image
/// layer; frame delays are converted from centiseconds to milliseconds.
fn gif_to_model(
    app: &PixoraApp,
    decoded: &DecodedGif,
) -> CoreResult<(ModelIr, ContentStore, Vec<JsonValue>)> {
    let policy = &app.policy;
    let width = decoded.width;
    let height = decoded.height;
    if width > policy.limits.max_canvas_side || height > policy.limits.max_canvas_side {
        return Err(CoreError::limit_exceeded(format!(
            "GIF dimensions {width}x{height} exceed max canvas side {}",
            policy.limits.max_canvas_side
        )));
    }
    if u64::from(width) * u64::from(height) > policy.limits.max_canvas_pixels {
        return Err(CoreError::limit_exceeded("GIF exceeds max canvas pixels"));
    }
    if decoded.frames.is_empty() {
        return Err(CoreError::new(ErrorCode::FormatCorrupt, "GIF contains no frames"));
    }
    if decoded.frames.len() > policy.limits.max_frames as usize
        || decoded.frames.len() > policy.limits.max_gif_frames as usize
    {
        return Err(CoreError::limit_exceeded("GIF frame count exceeds limit"));
    }
    let mut warnings = Vec::new();
    let arena = Arc::new(TileArena::new());
    let mut contents = ContentStore::new();
    let layer_id = LayerId::parse("lyr_000001").map_err(|e| invalid_import(e.to_string()))?;
    let mut sprite = Sprite::new(CanvasSpec::new(width, height), ColorMode::Rgba);
    sprite.color_space = ColorSpace::Srgb;
    sprite.layers = vec![Layer::new(layer_id.clone(), LayerKind::Image, "GIF Layer", 0)];
    let mut frames = Vec::with_capacity(decoded.frames.len());
    let mut cels = Vec::with_capacity(decoded.frames.len());
    let mut default_delay_warned = false;
    for (index, frame) in decoded.frames.iter().enumerate() {
        let rgba = decoded.frame_rgba(index);
        let expected = width as usize * height as usize * 4;
        if rgba.len() != expected {
            return Err(invalid_import(format!(
                "GIF frame {index} produced {} bytes, expected {expected}",
                rgba.len()
            )));
        }
        let content_id =
            ContentId::parse(&format!("cnt_{:06}", index + 1)).map_err(|e| invalid_import(e.to_string()))?;
        let buffer = PixelBuffer::from_raw(PixelFormat::Rgba8, width, height, 0, &rgba, Arc::clone(&arena))
            .map_err(|e| invalid_import(e.message))?;
        contents.insert(CelContent::new(content_id.clone(), buffer));
        let duration_ms = if frame.delay_cs == 0 {
            if !default_delay_warned {
                warnings.push(warning_json(
                    "GIF_FRAME_DELAY_DEFAULT",
                    "GIF frames with zero delay use a 100 ms default duration",
                    None,
                ));
                default_delay_warned = true;
            }
            100u16
        } else {
            (u32::from(frame.delay_cs) * 10).min(u32::from(u16::MAX)) as u16
        };
        let frame_id =
            FrameId::parse(&format!("frm_{:06}", index + 1)).map_err(|e| invalid_import(e.to_string()))?;
        frames.push(Frame::new(frame_id.clone(), duration_ms));
        cels.push(Cel::new(layer_id.clone(), frame_id, content_id, 0, 0));
    }
    sprite.frames = frames;
    sprite.cels = cels;
    sprite.grid = GridSpec {
        width: 16,
        height: 16,
        origin_x: 0,
        origin_y: 0,
    };
    let doc_id = DocumentId::parse("doc_000001").map_err(|e| invalid_import(e.to_string()))?;
    let mut doc = Document::new(doc_id, sprite, contents, Arc::new(TileArena::new()));
    let mut gif_meta = JsonValue::object([
        ("frame_count", (decoded.frames.len() as u64).into()),
        ("width", u64::from(width).into()),
        ("height", u64::from(height).into()),
    ]);
    if let Some(loop_count) = decoded.loop_count {
        gif_meta.insert("loop_count".to_string(), JsonValue::from(i64::from(loop_count)));
    }
    doc.metadata = DocumentMetadata {
        title: None,
        created_at: None,
        modified_at: None,
        app_version: None,
        custom: None,
        extensions: Some(JsonValue::object([("gif", gif_meta)])),
    };
    doc.settings = DocumentSettings {
        snap_to_grid: false,
        background_preference: BackgroundPreference::Checker,
        user_data: None,
    };
    doc.validate(policy)
        .map_err(|e| invalid_import(format!("GIF import produced an invalid document: {}", e.message)))?;
    let model = ModelIr::from_document(&doc);
    Ok((model, doc.contents, warnings))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn remap_and_publish(
    app: &mut PixoraApp,
    model: &ModelIr,
    old_contents: &ContentStore,
    rel_path: &str,
    state: FileDiskState,
    format: &str,
    warnings: Vec<JsonValue>,
    title_override: Option<String>,
    options: &CallOptions,
    bind_context: bool,
    recovered: bool,
) -> CoreResult<JsonValue> {
    let mut layer_map: BTreeMap<LayerId, LayerId> = BTreeMap::new();
    for layer in &model.layers {
        layer_map.insert(layer.id.clone(), app.ids.next_layer_id());
    }
    let mut frame_map: BTreeMap<FrameId, FrameId> = BTreeMap::new();
    for frame in &model.frames {
        frame_map.insert(frame.id.clone(), app.ids.next_frame_id());
    }
    let mut palette_map: BTreeMap<PaletteId, PaletteId> = BTreeMap::new();
    for palette in &model.palettes {
        palette_map.insert(palette.id.clone(), app.ids.next_palette_id());
    }
    let mut content_map: BTreeMap<ContentId, ContentId> = BTreeMap::new();
    for descriptor in &model.contents {
        content_map.insert(descriptor.content_id.clone(), app.ids.next_content_id());
    }
    let shared_arena = Arc::new(TileArena::new());
    let mut new_contents = ContentStore::new();
    for descriptor in &model.contents {
        let Some(old) = old_contents.get(&descriptor.content_id) else {
            return Err(invalid_import(format!(
                "Imported content {} is missing",
                descriptor.content_id
            )));
        };
        let new_id = content_map
            .get(&descriptor.content_id)
            .cloned()
            .ok_or_else(|| invalid_import("Content remap failed"))?;
        let old_buffer = old.buffer();
        let raw = old_buffer.to_raw();
        let rebuilt = PixelBuffer::from_raw(
            old_buffer.format(),
            old_buffer.width(),
            old_buffer.height(),
            old_buffer.empty_value(),
            &raw,
            Arc::clone(&shared_arena),
        )
        .map_err(|error| invalid_import(format!("Failed to rebuild content tiles: {}", error.message)))?;
        new_contents.insert(CelContent::new(new_id, rebuilt));
    }
    let mut new_model = model.clone();
    new_model.layers = model
        .layers
        .iter()
        .map(|layer| {
            let mut l = layer.clone();
            l.id = layer_map
                .get(&layer.id)
                .cloned()
                .unwrap_or_else(|| layer.id.clone());
            l.parent_id = layer
                .parent_id
                .as_ref()
                .map(|p| layer_map.get(p).cloned().unwrap_or_else(|| p.clone()));
            l
        })
        .collect();
    new_model.frames = model
        .frames
        .iter()
        .map(|frame| {
            let mut f = frame.clone();
            f.id = frame_map
                .get(&frame.id)
                .cloned()
                .unwrap_or_else(|| frame.id.clone());
            f
        })
        .collect();
    new_model.cels = model
        .cels
        .iter()
        .map(|cel| {
            let mut c = cel.clone();
            c.layer_id = layer_map
                .get(&cel.layer_id)
                .cloned()
                .ok_or_else(|| invalid_import("Cel references unknown layer"))?;
            c.frame_id = frame_map
                .get(&cel.frame_id)
                .cloned()
                .ok_or_else(|| invalid_import("Cel references unknown frame"))?;
            c.content_id = content_map
                .get(&cel.content_id)
                .cloned()
                .ok_or_else(|| invalid_import("Cel references unknown content"))?;
            Ok::<_, CoreError>(c)
        })
        .collect::<CoreResult<Vec<_>>>()?;
    new_model.tags = model
        .tags
        .iter()
        .map(|tag| -> CoreResult<_> {
            let mut t = tag.clone();
            t.id = app.ids.next_tag_id();
            t.start_frame_id = frame_map
                .get(&tag.start_frame_id)
                .cloned()
                .ok_or_else(|| invalid_import("Tag references unknown start frame"))?;
            t.end_frame_id = frame_map
                .get(&tag.end_frame_id)
                .cloned()
                .ok_or_else(|| invalid_import("Tag references unknown end frame"))?;
            Ok(t)
        })
        .collect::<CoreResult<Vec<_>>>()?;
    new_model.palettes = model
        .palettes
        .iter()
        .map(|palette| -> CoreResult<_> {
            let mut p = palette.clone();
            p.id = palette_map
                .get(&palette.id)
                .cloned()
                .unwrap_or_else(|| palette.id.clone());
            p.frame_id = frame_map
                .get(&palette.frame_id)
                .cloned()
                .ok_or_else(|| invalid_import("Palette references unknown frame"))?;
            Ok(p)
        })
        .collect::<CoreResult<Vec<_>>>()?;
    new_model.active_palette_id = model
        .active_palette_id
        .as_ref()
        .and_then(|id| palette_map.get(id).cloned());
    new_model.contents = model
        .contents
        .iter()
        .map(|descriptor| -> CoreResult<_> {
            let mut d = descriptor.clone();
            d.content_id = content_map
                .get(&descriptor.content_id)
                .cloned()
                .ok_or_else(|| invalid_import("Content remap failed"))?;
            Ok(d)
        })
        .collect::<CoreResult<Vec<_>>>()?;
    if let Some(title) = &title_override {
        if new_model.metadata.title.is_none() {
            new_model.metadata.title = Some(title.clone());
        }
    }
    let new_doc_id = app.ids.next_document_id();
    let document = new_model
        .into_document_with_policy(
            new_doc_id.clone(),
            1,
            new_contents,
            Arc::clone(&shared_arena),
            &app.policy,
        )
        .map_err(|error| {
            CoreError::new(
                ErrorCode::InvalidImportResult,
                format!("Imported document failed validation: {}", error.message),
            )
            .with_details(error.details.clone().unwrap_or(JsonValue::Null))
        })?;
    let now = app.now_ms();
    let snapshot = Arc::new(DocumentSnapshot::new(document));
    let epoch = app.ids.next_history_epoch_id();
    let mut engine =
        HistoryEngine::with_clock_and_epoch(snapshot, (*app.policy).clone(), Arc::clone(&app.clock), epoch);
    engine.mark_saved();
    let width = engine.snapshot().document().sprite.canvas.width;
    let height = engine.snapshot().document().sprite.canvas.height;
    let color_mode = engine.snapshot().document().sprite.color_mode;
    let canvas = canvas_json(engine.snapshot().document());
    let title = engine
        .snapshot()
        .document()
        .metadata
        .title
        .clone()
        .unwrap_or_default();
    app.documents.insert(
        new_doc_id.clone(),
        DocumentEntry {
            engine,
            source_path: Some(rel_path.to_string()),
            source_format: Some(format.to_string()),
            disk_state: Some(state),
            saved_revision: Some(1),
            created_at_ms: now,
            modified_at_ms: now,
            active: None,
        },
    );
    app.active_document_id = Some(new_doc_id.clone());
    app.bump_context_seq();
    let mut context_id = None;
    if bind_context {
        let context = app.default_context(&options.principal, &new_doc_id)?;
        context_id = Some(context.id.as_str().to_string());
    }
    let mut event_data = JsonValue::object([
        ("format", format.to_string().into()),
        ("width", i64::from(width).into()),
        ("height", i64::from(height).into()),
        ("color_mode", color_mode.as_str().into()),
        ("source_path", rel_path.to_string().into()),
        ("recovered", recovered.into()),
    ]);
    if !warnings.is_empty() {
        event_data.insert("warnings", JsonValue::Array(warnings.clone()));
    }
    app.events.emit(
        "DocumentOpened",
        crate::events::EventCategory::Document,
        now,
        Some(new_doc_id.clone()),
        Some(1),
        None,
        None,
        event_data,
    );
    app.events.emit(
        "WorkspaceChanged",
        crate::events::EventCategory::Workspace,
        now,
        None,
        None,
        None,
        None,
        JsonValue::object([("reason", "document_opened".into())]),
    );
    let mut data = JsonValue::object([
        ("document_id", new_doc_id.as_str().to_string().into()),
        ("revision", 1i64.into()),
        ("format", format.to_string().into()),
        ("title", title.into()),
        ("canvas", canvas),
        ("color_mode", color_mode.as_str().into()),
        ("warnings", JsonValue::Array(warnings)),
        ("already_open", false.into()),
        ("source_path", rel_path.to_string().into()),
        ("no_change", false.into()),
    ]);
    if let Some(context_id) = context_id {
        data.insert("context_id", JsonValue::String(context_id));
    }
    Ok(data)
}

fn open_document(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    require_doc_scope(app, options, scope::DOCUMENTS_CREATE)?;
    require_doc_scope(app, options, scope::DOCUMENTS_READ)?;
    let root = files::select_root(app, opt_str(params, "root_id")?)?.clone();
    let raw_path = req_str(params, "path")?;
    let (bytes, rel, state) = files::read_file_limited(&root, raw_path, app.policy.limits.max_file_bytes)?;
    // Already-open detection by canonical relative path + disk fingerprint.
    let already = app
        .documents
        .iter()
        .find(|(_, entry)| entry.source_path.as_deref() == Some(rel.as_str()))
        .map(|(id, entry)| (id.clone(), entry.clone_disk_state()));
    if let Some((doc_id, disk_state)) = already {
        let entry = app.doc(&doc_id)?;
        if disk_state.as_ref() != Some(&state) {
            return Err(CoreError::new(
                ErrorCode::FileChangedOnDisk,
                format!("File changed on disk since it was opened: {rel}"),
            )
            .retryable(true)
            .with_details(JsonValue::object([
                ("path", rel.into()),
                ("document_id", doc_id.as_str().into()),
            ])));
        }
        let snapshot = entry.engine.snapshot();
        let doc = snapshot.document();
        let format = entry
            .source_format
            .clone()
            .unwrap_or_else(|| "pixora".to_string());
        let mut data = JsonValue::object([
            ("document_id", doc_id.as_str().to_string().into()),
            ("revision", snapshot.revision().into()),
            ("format", format.into()),
            ("title", doc.metadata.title.clone().unwrap_or_default().into()),
            ("canvas", canvas_json(doc)),
            ("color_mode", doc.sprite.color_mode.as_str().into()),
            ("warnings", JsonValue::array([])),
            ("already_open", true.into()),
            ("source_path", rel.into()),
            ("no_change", true.into()),
        ]);
        if bool_or(params, "bind_context", true)? {
            let context = app.default_context(&options.principal, &doc_id)?;
            data.insert("context_id", JsonValue::String(context.id.as_str().to_string()));
        }
        return Ok(data);
    }
    let format_param = opt_str(params, "format")?.unwrap_or("auto");
    let format = match format_param {
        "auto" => {
            if bytes.len() >= 8 && bytes[..8] == PIXORA_MAGIC {
                "pixora"
            } else if bytes.len() >= 8 && bytes[..8] == PNG_SIGNATURE {
                "png"
            } else if bytes.len() >= 6 && u16::from_le_bytes([bytes[4], bytes[5]]) == 0xA5E0 {
                "aseprite"
            } else if bytes.len() >= 6 && (&bytes[..3] == b"GIF") {
                "gif"
            } else {
                let ext = rel.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
                match ext.as_str() {
                    "pixora" => {
                        return Err(CoreError::new(
                            ErrorCode::FormatCorrupt,
                            "Invalid .pixora file signature",
                        ))
                    }
                    "png" => {
                        return Err(CoreError::new(
                            ErrorCode::FormatCorrupt,
                            "Invalid PNG file signature",
                        ))
                    }
                    "ase" | "aseprite" => {
                        return Err(CoreError::new(
                            ErrorCode::FormatCorrupt,
                            "Invalid ASE file signature",
                        ))
                    }
                    "gif" => {
                        return Err(CoreError::new(
                            ErrorCode::FormatCorrupt,
                            "Invalid GIF file signature",
                        ))
                    }
                    _ => return Err(unsupported("Unknown or unsupported file format")),
                }
            }
        }
        "pixora" => "pixora",
        "png" => "png",
        "ase" | "aseprite" => "aseprite",
        "gif" => "gif",
        other => return Err(unsupported(format!("Unsupported format {other:?}"))),
    };
    let read_options = opt_object(params, "options")?
        .cloned()
        .unwrap_or_else(JsonValue::empty_object);
    let allow_partial = bool_or(&read_options, "allow_partial", false)?;
    let stem = rel
        .rsplit('/')
        .next()
        .unwrap_or(&rel)
        .rsplit_once('.')
        .map(|(name, _)| name.to_string())
        .unwrap_or_else(|| rel.clone());
    let bind_context = bool_or(params, "bind_context", true)?;
    let (model, contents, warnings, recovered, title_override) = match format {
        "pixora" => {
            let recover = allow_partial && bool_or(&read_options, "recover_partial", true)?;
            let imported = read_pixora(&bytes, &app.policy, recover)?;
            if imported.recovered && !allow_partial {
                return Err(CoreError::new(
                    ErrorCode::NeedsConfirmation,
                    "File requires partial recovery; pass options.allow_partial=true",
                )
                .with_details(JsonValue::object([("reason", "partial_import".into())])));
            }
            let recovered = imported.recovered;
            (
                imported.model,
                imported.contents,
                imported.warnings,
                recovered,
                None,
            )
        }
        "png" => {
            let preserve_indexed = bool_or(&read_options, "preserve_indexed", true)?;
            let decoded = decode_png(&bytes, app.policy.limits.max_uncompressed_bytes)?;
            let (model, contents, warnings) = png_to_model(app, &decoded, preserve_indexed)?;
            (model, contents, warnings, false, Some(stem))
        }
        "aseprite" => {
            let read_opts = AseReadOptions {
                keep_groups: bool_or(&read_options, "keep_groups", true)?,
                import_tilemaps: bool_or(&read_options, "import_tilemaps", true)?,
                preserve_indexed: bool_or(&read_options, "preserve_indexed", true)?,
                allow_partial,
            };
            let imported = read_ase(&bytes, &app.policy, &read_opts)?;
            (
                imported.model,
                imported.contents,
                imported.warnings,
                false,
                Some(stem),
            )
        }
        "gif" => {
            let max_frames = app
                .policy
                .limits
                .max_frames
                .min(app.policy.limits.max_gif_frames)
                .max(1) as usize;
            let max_pixels = usize::try_from(app.policy.limits.max_canvas_pixels).unwrap_or(usize::MAX);
            let decoded = parse_gif_with_limits(&bytes, max_pixels, max_frames)?;
            let (model, contents, warnings) = gif_to_model(app, &decoded)?;
            (model, contents, warnings, false, Some(stem))
        }
        _ => unreachable!(),
    };
    remap_and_publish(
        app,
        &model,
        &contents,
        &rel,
        state,
        format,
        warnings,
        title_override,
        options,
        bind_context,
        recovered,
    )
}

trait EntryDiskExt {
    fn clone_disk_state(&self) -> Option<FileDiskState>;
}

impl EntryDiskExt for DocumentEntry {
    fn clone_disk_state(&self) -> Option<FileDiskState> {
        self.disk_state.clone()
    }
}

/// Internal save implementation shared by `save_document`, `save_document_as`
/// and `close_document(save=true)`.
pub(crate) fn save_document_internal(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_WRITE)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    let root = files::select_root(app, opt_str(params, "root_id")?)?.clone();
    if !root.writable {
        return Err(CoreError::new(
            ErrorCode::PermissionDenied,
            "Workspace root is read-only",
        ));
    }
    let (snapshot, existing_path, disk_state, saved_revision) = {
        let entry = app.doc(&doc_id)?;
        (
            entry.engine.snapshot(),
            entry.source_path.clone(),
            entry.disk_state.clone(),
            entry.saved_revision,
        )
    };
    let requested_path = opt_str(params, "path")?.map(str::to_string);
    let target_relative = match requested_path.or_else(|| existing_path.clone()) {
        Some(path) => files::normalize_relative_path(&path)?,
        None => {
            return Err(CoreError::new(
                ErrorCode::SavePathRequired,
                "The document has no save path; provide a path",
            ))
        }
    };
    let overwrite_param = bool_or(params, "overwrite", false)?;
    let same_source = existing_path.as_deref() == Some(target_relative.as_str());
    // External modification check on the current source path.
    if same_source && disk_state.is_some() {
        if let Ok(current) = files::disk_state_of(&root, &target_relative) {
            if Some(&current) != disk_state.as_ref() {
                return Err(CoreError::new(
                    ErrorCode::FileChangedOnDisk,
                    format!("File changed on disk since it was opened: {target_relative}"),
                )
                .retryable(true)
                .with_details(JsonValue::object([
                    ("path", target_relative.clone().into()),
                    ("document_id", doc_id.as_str().into()),
                ])));
            }
        }
    }
    let overwrite = overwrite_param || same_source;
    let save_options = opt_object(params, "options")?
        .cloned()
        .unwrap_or_else(JsonValue::empty_object);
    if let Some(level) = opt_i64(&save_options, "compression_level")? {
        if !(0..=9).contains(&level) {
            return Err(
                CoreError::new(ErrorCode::ValueOutOfRange, "compression_level must be in 0..=9")
                    .with_details(JsonValue::object([("field", "compression_level".into())])),
            );
        }
    }
    let write_opts = PixoraWriteOptions {
        include_preview: bool_or(&save_options, "include_preview", true)?,
        include_thumbnail: bool_or(&save_options, "include_thumbnails", true)?,
        include_extn: bool_or(&save_options, "include_extn", true)?,
    };
    let bytes = write_pixora(snapshot.document(), &write_opts)?;
    if bytes.len() as u64 > app.policy.limits.max_file_bytes {
        return Err(CoreError::limit_exceeded(
            "Serialized document exceeds max_file_bytes limit",
        ));
    }
    files::write_files_atomic(&root, &[(target_relative.as_str(), &bytes, overwrite)])?;
    let now = app.now_ms();
    let revision = snapshot.revision();
    let new_state = FileDiskState {
        size: bytes.len() as u64,
        hash: files::hash_bytes(&bytes),
    };
    {
        let entry = app.doc_mut(&doc_id)?;
        entry.source_path = Some(target_relative.clone());
        entry.source_format = Some("pixora".to_string());
        entry.disk_state = Some(new_state);
        entry.saved_revision = Some(revision);
        entry.modified_at_ms = now;
        entry.engine.mark_saved();
    }
    app.bump_context_seq();
    let _ = saved_revision;
    app.events.emit(
        "DocumentSaved",
        crate::events::EventCategory::Document,
        now,
        Some(doc_id.clone()),
        Some(revision),
        None,
        None,
        JsonValue::object([
            ("path", target_relative.clone().into()),
            ("saved_revision", revision.into()),
            ("bytes", (bytes.len() as u64).into()),
        ]),
    );
    crate::recovery::on_saved_or_closed(app, &doc_id);
    Ok(JsonValue::object([
        ("document_id", doc_id.as_str().to_string().into()),
        ("path", target_relative.into()),
        ("revision", revision.into()),
        ("saved_revision", revision.into()),
        ("bytes_written", (bytes.len() as u64).into()),
        ("format", "pixora".into()),
        ("warnings", JsonValue::array([])),
    ]))
}

fn save_document(
    app: &mut PixoraApp,
    params: &JsonValue,
    options: &CallOptions,
    require_path: bool,
) -> CoreResult<JsonValue> {
    if require_path && opt_str(params, "path")?.is_none() {
        return Err(missing("path"));
    }
    save_document_internal(app, params, options)
}

fn import_palette(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::DOCUMENTS_WRITE)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    let root = files::select_root(app, opt_str(params, "root_id")?)?.clone();
    let (bytes, rel, _state) =
        files::read_file_limited(&root, req_str(params, "path")?, app.policy.limits.max_file_bytes)?;
    let format_name = opt_str(params, "format")?.unwrap_or("auto");
    let format = if format_name == "auto" {
        let ext = rel.rsplit('.').next().map(str::to_string);
        probe_palette_format(ext.as_deref(), &bytes)
            .ok_or_else(|| unsupported("Cannot determine palette format (probe failed)"))?
    } else {
        PaletteFormat::parse(format_name)?
    };
    let decoded = decode_palette(format, &bytes)?;
    let max_entries = app.policy.limits.max_palette_entries as usize;
    if decoded.entries.len() > max_entries {
        return Err(CoreError::limit_exceeded("Palette exceeds max entries limit"));
    }
    let mode = opt_str(params, "mode")?.unwrap_or("new");
    if !matches!(mode, "new" | "replace_active") {
        return Err(field_error(
            "mode",
            format!("Unsupported palette import mode {mode:?}"),
        ));
    }
    let name = opt_str(params, "name")?.map(str::to_string);
    let entries_json = JsonValue::array(decoded.entries.iter().map(|entry| {
        let mut obj = JsonValue::object([("hex", entry.color.to_hex().into())]);
        if let Some(name) = &entry.name {
            obj.insert("name", JsonValue::String(name.clone()));
        }
        obj
    }));
    let (snapshot, active_palette_id) = {
        let entry = app.doc(&doc_id)?;
        let snapshot = entry.engine.snapshot();
        let active = snapshot.document().sprite.palette_set.active_palette_id.clone();
        (snapshot, active)
    };
    let doc = snapshot.document();
    let first_frame = doc
        .sprite
        .frames
        .first()
        .map(|f| f.id.clone())
        .ok_or_else(|| CoreError::new(ErrorCode::FrameNotFound, "Document has no frames"))?;
    let mut inner_params = JsonValue::object([("document_id", doc_id.as_str().to_string().into())]);
    if let Some(name) = &name {
        inner_params.insert("name", JsonValue::String(name.clone()));
    }
    if let Some(frame_id) = opt_str(params, "frame_id")? {
        let _ = parse_frame_id(frame_id)?;
        inner_params.insert("frame_id", frame_id.to_string());
    }
    if let Some(frame_index) = opt_i64(params, "frame_index")? {
        inner_params.insert("frame_index", JsonValue::Int(frame_index));
    }
    let response = if mode == "new" {
        inner_params.insert("entries", entries_json.clone());
        if opt_str(params, "frame_id")?.is_none() && opt_i64(params, "frame_index")?.is_none() {
            let used: std::collections::BTreeSet<&str> = doc
                .sprite
                .palette_set
                .palettes
                .iter()
                .map(|p| p.frame_id.as_str())
                .collect();
            if let Some(free_frame) = doc.sprite.frames.iter().find(|f| !used.contains(f.id.as_str())) {
                inner_params.insert("frame_id", free_frame.id.as_str().to_string());
            } else {
                return Err(CoreError::new(
                    ErrorCode::Conflict,
                    "No free frame available for a new palette (use mode=replace_active)",
                )
                .with_details(JsonValue::object([("reason", "no_free_frame".into())])));
            }
        }
        inner_params.insert("activate", true);
        app.execute_inner("create_palette", &inner_params, options)?
    } else {
        let palette_id = match opt_str(params, "palette_id")? {
            Some(raw) => parse_palette_id(raw)?,
            None => {
                let active = active_palette_id
                    .clone()
                    .or_else(|| {
                        doc.sprite
                            .palette_set
                            .palettes
                            .iter()
                            .find(|p| p.frame_id == first_frame)
                            .map(|p| p.id.clone())
                    })
                    .ok_or_else(|| {
                        CoreError::new(ErrorCode::PaletteNotFound, "Document has no active palette")
                    })?;
                active
            }
        };
        inner_params.insert("palette_id", palette_id.as_str().to_string());
        inner_params.insert("entries", entries_json.clone());
        app.execute_inner("set_palette", &inner_params, options)?
    };
    let palette_id = response.get("palette_id").cloned().unwrap_or(JsonValue::Null);
    let frame_id = response.get("frame_id").cloned().unwrap_or(JsonValue::Null);
    let entry_count = response
        .get("entry_count")
        .cloned()
        .unwrap_or_else(|| decoded.entries.len().into());
    let revision = response.get("revision").cloned().unwrap_or(JsonValue::Null);
    let undo_entry_id = response.get("undo_entry_id").cloned().unwrap_or(JsonValue::Null);
    Ok(JsonValue::object([
        ("palette_id", palette_id),
        ("frame_id", frame_id),
        ("entry_count", entry_count),
        ("revision", revision),
        ("undo_entry_id", undo_entry_id),
        ("warnings", JsonValue::Array(decoded.warnings)),
    ]))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn store_artifact_output(
    app: &mut PixoraApp,
    options: &CallOptions,
    bytes: &[u8],
    media_type: &str,
    label: &str,
    width: Option<u32>,
    height: Option<u32>,
    document_id: &DocumentId,
) -> CoreResult<JsonValue> {
    let artifact = store_artifact(
        app,
        &options.principal.id,
        Some(document_id.clone()),
        Some(label.to_string()),
        media_type,
        bytes.to_vec(),
        width,
        height,
    )?;
    Ok(JsonValue::object([
        ("kind", "artifact".into()),
        ("artifact_id", artifact.id.as_str().to_string().into()),
        (
            "resource_uri",
            format!("pixora://artifacts/{}", artifact.id).into(),
        ),
        ("bytes", (bytes.len() as u64).into()),
        ("media_type", media_type.to_string().into()),
    ]))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn export_output_for_path(
    app: &mut PixoraApp,
    options: &CallOptions,
    root: Option<&files::WorkspaceRoot>,
    path: Option<&str>,
    bytes: &[u8],
    media_type: &str,
    label: &str,
    width: Option<u32>,
    height: Option<u32>,
    overwrite: bool,
    document_id: &DocumentId,
) -> CoreResult<JsonValue> {
    match path {
        Some(relative) => {
            let root = root.ok_or_else(|| {
                CoreError::new(ErrorCode::PathNotAllowed, "Workspace root is not configured")
            })?;
            if !root.writable {
                return Err(CoreError::new(
                    ErrorCode::PermissionDenied,
                    "Workspace root is read-only",
                ));
            }
            let rel = files::normalize_relative_path(relative)?;
            let written = files::write_files_atomic(root, &[(rel.as_str(), bytes, overwrite)])?;
            let path = written.into_iter().next().unwrap_or(rel);
            Ok(JsonValue::object([
                ("kind", "file".into()),
                ("path", path.into()),
                ("bytes", (bytes.len() as u64).into()),
                ("media_type", media_type.to_string().into()),
            ]))
        }
        None => store_artifact_output(app, options, bytes, media_type, label, width, height, document_id),
    }
}

fn palette_media_type(format: PaletteFormat) -> &'static str {
    match format {
        PaletteFormat::Gpl | PaletteFormat::Hex | PaletteFormat::JascPal => "text/plain",
        PaletteFormat::Act | PaletteFormat::RiffPal | PaletteFormat::Col => "application/octet-stream",
    }
}

fn export_palette(app: &mut PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    app.require_scope(&options.principal, scope::EXPORT)?;
    let doc_id = app.doc_id_from_params(params, true)?;
    let format_name = req_str(params, "format")?;
    let format = PaletteFormat::parse(format_name)?;
    let root = match opt_str(params, "path")? {
        Some(_) => Some(files::select_root(app, opt_str(params, "root_id")?)?.clone()),
        None => None,
    };
    let snapshot = app.doc(&doc_id)?.engine.snapshot();
    let doc = snapshot.document();
    let palette = match opt_str(params, "palette_id")? {
        Some(raw) => {
            let id = parse_palette_id(raw)?;
            doc.sprite.palette_set.by_id(&id).ok_or_else(|| {
                CoreError::new(ErrorCode::PaletteNotFound, format!("Palette {id} not found"))
            })?
        }
        None => {
            let active = doc
                .sprite
                .palette_set
                .active_palette_id
                .as_ref()
                .and_then(|id| doc.sprite.palette_set.by_id(id))
                .or_else(|| doc.sprite.palette_set.palettes.first());
            active.ok_or_else(|| CoreError::new(ErrorCode::PaletteNotFound, "Document has no palettes"))?
        }
    };
    let (bytes, warnings) = encode_palette(format, palette)?;
    let overwrite = bool_or(params, "overwrite", false)?;
    let path = opt_str(params, "path")?;
    if path.is_some() && app.policy.limits.max_file_bytes < bytes.len() as u64 {
        return Err(CoreError::limit_exceeded("Palette file exceeds max_file_bytes"));
    }
    let output = export_output_for_path(
        app,
        options,
        root.as_ref(),
        path,
        &bytes,
        palette_media_type(format),
        &format!("palette.{}", format.extension()),
        None,
        None,
        overwrite,
        &doc_id,
    )?;
    Ok(JsonValue::object([
        ("output", output),
        ("format", format.as_str().into()),
        ("entry_count", (palette.entries.len() as u64).into()),
        ("warnings", JsonValue::Array(warnings)),
    ]))
}

fn list_roots(app: &PixoraApp, params: &JsonValue, options: &CallOptions) -> CoreResult<JsonValue> {
    let _ = params;
    app.require_scope(&options.principal, scope::DOCUMENTS_READ)?;
    Ok(JsonValue::object([("roots", files::roots_json(app))]))
}

pub(crate) fn dispatch(
    app: &mut PixoraApp,
    op: &str,
    params: &JsonValue,
    options: &CallOptions,
) -> CoreResult<JsonValue> {
    match op {
        "open_document" => open_document(app, params, options),
        "save_document" => save_document(app, params, options, false),
        "save_document_as" => save_document(app, params, options, true),
        "import_palette" => import_palette(app, params, options),
        "export_palette" => export_palette(app, params, options),
        "list_roots" => list_roots(app, params, options),
        other => Err(CoreError::new(
            ErrorCode::UnsupportedOperation,
            format!("Unknown file operation: {other}"),
        )),
    }
}
