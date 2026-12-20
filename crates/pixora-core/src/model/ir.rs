//! P1 intermediate model representation (`ModelIr`) and strict canonical JSON.
//!
//! The IR mirrors the `DOCM` document model of `11_FILE_FORMAT_ENGINE.md` §4.3
//! without implementing the `.pixora` container or pixel chunks:
//!
//! * `documentFormat: 1` is the model schema version;
//! * layers are serialized in depth-first tree order (siblings by `order`);
//! * cels are serialized by `(frame index, layer order in the canonical tree, layerId)`;
//! * palettes are sorted by frame position; palette entries carry inline colors;
//! * contents are described by `{ contentId, format, width, height }` descriptors;
//! * pixel data is **not** part of the IR.
//!
//! Parsing is strict: wrong types / missing fields yield `INVALID_ARGUMENT`
//! (with `details.path`), unknown fields yield `FORMAT_UNSUPPORTED`, and
//! `documentFormat > 1` yields `FORMAT_UNSUPPORTED` with
//! `actualDocumentFormat` / `supportedDocumentFormat`.
//!
//! Deviations from the raw `DOCM` sketch (documented in the P1 report):
//! * palette entries are inline (`entries: [{ color, name? }]`) instead of
//!   `PLTE` chunk references;
//! * `activePaletteId` is preserved as an optional top-level field;
//! * `contents` descriptors are part of the IR JSON (no `META` chunk yet);
//! * `metadata.extensions` is an optional object.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::color::{BlendMode, ColorMode, Palette, PaletteEntry, PaletteSet, PixelFormat, Rgba8};
use crate::pixel::{CelContent, ContentStore, TileArena};
use crate::policy::Policy;
use crate::util::{
    ContentId, CoreError, CoreResult, DocumentId, ErrorCode, FrameId, IdParseError, JsonValue, LayerId,
    PaletteId, TagId,
};

use super::types::{
    Assets, BackgroundPreference, CanvasSpec, Cel, ColorSpace, Document, DocumentMetadata, DocumentSettings,
    Frame, FrameTag, GridSpec, Layer, LayerFlags, LayerKind, PixelRatio, RgbColor, Selection, Sprite,
    TagDirection,
};
use super::validate::{self, ContentInfo};

/// Supported model schema version (`DOCM.documentFormat`).
pub const DOCUMENT_FORMAT_VERSION: u32 = 1;

/// Content descriptor stored in `ModelIr::contents`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentDescriptor {
    /// Content identifier (`cnt_...`).
    pub content_id: ContentId,
    /// Pixel format of the content buffer.
    pub format: PixelFormat,
    /// Content width in pixels.
    pub width: u32,
    /// Content height in pixels.
    pub height: u32,
}

impl ContentDescriptor {
    /// Builds a descriptor from stored content metadata.
    pub fn from_content(content: &CelContent) -> Self {
        Self {
            content_id: content.id().clone(),
            format: content.format(),
            width: content.width(),
            height: content.height(),
        }
    }

    fn info(&self) -> ContentInfo {
        ContentInfo {
            format: self.format,
            width: self.width,
            height: self.height,
        }
    }
}

/// Canonical, JSON-compatible intermediate representation of one document.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelIr {
    /// Model schema version (`DOCUMENT_FORMAT_VERSION`).
    pub document_format: u32,
    /// Canvas dimensions and pixel ratio.
    pub canvas: CanvasSpec,
    /// Document color mode.
    pub color_mode: ColorMode,
    /// Color-space tag.
    pub color_space: ColorSpace,
    /// Layers in canonical depth-first order.
    pub layers: Vec<Layer>,
    /// Frames in playback order.
    pub frames: Vec<Frame>,
    /// Cels in canonical order.
    pub cels: Vec<Cel>,
    /// Tags in document order.
    pub tags: Vec<FrameTag>,
    /// Palettes in frame-position order.
    pub palettes: Vec<Palette>,
    /// Optional active palette hint.
    pub active_palette_id: Option<PaletteId>,
    /// Content descriptors sorted by `content_id`.
    pub contents: Vec<ContentDescriptor>,
    /// Grid specification (serialized under `settings.grid`).
    pub grid: GridSpec,
    /// Document settings (snap, background preference, user data).
    pub settings: DocumentSettings,
    /// Document metadata.
    pub metadata: DocumentMetadata,
}

fn visit_layer_tree(
    parent_id: Option<&LayerId>,
    layers: &[Layer],
    visited: &mut BTreeSet<LayerId>,
    out: &mut Vec<Layer>,
) {
    let mut children: Vec<&Layer> = layers
        .iter()
        .filter(|layer| layer.parent_id.as_ref() == parent_id)
        .collect();
    children.sort_by(|a, b| (a.order, a.id.as_str()).cmp(&(b.order, b.id.as_str())));
    for child in children {
        if !visited.insert(child.id.clone()) {
            continue;
        }
        out.push(child.clone());
        let child_id = child.id.clone();
        visit_layer_tree(Some(&child_id), layers, visited, out);
    }
}

/// Returns layers in depth-first pre-order (siblings ascending by `order`, then id).
pub(crate) fn canonical_layers(layers: &[Layer]) -> Vec<Layer> {
    let mut out = Vec::with_capacity(layers.len());
    let mut visited = BTreeSet::new();
    visit_layer_tree(None, layers, &mut visited, &mut out);
    // Defensive: keep orphaned/cyclic nodes deterministic instead of dropping them.
    let mut remaining: Vec<&Layer> = layers
        .iter()
        .filter(|layer| !visited.contains(&layer.id))
        .collect();
    remaining.sort_by(|a, b| (a.order, a.id.as_str()).cmp(&(b.order, b.id.as_str())));
    for layer in remaining {
        if visited.insert(layer.id.clone()) {
            out.push(layer.clone());
        }
    }
    out
}

fn canonical_cels(cels: &[Cel], frames: &[Frame], layers_in_tree_order: &[Layer]) -> Vec<Cel> {
    let frame_positions: BTreeMap<&FrameId, usize> = frames
        .iter()
        .enumerate()
        .map(|(index, frame)| (&frame.id, index))
        .collect();
    let layer_ranks: BTreeMap<&LayerId, usize> = layers_in_tree_order
        .iter()
        .enumerate()
        .map(|(index, layer)| (&layer.id, index))
        .collect();
    let mut sorted = cels.to_vec();
    sorted.sort_by(|a, b| {
        let ka = (
            frame_positions.get(&a.frame_id).copied().unwrap_or(usize::MAX),
            layer_ranks.get(&a.layer_id).copied().unwrap_or(usize::MAX),
            a.layer_id.as_str(),
            a.frame_id.as_str(),
        );
        let kb = (
            frame_positions.get(&b.frame_id).copied().unwrap_or(usize::MAX),
            layer_ranks.get(&b.layer_id).copied().unwrap_or(usize::MAX),
            b.layer_id.as_str(),
            b.frame_id.as_str(),
        );
        ka.cmp(&kb)
    });
    sorted
}

fn canonical_palettes(palettes: &[Palette], frames: &[Frame]) -> Vec<Palette> {
    let frame_positions: BTreeMap<&FrameId, usize> = frames
        .iter()
        .enumerate()
        .map(|(index, frame)| (&frame.id, index))
        .collect();
    let mut sorted = palettes.to_vec();
    sorted.sort_by(|a, b| {
        let pa = frame_positions.get(&a.frame_id).copied().unwrap_or(usize::MAX);
        let pb = frame_positions.get(&b.frame_id).copied().unwrap_or(usize::MAX);
        (pa, a.id.as_str()).cmp(&(pb, b.id.as_str()))
    });
    sorted
}

impl ModelIr {
    /// Builds a canonical IR from a document (pixel buffers stay out of the IR).
    ///
    /// Content descriptors are emitted for content referenced by cels, sorted
    /// by `content_id`. Missing referenced content is omitted here and will be
    /// reported by validation / [`ModelIr::into_document`].
    pub fn from_document(document: &Document) -> Self {
        let layers = canonical_layers(&document.sprite.layers);
        let frames = document.sprite.frames.clone();
        let cels = canonical_cels(&document.sprite.cels, &frames, &layers);
        let palettes = canonical_palettes(&document.sprite.palette_set.palettes, &frames);
        let mut referenced: BTreeSet<ContentId> = BTreeSet::new();
        for cel in &cels {
            referenced.insert(cel.content_id.clone());
        }
        let contents = referenced
            .into_iter()
            .filter_map(|content_id| {
                document
                    .contents
                    .get(&content_id)
                    .map(|content| ContentDescriptor::from_content(content))
            })
            .collect();
        Self {
            document_format: DOCUMENT_FORMAT_VERSION,
            canvas: document.sprite.canvas,
            color_mode: document.sprite.color_mode,
            color_space: document.sprite.color_space,
            layers,
            frames,
            cels,
            tags: document.sprite.tags.clone(),
            palettes,
            active_palette_id: document.sprite.palette_set.active_palette_id.clone(),
            contents,
            grid: document.sprite.grid,
            settings: document.settings.clone(),
            metadata: document.metadata.clone(),
        }
    }

    /// Canonicalizes collection ordering in place.
    pub fn canonicalize(&mut self) {
        self.layers = canonical_layers(&self.layers);
        self.cels = canonical_cels(&self.cels, &self.frames, &self.layers);
        self.palettes = canonical_palettes(&self.palettes, &self.frames);
        self.contents.sort_by(|a, b| a.content_id.cmp(&b.content_id));
    }

    /// Returns a canonicalized copy.
    pub fn canonicalized(&self) -> Self {
        let mut copy = self.clone();
        copy.canonicalize();
        copy
    }

    fn sprite(&self) -> Sprite {
        Sprite {
            canvas: self.canvas,
            color_mode: self.color_mode,
            color_space: self.color_space,
            layers: self.layers.clone(),
            frames: self.frames.clone(),
            cels: self.cels.clone(),
            tags: self.tags.clone(),
            palette_set: PaletteSet {
                palettes: self.palettes.clone(),
                active_palette_id: self.active_palette_id.clone(),
            },
            assets: Assets::default(),
            grid: self.grid,
        }
    }

    /// Validates IR structure and model invariants against `policy`.
    pub fn validate(&self, policy: &Policy) -> CoreResult<()> {
        if self.document_format != DOCUMENT_FORMAT_VERSION {
            if self.document_format > DOCUMENT_FORMAT_VERSION {
                return Err(unsupported_document_format(self.document_format));
            }
            return Err(error_at(
                ErrorCode::InvalidArgument,
                "documentFormat must be a supported positive version",
                "documentFormat",
                [("actualDocumentFormat", self.document_format.into())],
            ));
        }

        let mut lookup: BTreeMap<ContentId, ContentInfo> = BTreeMap::new();
        let required_format = self.color_mode.pixel_format();
        for (index, descriptor) in self.contents.iter().enumerate() {
            let path = format!("contents[{index}]");
            if descriptor.width == 0 || descriptor.height == 0 {
                return Err(error_at(
                    ErrorCode::ValueOutOfRange,
                    format!(
                        "Content descriptor {} has zero dimensions {}x{}",
                        descriptor.content_id, descriptor.width, descriptor.height
                    ),
                    &format!("{path}.width"),
                    [("contentId", descriptor.content_id.as_str().into())],
                ));
            }
            if lookup
                .insert(descriptor.content_id.clone(), descriptor.info())
                .is_some()
            {
                return Err(error_at(
                    ErrorCode::InvalidArgument,
                    format!("Duplicate content descriptor {}", descriptor.content_id),
                    &format!("{path}.contentId"),
                    [("contentId", descriptor.content_id.as_str().into())],
                ));
            }
            if descriptor.format != required_format {
                return Err(error_at(
                    ErrorCode::UnsupportedColorMode,
                    format!(
                        "Content {} has format {}, but color mode {} requires {}",
                        descriptor.content_id,
                        descriptor.format.as_str(),
                        self.color_mode.as_str(),
                        required_format.as_str()
                    ),
                    &format!("{path}.format"),
                    [
                        ("contentId", descriptor.content_id.as_str().into()),
                        ("expectedFormat", required_format.as_str().into()),
                        ("actualFormat", descriptor.format.as_str().into()),
                    ],
                ));
            }
        }
        let sprite = self.sprite();
        let lookup_fn = |id: &ContentId| lookup.get(id).copied();
        validate::validate_sprite_with(&sprite, &lookup_fn, policy)?;
        validate::validate_settings(&self.settings)?;
        validate::validate_metadata(&self.metadata, policy)?;
        Ok(())
    }

    /// Serializes the model to a canonical JSON value.
    pub fn to_json(&self) -> JsonValue {
        let canonical = self.canonicalized();
        let mut root = JsonValue::empty_object();
        root.insert("documentFormat", canonical.document_format);
        root.insert("canvas", canvas_to_json(&canonical.canvas));
        root.insert("colorMode", canonical.color_mode.as_str());
        root.insert("colorSpace", canonical.color_space.as_str());
        root.insert(
            "layers",
            JsonValue::array(canonical.layers.iter().map(layer_to_json)),
        );
        root.insert(
            "frames",
            JsonValue::array(canonical.frames.iter().map(frame_to_json)),
        );
        root.insert("cels", JsonValue::array(canonical.cels.iter().map(cel_to_json)));
        root.insert("tags", JsonValue::array(canonical.tags.iter().map(tag_to_json)));
        root.insert(
            "palettes",
            JsonValue::array(canonical.palettes.iter().map(palette_to_json)),
        );
        if let Some(active) = &canonical.active_palette_id {
            root.insert("activePaletteId", active.as_str());
        }
        root.insert(
            "contents",
            JsonValue::array(canonical.contents.iter().map(descriptor_to_json)),
        );
        root.insert("settings", settings_to_json(&canonical.grid, &canonical.settings));
        root.insert("metadata", metadata_to_json(&canonical.metadata));
        root
    }

    /// Serializes the model to a compact canonical JSON string.
    pub fn to_json_string(&self) -> String {
        self.to_json().to_json_string()
    }

    /// Parses a strict canonical-compatible JSON value using production policy limits.
    pub fn from_json(value: &JsonValue) -> CoreResult<Self> {
        Self::from_json_with_policy(value, &Policy::production_defaults())
    }

    /// Parses a strict canonical-compatible JSON value and validates using `policy`.
    pub fn from_json_with_policy(value: &JsonValue, policy: &Policy) -> CoreResult<Self> {
        let mut ir = parse_model_ir(value)?;
        ir.canonicalize();
        ir.validate(policy)?;
        Ok(ir)
    }

    /// Parses a JSON string using production policy limits.
    pub fn from_json_str(input: &str) -> CoreResult<Self> {
        let value = JsonValue::parse(input).map_err(|error| {
            CoreError::invalid_argument(format!("Invalid JSON: {error}"))
                .with_details(JsonValue::object([("path", "".into())]))
        })?;
        Self::from_json(&value)
    }

    /// Reconstructs a validated document using production policy limits.
    pub fn into_document(
        self,
        id: DocumentId,
        revision: u64,
        contents: ContentStore,
        tile_arena: Arc<TileArena>,
    ) -> CoreResult<Document> {
        self.into_document_with_policy(id, revision, contents, tile_arena, &Policy::production_defaults())
    }

    /// Reconstructs a document validated against `policy`.
    pub fn into_document_with_policy(
        self,
        id: DocumentId,
        revision: u64,
        contents: ContentStore,
        tile_arena: Arc<TileArena>,
        policy: &Policy,
    ) -> CoreResult<Document> {
        if self.document_format != DOCUMENT_FORMAT_VERSION {
            if self.document_format > DOCUMENT_FORMAT_VERSION {
                return Err(unsupported_document_format(self.document_format));
            }
            return Err(error_at(
                ErrorCode::InvalidArgument,
                "documentFormat must be a supported positive version",
                "documentFormat",
                [("actualDocumentFormat", self.document_format.into())],
            ));
        }
        self.validate(policy)?;
        let mut ir = self;
        ir.canonicalize();
        let mut described: BTreeSet<ContentId> = BTreeSet::new();
        for (index, descriptor) in ir.contents.iter().enumerate() {
            let path = format!("contents[{index}].contentId");
            let Some(actual) = contents.get(&descriptor.content_id) else {
                return Err(error_at(
                    ErrorCode::NotFound,
                    format!(
                        "Content descriptor references missing content {}",
                        descriptor.content_id
                    ),
                    &path,
                    [("contentId", descriptor.content_id.as_str().into())],
                ));
            };
            if actual.format() != descriptor.format
                || actual.width() != descriptor.width
                || actual.height() != descriptor.height
            {
                return Err(error_at(
                    ErrorCode::InvalidArgument,
                    format!(
                        "Content descriptor for {} does not match stored content ({} {}x{})",
                        descriptor.content_id,
                        actual.format().as_str(),
                        actual.width(),
                        actual.height()
                    ),
                    &format!("contents[{index}]"),
                    [
                        ("contentId", descriptor.content_id.as_str().into()),
                        ("expectedFormat", descriptor.format.as_str().into()),
                        ("actualFormat", actual.format().as_str().into()),
                        ("expectedWidth", descriptor.width.into()),
                        ("actualWidth", actual.width().into()),
                        ("expectedHeight", descriptor.height.into()),
                        ("actualHeight", actual.height().into()),
                    ],
                ));
            }
            described.insert(descriptor.content_id.clone());
        }
        for (index, cel) in ir.cels.iter().enumerate() {
            if !described.contains(&cel.content_id) {
                return Err(error_at(
                    ErrorCode::InvalidArgument,
                    format!(
                        "Cel references content {} which is missing from the IR content descriptors",
                        cel.content_id
                    ),
                    &format!("cels[{index}].contentId"),
                    [("contentId", cel.content_id.as_str().into())],
                ));
            }
        }

        let sprite = ir.sprite();
        let selection = Selection::empty(ir.canvas.width, ir.canvas.height);
        let document = Document {
            id,
            revision,
            sprite,
            selection,
            settings: ir.settings,
            metadata: ir.metadata,
            contents,
            tile_arena,
        };
        document.validate(policy)?;
        Ok(document)
    }
}

fn unsupported_document_format(actual: u32) -> CoreError {
    CoreError::new(
        ErrorCode::FormatUnsupported,
        format!("Unsupported documentFormat {actual}; supported version is {DOCUMENT_FORMAT_VERSION}"),
    )
    .with_details(JsonValue::object([
        ("path", "documentFormat".into()),
        ("actualDocumentFormat", actual.into()),
        ("supportedDocumentFormat", DOCUMENT_FORMAT_VERSION.into()),
    ]))
}

// ---------------------------------------------------------------------------
// Serialization
// ---------------------------------------------------------------------------

fn canvas_to_json(canvas: &CanvasSpec) -> JsonValue {
    JsonValue::object([
        ("width", canvas.width.into()),
        ("height", canvas.height.into()),
        (
            "pixelRatio",
            JsonValue::object([
                ("w", canvas.pixel_ratio.w.into()),
                ("h", canvas.pixel_ratio.h.into()),
            ]),
        ),
    ])
}

fn layer_to_json(layer: &Layer) -> JsonValue {
    let flags = &layer.flags;
    let mut obj = JsonValue::object([
        ("id", layer.id.as_str().into()),
        (
            "parentId",
            layer
                .parent_id
                .as_ref()
                .map_or(JsonValue::Null, |id| id.as_str().into()),
        ),
        ("kind", layer.kind.as_str().into()),
        ("name", layer.name.clone().into()),
        ("order", layer.order.into()),
        (
            "flags",
            JsonValue::object([
                ("visible", flags.visible.into()),
                ("locked", flags.locked.into()),
                ("background", flags.background.into()),
                ("continuous", flags.continuous.into()),
                ("collapsed", flags.collapsed.into()),
            ]),
        ),
        ("opacity", layer.opacity.into()),
        ("blendMode", layer.blend_mode.as_str().into()),
        ("clipping", layer.clipping.into()),
    ]);
    if let Some(user_data) = &layer.user_data {
        obj.insert("userData", user_data.clone());
    }
    obj
}

fn frame_to_json(frame: &Frame) -> JsonValue {
    JsonValue::object([
        ("id", frame.id.as_str().into()),
        ("durationMs", frame.duration_ms.into()),
    ])
}

fn cel_to_json(cel: &Cel) -> JsonValue {
    JsonValue::object([
        ("layerId", cel.layer_id.as_str().into()),
        ("frameId", cel.frame_id.as_str().into()),
        ("contentId", cel.content_id.as_str().into()),
        ("x", cel.x.into()),
        ("y", cel.y.into()),
        ("opacity", cel.opacity.into()),
        ("zIndex", cel.z_index.into()),
    ])
}

fn tag_to_json(tag: &FrameTag) -> JsonValue {
    let mut obj = JsonValue::object([
        ("id", tag.id.as_str().into()),
        ("name", tag.name.clone().into()),
        ("startFrameId", tag.start_frame_id.as_str().into()),
        ("endFrameId", tag.end_frame_id.as_str().into()),
        ("direction", tag.direction.as_str().into()),
        ("repeat", tag.repeat.into()),
        ("color", tag.color.to_hex().into()),
    ]);
    if let Some(user_data) = &tag.user_data {
        obj.insert("userData", user_data.clone());
    }
    obj
}

fn palette_to_json(palette: &Palette) -> JsonValue {
    let entries: Vec<JsonValue> = palette
        .entries
        .iter()
        .map(|entry| {
            let mut obj = JsonValue::object([("color", entry.color.to_hex().into())]);
            if let Some(name) = &entry.name {
                obj.insert("name", name.clone());
            }
            obj
        })
        .collect();
    let mut obj = JsonValue::object([
        ("id", palette.id.as_str().into()),
        ("frameId", palette.frame_id.as_str().into()),
        ("entries", JsonValue::array(entries)),
    ]);
    if let Some(name) = &palette.name {
        obj.insert("name", name.clone());
    }
    if let Some(source) = &palette.source {
        obj.insert("source", source.clone());
    }
    if let Some(index) = palette.transparent_index {
        obj.insert("transparentIndex", index);
    }
    obj
}

fn descriptor_to_json(descriptor: &ContentDescriptor) -> JsonValue {
    JsonValue::object([
        ("contentId", descriptor.content_id.as_str().into()),
        ("format", descriptor.format.as_str().into()),
        ("width", descriptor.width.into()),
        ("height", descriptor.height.into()),
    ])
}

fn grid_to_json(grid: &GridSpec) -> JsonValue {
    JsonValue::object([
        ("width", grid.width.into()),
        ("height", grid.height.into()),
        ("originX", grid.origin_x.into()),
        ("originY", grid.origin_y.into()),
    ])
}

fn settings_to_json(grid: &GridSpec, settings: &DocumentSettings) -> JsonValue {
    let mut obj = JsonValue::object([
        ("grid", grid_to_json(grid)),
        ("snapToGrid", settings.snap_to_grid.into()),
        (
            "backgroundColorPreference",
            settings.background_preference.to_wire_string().into(),
        ),
    ]);
    if let Some(user_data) = &settings.user_data {
        obj.insert("userData", user_data.clone());
    }
    obj
}

fn metadata_to_json(metadata: &DocumentMetadata) -> JsonValue {
    let mut obj = JsonValue::empty_object();
    if let Some(title) = &metadata.title {
        obj.insert("title", title.clone());
    }
    if let Some(created_at) = &metadata.created_at {
        obj.insert("createdAt", created_at.clone());
    }
    if let Some(modified_at) = &metadata.modified_at {
        obj.insert("modifiedAt", modified_at.clone());
    }
    if let Some(app_version) = &metadata.app_version {
        obj.insert("appVersion", app_version.clone());
    }
    if let Some(custom) = &metadata.custom {
        obj.insert("custom", custom.clone());
    }
    if let Some(extensions) = &metadata.extensions {
        obj.insert("extensions", extensions.clone());
    }
    obj
}

// ---------------------------------------------------------------------------
// Strict JSON parsing
// ---------------------------------------------------------------------------

type JsonObject = BTreeMap<String, JsonValue>;

fn join_path(container: &str, field: &str) -> String {
    if container.is_empty() {
        field.to_string()
    } else {
        format!("{container}.{field}")
    }
}

fn error_at(
    code: ErrorCode,
    message: impl Into<String>,
    path: &str,
    extras: impl IntoIterator<Item = (&'static str, JsonValue)>,
) -> CoreError {
    let mut obj = JsonValue::object([("path", path.to_string().into())]);
    for (key, value) in extras {
        obj.insert(key, value);
    }
    CoreError::new(code, message).with_details(obj)
}

fn attach_path(mut error: CoreError, path: &str) -> CoreError {
    let mut obj = match error.details.take() {
        Some(JsonValue::Object(map)) => map,
        _ => BTreeMap::new(),
    };
    obj.entry("path".to_string())
        .or_insert_with(|| path.to_string().into());
    error.details = Some(JsonValue::Object(obj));
    error
}

fn wrong_type(path: &str, expected: &str) -> CoreError {
    error_at(
        ErrorCode::InvalidArgument,
        format!("{path}: expected {expected}"),
        path,
        [("expected", expected.into())],
    )
}

fn unknown_field(container: &str, field: &str) -> CoreError {
    let path = join_path(container, field);
    error_at(
        ErrorCode::FormatUnsupported,
        format!("Unknown field '{field}' at {path}"),
        &path,
        [("field", field.into())],
    )
}

fn check_fields(obj: &JsonObject, container: &str, allowed: &[&str]) -> CoreResult<()> {
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(unknown_field(container, key));
        }
    }
    Ok(())
}

fn required<'a>(obj: &'a JsonObject, container: &str, field: &str) -> CoreResult<&'a JsonValue> {
    obj.get(field).ok_or_else(|| {
        let path = join_path(container, field);
        error_at(
            ErrorCode::InvalidArgument,
            format!("Missing required field '{field}' at {path}"),
            &path,
            [("field", field.into())],
        )
    })
}

fn expect_object<'a>(value: &'a JsonValue, path: &str) -> CoreResult<&'a JsonObject> {
    value.as_object().ok_or_else(|| wrong_type(path, "object"))
}

fn expect_array<'a>(value: &'a JsonValue, path: &str) -> CoreResult<&'a [JsonValue]> {
    value.as_array().ok_or_else(|| wrong_type(path, "array"))
}

fn expect_string<'a>(value: &'a JsonValue, path: &str) -> CoreResult<&'a str> {
    value.as_str().ok_or_else(|| wrong_type(path, "string"))
}

fn expect_bool(value: &JsonValue, path: &str) -> CoreResult<bool> {
    value.as_bool().ok_or_else(|| wrong_type(path, "boolean"))
}

fn expect_int(value: &JsonValue, path: &str, min: i64, max: i64) -> CoreResult<i64> {
    let Some(number) = value.as_i64() else {
        return Err(wrong_type(path, "integer"));
    };
    if number < min || number > max {
        return Err(error_at(
            ErrorCode::ValueOutOfRange,
            format!("{path}: integer {number} is outside the range {min}..={max}"),
            path,
            [
                ("min", min.into()),
                ("max", max.into()),
                ("actual", number.into()),
            ],
        ));
    }
    Ok(number)
}

fn expect_u8(value: &JsonValue, path: &str) -> CoreResult<u8> {
    Ok(expect_int(value, path, 0, i64::from(u8::MAX))? as u8)
}

fn expect_u16(value: &JsonValue, path: &str) -> CoreResult<u16> {
    Ok(expect_int(value, path, 0, i64::from(u16::MAX))? as u16)
}

fn expect_u32(value: &JsonValue, path: &str) -> CoreResult<u32> {
    Ok(expect_int(value, path, 0, i64::from(u32::MAX))? as u32)
}

fn expect_i32(value: &JsonValue, path: &str) -> CoreResult<i32> {
    Ok(expect_int(value, path, i64::from(i32::MIN), i64::from(i32::MAX))? as i32)
}

fn expect_object_value(value: &JsonValue, path: &str) -> CoreResult<JsonValue> {
    if matches!(value, JsonValue::Object(_)) {
        Ok(value.clone())
    } else {
        Err(wrong_type(path, "object"))
    }
}

fn parse_id<T>(
    value: &JsonValue,
    path: &str,
    parser: impl FnOnce(&str) -> Result<T, IdParseError>,
) -> CoreResult<T> {
    let text = expect_string(value, path)?;
    parser(text).map_err(|error| {
        error_at(
            ErrorCode::InvalidArgument,
            format!("{path}: {error}"),
            path,
            [("value", text.into())],
        )
    })
}

fn optional_object_field(obj: &JsonObject, container: &str, field: &str) -> CoreResult<Option<JsonValue>> {
    match obj.get(field) {
        Some(value) => Ok(Some(expect_object_value(value, &join_path(container, field))?)),
        None => Ok(None),
    }
}

fn optional_string_field(obj: &JsonObject, container: &str, field: &str) -> CoreResult<Option<String>> {
    match obj.get(field) {
        Some(value) => Ok(Some(
            expect_string(value, &join_path(container, field))?.to_string(),
        )),
        None => Ok(None),
    }
}

fn parse_canvas(value: &JsonValue) -> CoreResult<CanvasSpec> {
    let obj = expect_object(value, "canvas")?;
    check_fields(obj, "canvas", &["width", "height", "pixelRatio"])?;
    let width = expect_u32(required(obj, "canvas", "width")?, "canvas.width")?;
    let height = expect_u32(required(obj, "canvas", "height")?, "canvas.height")?;
    let ratio_value = required(obj, "canvas", "pixelRatio")?;
    let ratio = expect_object(ratio_value, "canvas.pixelRatio")?;
    check_fields(ratio, "canvas.pixelRatio", &["w", "h"])?;
    let w = expect_u16(required(ratio, "canvas.pixelRatio", "w")?, "canvas.pixelRatio.w")?;
    let h = expect_u16(required(ratio, "canvas.pixelRatio", "h")?, "canvas.pixelRatio.h")?;
    Ok(CanvasSpec {
        width,
        height,
        pixel_ratio: PixelRatio::new(w, h),
    })
}

fn parse_layers(value: &JsonValue) -> CoreResult<Vec<Layer>> {
    let items = expect_array(value, "layers")?;
    let mut layers = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let path = format!("layers[{index}]");
        let obj = expect_object(item, &path)?;
        check_fields(
            obj,
            &path,
            &[
                "id",
                "parentId",
                "kind",
                "name",
                "order",
                "flags",
                "opacity",
                "blendMode",
                "clipping",
                "userData",
            ],
        )?;
        let id = parse_id(required(obj, &path, "id")?, &format!("{path}.id"), LayerId::parse)?;
        let parent_id = match required(obj, &path, "parentId")? {
            JsonValue::Null => None,
            value => Some(parse_id(value, &format!("{path}.parentId"), LayerId::parse)?),
        };
        let kind_path = format!("{path}.kind");
        let kind = LayerKind::parse(expect_string(required(obj, &path, "kind")?, &kind_path)?)
            .map_err(|error| attach_path(error, &kind_path))?;
        let name = expect_string(required(obj, &path, "name")?, &format!("{path}.name"))?.to_string();
        let order = expect_u32(required(obj, &path, "order")?, &format!("{path}.order"))?;
        let flags_value = required(obj, &path, "flags")?;
        let flags_path = format!("{path}.flags");
        let flags_obj = expect_object(flags_value, &flags_path)?;
        check_fields(
            flags_obj,
            &flags_path,
            &["visible", "locked", "background", "continuous", "collapsed"],
        )?;
        let flags = LayerFlags {
            visible: expect_bool(
                required(flags_obj, &flags_path, "visible")?,
                &format!("{flags_path}.visible"),
            )?,
            locked: expect_bool(
                required(flags_obj, &flags_path, "locked")?,
                &format!("{flags_path}.locked"),
            )?,
            background: expect_bool(
                required(flags_obj, &flags_path, "background")?,
                &format!("{flags_path}.background"),
            )?,
            continuous: expect_bool(
                required(flags_obj, &flags_path, "continuous")?,
                &format!("{flags_path}.continuous"),
            )?,
            collapsed: expect_bool(
                required(flags_obj, &flags_path, "collapsed")?,
                &format!("{flags_path}.collapsed"),
            )?,
        };
        let opacity = expect_u8(required(obj, &path, "opacity")?, &format!("{path}.opacity"))?;
        let blend_path = format!("{path}.blendMode");
        let blend_mode = BlendMode::parse(expect_string(required(obj, &path, "blendMode")?, &blend_path)?)
            .map_err(|error| attach_path(error, &blend_path))?;
        let clipping = expect_bool(required(obj, &path, "clipping")?, &format!("{path}.clipping"))?;
        let user_data = optional_object_field(obj, &path, "userData")?;
        layers.push(Layer {
            id,
            parent_id,
            kind,
            name,
            order,
            flags,
            opacity,
            blend_mode,
            clipping,
            user_data,
        });
    }
    Ok(layers)
}

fn parse_frames(value: &JsonValue) -> CoreResult<Vec<Frame>> {
    let items = expect_array(value, "frames")?;
    let mut frames = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let path = format!("frames[{index}]");
        let obj = expect_object(item, &path)?;
        check_fields(obj, &path, &["id", "durationMs"])?;
        let id = parse_id(required(obj, &path, "id")?, &format!("{path}.id"), FrameId::parse)?;
        let duration_ms = expect_u16(required(obj, &path, "durationMs")?, &format!("{path}.durationMs"))?;
        frames.push(Frame { id, duration_ms });
    }
    Ok(frames)
}

fn parse_cels(value: &JsonValue) -> CoreResult<Vec<Cel>> {
    let items = expect_array(value, "cels")?;
    let mut cels = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let path = format!("cels[{index}]");
        let obj = expect_object(item, &path)?;
        check_fields(
            obj,
            &path,
            &["layerId", "frameId", "contentId", "x", "y", "opacity", "zIndex"],
        )?;
        let layer_id = parse_id(
            required(obj, &path, "layerId")?,
            &format!("{path}.layerId"),
            LayerId::parse,
        )?;
        let frame_id = parse_id(
            required(obj, &path, "frameId")?,
            &format!("{path}.frameId"),
            FrameId::parse,
        )?;
        let content_id = parse_id(
            required(obj, &path, "contentId")?,
            &format!("{path}.contentId"),
            ContentId::parse,
        )?;
        let x = expect_i32(required(obj, &path, "x")?, &format!("{path}.x"))?;
        let y = expect_i32(required(obj, &path, "y")?, &format!("{path}.y"))?;
        let opacity = expect_u8(required(obj, &path, "opacity")?, &format!("{path}.opacity"))?;
        let z_index = expect_i32(required(obj, &path, "zIndex")?, &format!("{path}.zIndex"))?;
        cels.push(Cel {
            layer_id,
            frame_id,
            content_id,
            x,
            y,
            opacity,
            z_index,
        });
    }
    Ok(cels)
}

fn parse_tags(value: &JsonValue) -> CoreResult<Vec<FrameTag>> {
    let items = expect_array(value, "tags")?;
    let mut tags = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let path = format!("tags[{index}]");
        let obj = expect_object(item, &path)?;
        check_fields(
            obj,
            &path,
            &[
                "id",
                "name",
                "startFrameId",
                "endFrameId",
                "direction",
                "repeat",
                "color",
                "userData",
            ],
        )?;
        let id = parse_id(required(obj, &path, "id")?, &format!("{path}.id"), TagId::parse)?;
        let name = expect_string(required(obj, &path, "name")?, &format!("{path}.name"))?.to_string();
        let start_frame_id = parse_id(
            required(obj, &path, "startFrameId")?,
            &format!("{path}.startFrameId"),
            FrameId::parse,
        )?;
        let end_frame_id = parse_id(
            required(obj, &path, "endFrameId")?,
            &format!("{path}.endFrameId"),
            FrameId::parse,
        )?;
        let direction_path = format!("{path}.direction");
        let direction = TagDirection::parse(expect_string(
            required(obj, &path, "direction")?,
            &direction_path,
        )?)
        .map_err(|error| attach_path(error, &direction_path))?;
        let repeat = expect_u16(required(obj, &path, "repeat")?, &format!("{path}.repeat"))?;
        let color_path = format!("{path}.color");
        let color = RgbColor::parse(expect_string(required(obj, &path, "color")?, &color_path)?)
            .map_err(|error| attach_path(error, &color_path))?;
        let user_data = optional_object_field(obj, &path, "userData")?;
        tags.push(FrameTag {
            id,
            name,
            start_frame_id,
            end_frame_id,
            direction,
            repeat,
            color,
            user_data,
        });
    }
    Ok(tags)
}

fn parse_palettes(value: &JsonValue) -> CoreResult<Vec<Palette>> {
    let items = expect_array(value, "palettes")?;
    let mut palettes = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let path = format!("palettes[{index}]");
        let obj = expect_object(item, &path)?;
        check_fields(
            obj,
            &path,
            &["id", "frameId", "entries", "name", "source", "transparentIndex"],
        )?;
        let id = parse_id(
            required(obj, &path, "id")?,
            &format!("{path}.id"),
            PaletteId::parse,
        )?;
        let frame_id = parse_id(
            required(obj, &path, "frameId")?,
            &format!("{path}.frameId"),
            FrameId::parse,
        )?;
        let name = optional_string_field(obj, &path, "name")?;
        let source = optional_string_field(obj, &path, "source")?;
        let transparent_index = match obj.get("transparentIndex") {
            Some(value) => Some(expect_u8(value, &format!("{path}.transparentIndex"))?),
            None => None,
        };
        let entries_value = required(obj, &path, "entries")?;
        let entries_path = format!("{path}.entries");
        let entry_items = expect_array(entries_value, &entries_path)?;
        let mut entries = Vec::with_capacity(entry_items.len());
        for (entry_index, entry_item) in entry_items.iter().enumerate() {
            let entry_path = format!("{entries_path}[{entry_index}]");
            let entry_obj = expect_object(entry_item, &entry_path)?;
            check_fields(entry_obj, &entry_path, &["color", "name"])?;
            let color_path = format!("{entry_path}.color");
            let color = Rgba8::parse_hex(expect_string(
                required(entry_obj, &entry_path, "color")?,
                &color_path,
            )?)
            .map_err(|error| attach_path(error, &color_path))?;
            let entry_name = optional_string_field(entry_obj, &entry_path, "name")?;
            entries.push(PaletteEntry {
                color,
                name: entry_name,
            });
        }
        palettes.push(Palette {
            id,
            frame_id,
            entries,
            name,
            source,
            transparent_index,
        });
    }
    Ok(palettes)
}

fn parse_contents(value: &JsonValue) -> CoreResult<Vec<ContentDescriptor>> {
    let items = expect_array(value, "contents")?;
    let mut descriptors = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let path = format!("contents[{index}]");
        let obj = expect_object(item, &path)?;
        check_fields(obj, &path, &["contentId", "format", "width", "height"])?;
        let content_id = parse_id(
            required(obj, &path, "contentId")?,
            &format!("{path}.contentId"),
            ContentId::parse,
        )?;
        let format_path = format!("{path}.format");
        let format = PixelFormat::parse(expect_string(required(obj, &path, "format")?, &format_path)?)
            .map_err(|error| attach_path(error, &format_path))?;
        let width = expect_u32(required(obj, &path, "width")?, &format!("{path}.width"))?;
        let height = expect_u32(required(obj, &path, "height")?, &format!("{path}.height"))?;
        descriptors.push(ContentDescriptor {
            content_id,
            format,
            width,
            height,
        });
    }
    Ok(descriptors)
}

fn parse_grid(value: &JsonValue, path: &str) -> CoreResult<GridSpec> {
    let obj = expect_object(value, path)?;
    check_fields(obj, path, &["width", "height", "originX", "originY"])?;
    Ok(GridSpec {
        width: expect_u16(required(obj, path, "width")?, &join_path(path, "width"))?,
        height: expect_u16(required(obj, path, "height")?, &join_path(path, "height"))?,
        origin_x: expect_i32(required(obj, path, "originX")?, &join_path(path, "originX"))?,
        origin_y: expect_i32(required(obj, path, "originY")?, &join_path(path, "originY"))?,
    })
}

fn parse_settings(value: &JsonValue) -> CoreResult<(GridSpec, DocumentSettings)> {
    let path = "settings";
    let obj = expect_object(value, path)?;
    check_fields(
        obj,
        path,
        &["grid", "snapToGrid", "backgroundColorPreference", "userData"],
    )?;
    let grid = parse_grid(required(obj, path, "grid")?, "settings.grid")?;
    let snap_to_grid = expect_bool(required(obj, path, "snapToGrid")?, "settings.snapToGrid")?;
    let background_path = "settings.backgroundColorPreference";
    let background_preference = BackgroundPreference::parse(expect_string(
        required(obj, path, "backgroundColorPreference")?,
        background_path,
    )?)
    .map_err(|error| attach_path(error, background_path))?;
    let user_data = optional_object_field(obj, path, "userData")?;
    Ok((
        grid,
        DocumentSettings {
            snap_to_grid,
            background_preference,
            user_data,
        },
    ))
}

fn parse_metadata(value: &JsonValue) -> CoreResult<DocumentMetadata> {
    let path = "metadata";
    let obj = expect_object(value, path)?;
    check_fields(
        obj,
        path,
        &[
            "title",
            "createdAt",
            "modifiedAt",
            "appVersion",
            "custom",
            "extensions",
        ],
    )?;
    Ok(DocumentMetadata {
        title: optional_string_field(obj, path, "title")?,
        created_at: optional_string_field(obj, path, "createdAt")?,
        modified_at: optional_string_field(obj, path, "modifiedAt")?,
        app_version: optional_string_field(obj, path, "appVersion")?,
        custom: optional_object_field(obj, path, "custom")?,
        extensions: optional_object_field(obj, path, "extensions")?,
    })
}

fn parse_model_ir(value: &JsonValue) -> CoreResult<ModelIr> {
    let obj = expect_object(value, "")?;
    check_fields(
        obj,
        "",
        &[
            "documentFormat",
            "canvas",
            "colorMode",
            "colorSpace",
            "layers",
            "frames",
            "cels",
            "tags",
            "palettes",
            "activePaletteId",
            "contents",
            "settings",
            "metadata",
        ],
    )?;
    let format_value = required(obj, "", "documentFormat")?;
    let format_int = expect_int(format_value, "documentFormat", 0, i64::from(u32::MAX))?;
    let document_format = format_int as u32;
    if document_format > DOCUMENT_FORMAT_VERSION {
        return Err(unsupported_document_format(document_format));
    }
    if document_format == 0 {
        return Err(error_at(
            ErrorCode::InvalidArgument,
            "documentFormat must be at least 1",
            "documentFormat",
            [("actualDocumentFormat", document_format.into())],
        ));
    }

    let canvas = parse_canvas(required(obj, "", "canvas")?)?;
    let color_mode_path = "colorMode";
    let color_mode = ColorMode::parse(expect_string(required(obj, "", "colorMode")?, color_mode_path)?)
        .map_err(|error| attach_path(error, color_mode_path))?;
    let color_space_path = "colorSpace";
    let color_space = ColorSpace::parse(expect_string(required(obj, "", "colorSpace")?, color_space_path)?)
        .map_err(|error| attach_path(error, color_space_path))?;
    let layers = parse_layers(required(obj, "", "layers")?)?;
    let frames = parse_frames(required(obj, "", "frames")?)?;
    let cels = parse_cels(required(obj, "", "cels")?)?;
    let tags = parse_tags(required(obj, "", "tags")?)?;
    let palettes = parse_palettes(required(obj, "", "palettes")?)?;
    let active_palette_id = match obj.get("activePaletteId") {
        Some(value) => Some(parse_id(value, "activePaletteId", PaletteId::parse)?),
        None => None,
    };
    let contents = parse_contents(required(obj, "", "contents")?)?;
    let (grid, settings) = parse_settings(required(obj, "", "settings")?)?;
    let metadata = parse_metadata(required(obj, "", "metadata")?)?;
    Ok(ModelIr {
        document_format,
        canvas,
        color_mode,
        color_space,
        layers,
        frames,
        cels,
        tags,
        palettes,
        active_palette_id,
        contents,
        grid,
        settings,
        metadata,
    })
}
