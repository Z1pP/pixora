//! Core document model types (P1): document, sprite, layers, frames, cels,
//! tags, selection, settings and metadata.
//!
//! Model types are plain data. Invariants are checked by [`Document::validate`]
//! / [`Sprite::validate`] (see [`super::validate`]); transactions and mutators
//! arrive in P2.

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use crate::color::{BlendMode, ColorMode, PaletteSet, PixelFormat, Rgba8};
use crate::geometry::{BitMask, Rect};
use crate::pixel::{ContentStore, TileArena};
use crate::policy::Policy;
use crate::util::{
    ContentId, CoreError, CoreResult, DocumentId, FrameId, JsonValue, LayerId, PaletteId, TagId, ToJson,
};

use super::ir::ModelIr;
use super::validate;

/// Color space tag (`sRGB` by default; no ICC processing in v1.0).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum ColorSpace {
    /// Standard RGB (wire name `sRGB`).
    #[default]
    Srgb,
    /// Linear-light sRGB (wire name `linear-srgb`).
    LinearSrgb,
    /// Unspecified / unknown color space.
    Unspecified,
}

impl ColorSpace {
    /// Canonical wire name used in model IR / `.pixora` / API.
    pub const fn as_str(self) -> &'static str {
        match self {
            ColorSpace::Srgb => "sRGB",
            ColorSpace::LinearSrgb => "linear-srgb",
            ColorSpace::Unspecified => "unspecified",
        }
    }

    /// Parses a wire name (case-sensitive as defined by the format).
    pub fn parse(input: &str) -> CoreResult<Self> {
        match input {
            "sRGB" => Ok(ColorSpace::Srgb),
            "linear-srgb" => Ok(ColorSpace::LinearSrgb),
            "unspecified" => Ok(ColorSpace::Unspecified),
            other => Err(
                CoreError::invalid_argument(format!("Unknown color space: {other:?}")).with_details(
                    JsonValue::object([("field", "colorSpace".into()), ("value", other.into())]),
                ),
            ),
        }
    }
}

impl fmt::Display for ColorSpace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ColorSpace {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl ToJson for ColorSpace {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.as_str().to_string())
    }
}

/// Pixel aspect ratio (`pixelRatio { w, h }`), both components positive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PixelRatio {
    /// Horizontal component (non-zero in valid documents).
    pub w: u16,
    /// Vertical component (non-zero in valid documents).
    pub h: u16,
}

impl PixelRatio {
    /// Square pixels `1:1`.
    pub const SQUARE: PixelRatio = PixelRatio { w: 1, h: 1 };

    /// Creates a pixel ratio.
    pub const fn new(w: u16, h: u16) -> Self {
        Self { w, h }
    }
}

impl Default for PixelRatio {
    fn default() -> Self {
        Self::SQUARE
    }
}

/// Preferred background presentation/export color.
///
/// `Transparent` and `Checker` are keywords; `Color` is stored as canonical
/// `#RRGGBB` / `#RRGGBBAA`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackgroundPreference {
    /// Transparent background.
    Transparent,
    /// Checkerboard (UI preview).
    #[default]
    Checker,
    /// Solid color.
    Color(Rgba8),
}

impl BackgroundPreference {
    /// Canonical string form: `transparent`, `checker` or a hex color.
    pub fn to_wire_string(self) -> String {
        match self {
            BackgroundPreference::Transparent => "transparent".to_string(),
            BackgroundPreference::Checker => "checker".to_string(),
            BackgroundPreference::Color(rgba) => rgba.to_hex(),
        }
    }

    /// Parses `transparent`, `checker`, or `#RRGGBB` / `#RRGGBBAA`.
    pub fn parse(input: &str) -> CoreResult<Self> {
        match input {
            "transparent" => Ok(BackgroundPreference::Transparent),
            "checker" => Ok(BackgroundPreference::Checker),
            other if other.starts_with('#') => Ok(BackgroundPreference::Color(Rgba8::parse_hex(other)?)),
            other => Err(
                CoreError::invalid_argument(format!("Unknown background preference: {other:?}"))
                    .with_details(JsonValue::object([
                        ("field", "backgroundColorPreference".into()),
                        ("value", other.into()),
                    ])),
            ),
        }
    }
}

/// Canvas geometry: width, height and pixel aspect ratio.
///
/// The preferred background lives in [`DocumentSettings::background_preference`]
/// (single source of truth, aligned with `DOCM.settings.backgroundColorPreference`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CanvasSpec {
    /// Canvas width in pixels.
    pub width: u32,
    /// Canvas height in pixels.
    pub height: u32,
    /// Pixel aspect ratio (defaults to 1:1).
    pub pixel_ratio: PixelRatio,
}

impl CanvasSpec {
    /// Creates a canvas with square pixels.
    pub const fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixel_ratio: PixelRatio::SQUARE,
        }
    }

    /// Sets the pixel ratio.
    pub const fn with_pixel_ratio(mut self, pixel_ratio: PixelRatio) -> Self {
        self.pixel_ratio = pixel_ratio;
        self
    }

    /// Number of pixels (`width * height`) as `u64`.
    pub const fn pixel_count(&self) -> u64 {
        self.width as u64 * self.height as u64
    }
}

/// Layer tree node kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LayerKind {
    /// Pixel layer that can own cels.
    Image,
    /// Group layer; may own child layers but never cels.
    Group,
    /// Reference image layer (excluded from export by default).
    Reference,
    /// Tilemap layer (reserved; may own cels in the model like image/reference).
    Tilemap,
}

impl LayerKind {
    /// Canonical wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            LayerKind::Image => "image",
            LayerKind::Group => "group",
            LayerKind::Reference => "reference",
            LayerKind::Tilemap => "tilemap",
        }
    }

    /// Parses a layer kind.
    pub fn parse(input: &str) -> CoreResult<Self> {
        match input {
            "image" => Ok(LayerKind::Image),
            "group" => Ok(LayerKind::Group),
            "reference" => Ok(LayerKind::Reference),
            "tilemap" => Ok(LayerKind::Tilemap),
            other => Err(
                CoreError::invalid_argument(format!("Unknown layer kind: {other:?}")).with_details(
                    JsonValue::object([("field", "kind".into()), ("value", other.into())]),
                ),
            ),
        }
    }

    /// Returns `true` for layers that may own cels (`image`, `reference`, `tilemap`).
    pub const fn can_have_cels(self) -> bool {
        !matches!(self, LayerKind::Group)
    }
}

impl fmt::Display for LayerKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Layer boolean flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayerFlags {
    /// Layer visibility.
    pub visible: bool,
    /// Layer edits and moves are forbidden while locked.
    pub locked: bool,
    /// Special opaque background layer (only lowest root image layer).
    pub background: bool,
    /// Prefer linked cels when duplicating.
    pub continuous: bool,
    /// UI group collapsed state.
    pub collapsed: bool,
}

impl Default for LayerFlags {
    fn default() -> Self {
        Self {
            visible: true,
            locked: false,
            background: false,
            continuous: false,
            collapsed: false,
        }
    }
}

/// One layer or group node in the layer tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// Layer identifier (`lyr_...`).
    pub id: LayerId,
    /// Parent group identifier; `None` for root children.
    pub parent_id: Option<LayerId>,
    /// Node kind.
    pub kind: LayerKind,
    /// Display name (may be empty).
    pub name: String,
    /// Position among siblings (`0` = lowest; normalized `0..n-1`).
    pub order: u32,
    /// Boolean flags.
    pub flags: LayerFlags,
    /// Layer opacity `0..=255`.
    pub opacity: u8,
    /// Blend mode.
    pub blend_mode: BlendMode,
    /// Clipping layer flag.
    pub clipping: bool,
    /// Optional JSON user data object.
    pub user_data: Option<JsonValue>,
}

impl Layer {
    /// Creates an image layer with default flags (`visible = true`, `opacity = 255`,
    /// `blend_mode = normal`, `clipping = false`, root parent).
    pub fn new(id: LayerId, kind: LayerKind, name: impl Into<String>, order: u32) -> Self {
        Self {
            id,
            parent_id: None,
            kind,
            name: name.into(),
            order,
            flags: LayerFlags::default(),
            opacity: 255,
            blend_mode: BlendMode::Normal,
            clipping: false,
            user_data: None,
        }
    }

    /// Returns `true` when the layer is a group.
    pub fn is_group(&self) -> bool {
        self.kind == LayerKind::Group
    }
}

/// Animation frame with a duration in milliseconds (`1..=65535`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Frame {
    /// Frame identifier (`frm_...`).
    pub id: FrameId,
    /// Duration in milliseconds; zero is invalid.
    pub duration_ms: u16,
}

impl Frame {
    /// Creates a frame.
    pub const fn new(id: FrameId, duration_ms: u16) -> Self {
        Self { id, duration_ms }
    }
}

/// Sparse cel key `(layerId, frameId)`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CelKey {
    /// Layer identifier.
    pub layer_id: LayerId,
    /// Frame identifier.
    pub frame_id: FrameId,
}

impl CelKey {
    /// Creates a cel key.
    pub fn new(layer_id: LayerId, frame_id: FrameId) -> Self {
        Self { layer_id, frame_id }
    }
}

/// Placement of immutable content on a `(layerId, frameId)` cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cel {
    /// Layer identifier (must reference a non-group layer).
    pub layer_id: LayerId,
    /// Frame identifier.
    pub frame_id: FrameId,
    /// Content identifier (`cnt_...`) in the content store.
    pub content_id: ContentId,
    /// Left placement coordinate (signed; may be outside the canvas).
    pub x: i32,
    /// Top placement coordinate (signed; may be outside the canvas).
    pub y: i32,
    /// Cel opacity `0..=255`.
    pub opacity: u8,
    /// Draw order offset within the layer (`0` for clipping layers).
    pub z_index: i32,
}

impl Cel {
    /// Creates a fully opaque cel at `(x, y)` with `z_index = 0`.
    pub fn new(layer_id: LayerId, frame_id: FrameId, content_id: ContentId, x: i32, y: i32) -> Self {
        Self {
            layer_id,
            frame_id,
            content_id,
            x,
            y,
            opacity: 255,
            z_index: 0,
        }
    }

    /// Key of this cel.
    pub fn key(&self) -> CelKey {
        CelKey::new(self.layer_id.clone(), self.frame_id.clone())
    }
}

/// Animation tag direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TagDirection {
    /// Play forward.
    Forward,
    /// Play backward.
    Reverse,
    /// Ping-pong (forward then backward).
    PingPong,
    /// Ping-pong starting with the reverse direction.
    PingPongReverse,
}

impl TagDirection {
    /// Canonical wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            TagDirection::Forward => "forward",
            TagDirection::Reverse => "reverse",
            TagDirection::PingPong => "ping_pong",
            TagDirection::PingPongReverse => "ping_pong_reverse",
        }
    }

    /// Parses a wire name.
    pub fn parse(input: &str) -> CoreResult<Self> {
        match input {
            "forward" => Ok(TagDirection::Forward),
            "reverse" => Ok(TagDirection::Reverse),
            "ping_pong" => Ok(TagDirection::PingPong),
            "ping_pong_reverse" => Ok(TagDirection::PingPongReverse),
            other => Err(
                CoreError::invalid_argument(format!("Unknown tag direction: {other:?}")).with_details(
                    JsonValue::object([("field", "direction".into()), ("value", other.into())]),
                ),
            ),
        }
    }
}

impl fmt::Display for TagDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Opaque RGB color in `#RRGGBB` form (used by frame tags).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RgbColor {
    /// Red channel.
    pub r: u8,
    /// Green channel.
    pub g: u8,
    /// Blue channel.
    pub b: u8,
}

impl RgbColor {
    /// Creates an RGB color.
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Parses strictly `#RRGGBB` (six hex digits, `#RGB` and alpha are rejected).
    pub fn parse(input: &str) -> CoreResult<Self> {
        let invalid = |reason: &str| {
            CoreError::invalid_argument(format!("Invalid RGB color {input:?}: {reason}"))
                .with_details(JsonValue::object([("value", input.into())]))
        };
        let Some(hex) = input.strip_prefix('#') else {
            return Err(invalid("expected '#' prefix"));
        };
        let bytes = hex.as_bytes();
        if bytes.len() != 6 {
            return Err(invalid("expected exactly 6 hex digits (#RRGGBB)"));
        }
        let nibble = |b: u8| -> Option<u8> {
            match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                b'A'..=b'F' => Some(b - b'A' + 10),
                _ => None,
            }
        };
        let mut values = [0u8; 3];
        for (index, channel) in values.iter_mut().enumerate() {
            let hi = nibble(bytes[index * 2]).ok_or_else(|| invalid("non-hex digit"))?;
            let lo = nibble(bytes[index * 2 + 1]).ok_or_else(|| invalid("non-hex digit"))?;
            *channel = (hi << 4) | lo;
        }
        Ok(Self {
            r: values[0],
            g: values[1],
            b: values[2],
        })
    }

    /// Canonical uppercase `#RRGGBB`.
    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

impl Default for RgbColor {
    fn default() -> Self {
        Self::new(0, 0, 0)
    }
}

impl fmt::Display for RgbColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl FromStr for RgbColor {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl ToJson for RgbColor {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.to_hex())
    }
}

/// Named animation range over inclusive frame identifiers.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameTag {
    /// Tag identifier (`tag_...`).
    pub id: TagId,
    /// Tag name (`1..=64` characters).
    pub name: String,
    /// First frame identifier (inclusive).
    pub start_frame_id: FrameId,
    /// Last frame identifier (inclusive; must not precede start in playback order).
    pub end_frame_id: FrameId,
    /// Playback direction.
    pub direction: TagDirection,
    /// Repeat count: `0` means infinite during playback; `1..=65535` loop count.
    pub repeat: u16,
    /// Opaque RGB label color (`#RRGGBB`).
    pub color: RgbColor,
    /// Optional JSON user data object.
    pub user_data: Option<JsonValue>,
}

impl FrameTag {
    /// Creates a forward tag with `repeat = 0` and black label color.
    pub fn new(id: TagId, name: impl Into<String>, start_frame_id: FrameId, end_frame_id: FrameId) -> Self {
        Self {
            id,
            name: name.into(),
            start_frame_id,
            end_frame_id,
            direction: TagDirection::Forward,
            repeat: 0,
            color: RgbColor::default(),
            user_data: None,
        }
    }
}

/// Canvas-coordinate selection mask.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    /// Flat bitset in canvas coordinates; empty means no selection.
    pub mask: BitMask,
    /// Cached bounding box of set bits (`None` when the mask is empty).
    pub bounds: Option<Rect>,
    /// Revision of the selection mask (history/diagnostics; independent of document revision).
    pub mask_revision: u64,
}

impl Selection {
    /// Empty selection for a `width × height` canvas.
    pub fn empty(width: u32, height: u32) -> Self {
        Self {
            mask: BitMask::new(width, height),
            bounds: None,
            mask_revision: 0,
        }
    }

    /// Selection from an existing mask, computing its bounds.
    pub fn from_mask(mask: BitMask) -> Self {
        let bounds = mask.bounds();
        Self {
            mask,
            bounds,
            mask_revision: 0,
        }
    }

    /// Returns `true` when no pixel is selected.
    pub fn is_empty(&self) -> bool {
        self.mask.is_empty()
    }
}

/// Reserved asset container (slices/tilesets are imported/exported opaquely later).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Assets {
    /// Reserved slice descriptors.
    pub slices: Vec<JsonValue>,
    /// Reserved tileset descriptors.
    pub tilesets: Vec<JsonValue>,
}

impl Assets {
    /// Returns `true` when no reserved assets are stored.
    pub fn is_empty(&self) -> bool {
        self.slices.is_empty() && self.tilesets.is_empty()
    }
}

/// Grid specification (`width`/`height` > 0, signed origin).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GridSpec {
    /// Cell width in pixels (non-zero in valid documents).
    pub width: u16,
    /// Cell height in pixels (non-zero in valid documents).
    pub height: u16,
    /// Grid origin X in canvas coordinates.
    pub origin_x: i32,
    /// Grid origin Y in canvas coordinates.
    pub origin_y: i32,
}

impl Default for GridSpec {
    fn default() -> Self {
        Self {
            width: 8,
            height: 8,
            origin_x: 0,
            origin_y: 0,
        }
    }
}

impl GridSpec {
    /// Creates a grid specification.
    pub const fn new(width: u16, height: u16, origin_x: i32, origin_y: i32) -> Self {
        Self {
            width,
            height,
            origin_x,
            origin_y,
        }
    }
}

/// Document-level editor/export settings persisted with the document.
///
/// The grid is owned by [`Sprite::grid`] and serialized alongside these fields
/// under `DOCM.settings.grid`.
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentSettings {
    /// Whether UI/tools snap to the grid.
    pub snap_to_grid: bool,
    /// Preferred background presentation/export color.
    pub background_preference: BackgroundPreference,
    /// Optional JSON user data object.
    pub user_data: Option<JsonValue>,
}

impl Default for DocumentSettings {
    fn default() -> Self {
        Self {
            snap_to_grid: false,
            background_preference: BackgroundPreference::Checker,
            user_data: None,
        }
    }
}

/// Document metadata (no runtime/lease/saved-state fields).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocumentMetadata {
    /// Human-readable title (limit `Policy::limits.max_title_len`).
    pub title: Option<String>,
    /// ISO-8601 creation timestamp string.
    pub created_at: Option<String>,
    /// ISO-8601 modification timestamp string.
    pub modified_at: Option<String>,
    /// Application version string that authored the document.
    pub app_version: Option<String>,
    /// Application-specific JSON object.
    pub custom: Option<JsonValue>,
    /// Namespaced foreign/extension JSON object (reserved).
    pub extensions: Option<JsonValue>,
}

/// Graphical part of a document: canvas, layer tree, frames, cels, tags, palettes, grid.
#[derive(Clone, Debug, PartialEq)]
pub struct Sprite {
    /// Canvas geometry.
    pub canvas: CanvasSpec,
    /// Document color mode.
    pub color_mode: ColorMode,
    /// Color-space tag.
    pub color_space: ColorSpace,
    /// Flat layer list forming a tree via `parent_id` and `order`.
    pub layers: Vec<Layer>,
    /// Ordered frames (minimum one in a valid document).
    pub frames: Vec<Frame>,
    /// Sparse cel placements (unique `(layer_id, frame_id)` in a valid document).
    pub cels: Vec<Cel>,
    /// Animation tags.
    pub tags: Vec<FrameTag>,
    /// Palettes and optional active palette hint.
    pub palette_set: PaletteSet,
    /// Reserved assets (slices/tilesets).
    pub assets: Assets,
    /// Grid specification.
    pub grid: GridSpec,
}

impl Sprite {
    /// Creates a minimal sprite with a canvas and color mode, no layers/frames.
    ///
    /// The result is intentionally incomplete until layers/frames/contents are
    /// added by the caller (or a future document builder); call
    /// [`Sprite::validate`] before publishing.
    pub fn new(canvas: CanvasSpec, color_mode: ColorMode) -> Self {
        Self {
            canvas,
            color_mode,
            color_space: ColorSpace::default(),
            layers: Vec::new(),
            frames: Vec::new(),
            cels: Vec::new(),
            tags: Vec::new(),
            palette_set: PaletteSet::new(),
            assets: Assets::default(),
            grid: GridSpec::default(),
        }
    }

    /// Pixel format required for every cel content in this sprite.
    pub const fn pixel_format(&self) -> PixelFormat {
        self.color_mode.pixel_format()
    }

    /// Validates sprite invariants against the content store and policy.
    pub fn validate(&self, contents: &ContentStore, policy: &Policy) -> CoreResult<()> {
        validate::validate_sprite(self, contents, policy)
    }

    /// Returns the index of a frame in playback order.
    pub fn frame_index(&self, frame_id: &FrameId) -> Option<usize> {
        self.frames.iter().position(|frame| &frame.id == frame_id)
    }

    /// Returns a layer by identifier.
    pub fn layer(&self, layer_id: &LayerId) -> Option<&Layer> {
        self.layers.iter().find(|layer| &layer.id == layer_id)
    }

    /// Returns a cel by `(layer, frame)`.
    pub fn cel(&self, layer_id: &LayerId, frame_id: &FrameId) -> Option<&Cel> {
        self.cels
            .iter()
            .find(|cel| &cel.layer_id == layer_id && &cel.frame_id == frame_id)
    }

    /// Returns the active palette for a frame, if any.
    pub fn active_palette(&self, frame_id: &FrameId) -> Option<&crate::color::Palette> {
        let frame_ids: Vec<FrameId> = self.frames.iter().map(|frame| frame.id.clone()).collect();
        self.palette_set.active_palette(&frame_ids, frame_id)
    }

    /// Returns the palette identifier active at a frame.
    pub fn active_palette_id(&self, frame_id: &FrameId) -> Option<&PaletteId> {
        self.active_palette(frame_id).map(|palette| &palette.id)
    }
}

/// Top-level document aggregate: metadata/settings/selection plus [`Sprite`]
/// and runtime content storage.
#[derive(Clone, Debug)]
pub struct Document {
    /// Document identifier (`doc_...`).
    pub id: DocumentId,
    /// Committed revision (`>= 1`).
    pub revision: u64,
    /// Graphical data.
    pub sprite: Sprite,
    /// Ephemeral selection mask in canvas coordinates.
    pub selection: Selection,
    /// Persisted document settings.
    pub settings: DocumentSettings,
    /// Persisted document metadata.
    pub metadata: DocumentMetadata,
    /// Runtime immutable content store.
    pub contents: ContentStore,
    /// Runtime tile arena shared by content buffers.
    pub tile_arena: Arc<TileArena>,
}

impl Document {
    /// Creates a revision-1 document with an empty selection and default
    /// settings/metadata. The caller is expected to validate before publishing.
    pub fn new(id: DocumentId, sprite: Sprite, contents: ContentStore, tile_arena: Arc<TileArena>) -> Self {
        let selection = Selection::empty(sprite.canvas.width, sprite.canvas.height);
        Self {
            id,
            revision: 1,
            sprite,
            selection,
            settings: DocumentSettings::default(),
            metadata: DocumentMetadata::default(),
            contents,
            tile_arena,
        }
    }

    /// Validates all document invariants against `policy`.
    pub fn validate(&self, policy: &Policy) -> CoreResult<()> {
        validate::validate_document(self, policy)
    }

    /// Builds the canonical P1 intermediate representation (descriptors only).
    pub fn to_ir(&self) -> ModelIr {
        ModelIr::from_document(self)
    }
}

impl PartialEq for Document {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.revision == other.revision
            && self.sprite == other.sprite
            && self.selection == other.selection
            && self.settings == other.settings
            && self.metadata == other.metadata
            && self.contents == other.contents
    }
}
