//! Render request, background and onion-skin options.

use crate::color::Rgba8;
use crate::geometry::Rect;
use crate::util::{CoreError, CoreResult, ErrorCode, FrameId, LayerId, TagId};

/// Background fill used for preview/screen renders.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RenderBackground {
    /// Transparent background (default for export/compositing).
    #[default]
    Transparent,
    /// Deterministic checkerboard (8×8 px cells, white / #CCCCCC).
    Checker,
    /// Solid RGBA color (straight alpha).
    Color(Rgba8),
}

/// Onion-skin ghost blend type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnionSkinType {
    /// Ghost rendered with its normal colors at reduced opacity.
    Merge,
    /// Previous frames tinted red, next frames tinted blue.
    RedBlueTint,
}

/// Where onion-skin ghosts are placed relative to the main scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnionSkinPosition {
    /// Between background and main scene.
    Behind,
    /// Above the main scene.
    InFront,
}

/// Onion-skin preview options (never part of the document or scene cache).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnionSkinOptions {
    /// Enables ghost rendering.
    pub enabled: bool,
    /// Ghost blend/tint type.
    pub kind: OnionSkinType,
    /// Ghost placement.
    pub position: OnionSkinPosition,
    /// Number of previous frames.
    pub prev_frames: u8,
    /// Number of next frames.
    pub next_frames: u8,
    /// Opacity of the nearest ghost.
    pub opacity_base: u8,
    /// Opacity decrement per additional frame.
    pub opacity_step: u8,
    /// Loop inside the active/scope tag when present.
    pub loop_tag: bool,
    /// Render only `scope_layer_id` instead of the whole scene.
    pub current_layer_only: bool,
    /// Optional tag defining the loop range.
    pub scope_tag_id: Option<TagId>,
    /// Optional layer rendered when `current_layer_only` is true (or to isolate one layer).
    pub scope_layer_id: Option<LayerId>,
}

impl Default for OnionSkinOptions {
    fn default() -> Self {
        Self {
            enabled: false,
            kind: OnionSkinType::Merge,
            position: OnionSkinPosition::Behind,
            prev_frames: 1,
            next_frames: 1,
            opacity_base: 68,
            opacity_step: 28,
            loop_tag: true,
            current_layer_only: false,
            scope_tag_id: None,
            scope_layer_id: None,
        }
    }
}

impl OnionSkinOptions {
    /// Enabled options with defaults.
    pub fn enabled() -> Self {
        Self {
            enabled: true,
            ..Self::default()
        }
    }

    /// Sets previous/next ghost counts.
    pub fn with_frames(mut self, prev: u8, next: u8) -> Self {
        self.prev_frames = prev;
        self.next_frames = next;
        self
    }

    /// Selects tint type.
    pub fn with_kind(mut self, kind: OnionSkinType) -> Self {
        self.kind = kind;
        self
    }

    /// Selects position.
    pub fn with_position(mut self, position: OnionSkinPosition) -> Self {
        self.position = position;
        self
    }

    /// Sets opacity base/step.
    pub fn with_opacity(mut self, base: u8, step: u8) -> Self {
        self.opacity_base = base;
        self.opacity_step = step;
        self
    }

    /// Restricts ghosts to one layer (`scope_layer_id` must also be set).
    pub fn with_scope_layer(mut self, layer_id: LayerId) -> Self {
        self.current_layer_only = true;
        self.scope_layer_id = Some(layer_id);
        self
    }
}

/// Request for rendering a frame or a region of a document snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderRequest {
    /// Frame to render.
    pub frame_id: FrameId,
    /// Canvas-space region; `None` renders the whole canvas.
    pub region: Option<Rect>,
    /// Background fill (default transparent).
    pub background: RenderBackground,
    /// Include `reference` layers in the composite (default false).
    pub include_reference_layers: bool,
    /// Allow the pass-through optimization for eligible groups.
    pub allow_pass_through: bool,
    /// Optional onion-skin preview options (never cached in scene cache).
    pub onion_skin: Option<OnionSkinOptions>,
}

impl RenderRequest {
    /// Full-frame transparent render request.
    pub fn scene(frame_id: FrameId) -> Self {
        Self {
            frame_id,
            region: None,
            background: RenderBackground::Transparent,
            include_reference_layers: false,
            allow_pass_through: true,
            onion_skin: None,
        }
    }

    /// Sets a canvas-space region.
    pub fn with_region(mut self, region: Rect) -> Self {
        self.region = Some(region);
        self
    }

    /// Sets the background fill.
    pub fn with_background(mut self, background: RenderBackground) -> Self {
        self.background = background;
        self
    }

    /// Includes/excludes reference layers.
    pub fn with_reference_layers(mut self, include: bool) -> Self {
        self.include_reference_layers = include;
        self
    }

    /// Enables/disables pass-through group optimization.
    pub fn with_allow_pass_through(mut self, allow: bool) -> Self {
        self.allow_pass_through = allow;
        self
    }

    /// Sets onion-skin options.
    pub fn with_onion_skin(mut self, options: OnionSkinOptions) -> Self {
        self.onion_skin = Some(options);
        self
    }

    /// Returns `true` if onion-skin ghosts are requested.
    pub fn has_onion_skin(&self) -> bool {
        self.onion_skin.as_ref().is_some_and(|options| options.enabled)
    }

    /// Validates onion-skin options against policy limits and syntax.
    pub fn validate_onion(&self, max_ghosts: u32) -> CoreResult<()> {
        let Some(options) = &self.onion_skin else {
            return Ok(());
        };
        if !options.enabled {
            return Ok(());
        }
        if options.current_layer_only && options.scope_layer_id.is_none() {
            return Err(CoreError::invalid_argument(
                "Onion skin current_layer_only requires scope_layer_id",
            ));
        }
        let total = u32::from(options.prev_frames) + u32::from(options.next_frames);
        if total > max_ghosts {
            return Err(CoreError::new(
                ErrorCode::LimitExceeded,
                format!("Onion skin requested {total} ghost frames, limit is {max_ghosts}"),
            ));
        }
        Ok(())
    }
}
