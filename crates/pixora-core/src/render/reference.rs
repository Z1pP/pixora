//! Independent per-pixel reference compositor used by property tests.
//!
//! It deliberately avoids tile buffers, plan building and caches: every output
//! pixel is evaluated by recursively compositing the layer tree at that pixel.
//! It implements the same semantics as the tile compositor (isolated groups,
//! clip groups, zIndex ordering, palette lookup, background and onion skin).

use crate::color::{composite_pixel, mul8, onion_tint, BlendMode, Palette, PixelValue, Rgba8};
use crate::model::{Cel, Document, Layer, LayerKind};
use crate::render::compositor::{compute_onion_ghosts, resolve_palette};
use crate::render::request::{
    OnionSkinOptions, OnionSkinPosition, OnionSkinType, RenderBackground, RenderRequest,
};
use crate::render::surface::Surface;
use crate::util::{CoreError, CoreResult, ErrorCode, FrameId, LayerId};

#[derive(Clone, Debug)]
enum RefItem {
    Layer {
        layer: RefLayer,
        z_index: i32,
        base_order: u32,
        tie_id: String,
    },
    ClipGroup {
        base: RefLayer,
        clips: Vec<RefLayer>,
        z_index: i32,
        base_order: u32,
        tie_id: String,
    },
    Group {
        layer: Layer,
        items: Vec<RefItem>,
        base_order: u32,
        tie_id: String,
    },
}

#[derive(Clone, Debug)]
struct RefLayer {
    layer: Layer,
    cel: Option<Cel>,
}

impl RefLayer {
    fn effective_opacity(&self) -> u8 {
        self.cel
            .as_ref()
            .map_or(0, |cel| mul8(cel.opacity, self.layer.opacity))
    }
}

fn sorted_children<'a>(document: &'a Document, parent: Option<&LayerId>) -> Vec<&'a Layer> {
    let mut children: Vec<&Layer> = document
        .sprite
        .layers
        .iter()
        .filter(|layer| layer.parent_id.as_ref() == parent)
        .collect();
    children.sort_by(|a, b| (a.order, a.id.as_str()).cmp(&(b.order, b.id.as_str())));
    children
}

fn frame_cel(document: &Document, layer_id: &LayerId, frame_id: &FrameId) -> Option<Cel> {
    document
        .sprite
        .cels
        .iter()
        .find(|cel| &cel.layer_id == layer_id && &cel.frame_id == frame_id)
        .cloned()
}

fn build_ref_items(
    document: &Document,
    frame_id: &FrameId,
    parent: Option<&LayerId>,
    is_root: bool,
) -> (Option<RefLayer>, Vec<RefItem>) {
    let children = sorted_children(document, parent);
    let background_index = if is_root {
        children
            .iter()
            .position(|layer| layer.flags.background && layer.kind != LayerKind::Group)
    } else {
        None
    };
    let background = background_index.map(|index| RefLayer {
        layer: children[index].clone(),
        cel: frame_cel(document, &children[index].id, frame_id),
    });
    let mut raw: Vec<RefItem> = Vec::new();
    let mut base_pos: Option<usize> = None;
    for (index, child) in children.iter().enumerate() {
        if Some(index) == background_index {
            continue;
        }
        let base_order = index as u32;
        if child.kind == LayerKind::Group {
            let (_, items) = build_ref_items(document, frame_id, Some(&child.id), false);
            raw.push(RefItem::Group {
                layer: (*child).clone(),
                items,
                base_order,
                tie_id: child.id.as_str().to_string(),
            });
            base_pos = None;
            continue;
        }
        let layer = RefLayer {
            layer: (*child).clone(),
            cel: frame_cel(document, &child.id, frame_id),
        };
        if child.clipping {
            if let Some(pos) = base_pos {
                match raw.get_mut(pos) {
                    Some(RefItem::Layer {
                        layer: base_layer,
                        z_index,
                        base_order,
                        tie_id,
                    }) => {
                        let base = base_layer.clone();
                        let z = *z_index;
                        let order = *base_order;
                        let tie = tie_id.clone();
                        raw[pos] = RefItem::ClipGroup {
                            base,
                            clips: vec![layer],
                            z_index: z,
                            base_order: order,
                            tie_id: tie,
                        };
                        continue;
                    }
                    Some(RefItem::ClipGroup { clips, .. }) => {
                        clips.push(layer);
                        continue;
                    }
                    _ => {}
                }
            }
            let z_index = layer.cel.as_ref().map_or(0, |cel| cel.z_index);
            raw.push(RefItem::Layer {
                layer,
                z_index,
                base_order,
                tie_id: child.id.as_str().to_string(),
            });
            base_pos = None;
            continue;
        }
        let z_index = layer.cel.as_ref().map_or(0, |cel| cel.z_index);
        raw.push(RefItem::Layer {
            layer,
            z_index,
            base_order,
            tie_id: child.id.as_str().to_string(),
        });
        if !child.flags.background {
            base_pos = Some(raw.len() - 1);
        } else {
            base_pos = None;
        }
    }
    let mut items: Vec<RefItem> = raw;
    items.sort_by_key(ref_sort_key);
    (background, items)
}

fn ref_sort_key(item: &RefItem) -> (i64, i32, String) {
    let (base_order, z_index, tie_id) = match item {
        RefItem::Layer {
            z_index,
            base_order,
            tie_id,
            ..
        }
        | RefItem::ClipGroup {
            z_index,
            base_order,
            tie_id,
            ..
        } => (*base_order, *z_index, tie_id.clone()),
        RefItem::Group {
            base_order, tie_id, ..
        } => (*base_order, 0, tie_id.clone()),
    };
    (i64::from(base_order) + i64::from(z_index), z_index, tie_id)
}

// Layer items need their sibling base_order for zIndex ordering; we store it by
// rebuilding plan items with an internal wrapper. To keep the reference simple
// and deterministic, the builder below replaces plain Layer items with an
// order-aware variant by using the fact that RefItem::Layer base_order is only
// needed before sorting; we encode it in a side lookup instead.

struct RefContext<'a> {
    document: &'a Document,
    frame_id: &'a FrameId,
    palette: Option<&'a Palette>,
    include_reference_layers: bool,
}

impl<'a> RefContext<'a> {
    fn new(
        document: &'a Document,
        frame_id: &'a FrameId,
        include_reference_layers: bool,
    ) -> CoreResult<Self> {
        Ok(Self {
            document,
            frame_id,
            palette: resolve_palette(document, frame_id)?,
            include_reference_layers,
        })
    }

    fn layer_included(&self, layer: &Layer) -> bool {
        layer.kind != LayerKind::Reference || self.include_reference_layers
    }

    fn sample_layer_raw(&self, layer: &RefLayer, x: i64, y: i64) -> CoreResult<Rgba8> {
        let Some(cel) = &layer.cel else {
            return Ok(Rgba8::TRANSPARENT);
        };
        if !layer.layer.flags.visible || !self.layer_included(&layer.layer) {
            return Ok(Rgba8::TRANSPARENT);
        }
        let content = self.document.contents.get(&cel.content_id).ok_or_else(|| {
            CoreError::new(
                ErrorCode::NotFound,
                format!("Cel content {} is missing", cel.content_id),
            )
        })?;
        if content.format() != self.document.sprite.color_mode.pixel_format() {
            return Err(CoreError::new(
                ErrorCode::UnsupportedColorMode,
                "Cel content format does not match document color mode",
            ));
        }
        let cw = i64::from(content.width());
        let ch = i64::from(content.height());
        let lx = x - i64::from(cel.x);
        let ly = y - i64::from(cel.y);
        if lx < 0 || ly < 0 || lx >= cw || ly >= ch {
            return Ok(Rgba8::TRANSPARENT);
        }
        let value: PixelValue =
            content
                .buffer()
                .get_pixel(lx as u32, ly as u32)
                .unwrap_or(PixelValue::empty(
                    content.format(),
                    content.buffer().empty_value(),
                ));
        Ok(value.to_rgba(self.palette))
    }

    fn composite_layer_direct(&self, context: Rgba8, layer: &RefLayer, x: i64, y: i64) -> CoreResult<Rgba8> {
        if !layer.layer.flags.visible || !self.layer_included(&layer.layer) {
            return Ok(context);
        }
        let opacity = layer.effective_opacity();
        if opacity == 0 {
            return Ok(context);
        }
        let source = self.sample_layer_raw(layer, x, y)?;
        if source.a == 0 {
            return Ok(context);
        }
        Ok(composite_pixel(layer.layer.blend_mode, context, source, opacity))
    }

    fn composite_clip_group(
        &self,
        context: Rgba8,
        base: &RefLayer,
        clips: &[RefLayer],
        x: i64,
        y: i64,
    ) -> CoreResult<Rgba8> {
        if !base.layer.flags.visible || !self.layer_included(&base.layer) {
            return Ok(context);
        }
        let base_opacity = base.effective_opacity();
        if base_opacity == 0 || base.cel.is_none() {
            return Ok(context);
        }
        let base_raw = self.sample_layer_raw(base, x, y)?;
        let mut group_color = base_raw; // base drawn over transparent
        let base_mask = base_raw.a;
        for clip in clips {
            if !clip.layer.flags.visible || !self.layer_included(&clip.layer) {
                continue;
            }
            let opacity = clip.effective_opacity();
            if opacity == 0 || clip.cel.is_none() {
                continue;
            }
            let source = self.sample_layer_raw(clip, x, y)?;
            if source.a == 0 {
                continue;
            }
            let effective_alpha = mul8(source.a, opacity);
            if effective_alpha == 0 || base_mask == 0 {
                continue;
            }
            let masked = Rgba8::new(source.r, source.g, source.b, effective_alpha);
            group_color = composite_pixel(clip.layer.blend_mode, group_color, masked, base_mask);
        }
        if group_color.a == 0 {
            return Ok(context);
        }
        Ok(composite_pixel(
            base.layer.blend_mode,
            context,
            group_color,
            base_opacity,
        ))
    }

    fn composite_items(&self, context: Rgba8, items: &[RefItem], x: i64, y: i64) -> CoreResult<Rgba8> {
        let mut ctx = context;
        for item in items {
            match item {
                RefItem::Layer { layer, .. } => {
                    ctx = self.composite_layer_direct(ctx, layer, x, y)?;
                }
                RefItem::ClipGroup { base, clips, .. } => {
                    ctx = self.composite_clip_group(ctx, base, clips, x, y)?;
                }
                RefItem::Group { layer, items, .. } => {
                    if !layer.flags.visible || layer.opacity == 0 {
                        continue;
                    }
                    let mut group_ctx = Rgba8::TRANSPARENT;
                    group_ctx = self.composite_items(group_ctx, items, x, y)?;
                    if group_ctx.a == 0 {
                        continue;
                    }
                    ctx = composite_pixel(layer.blend_mode, ctx, group_ctx, layer.opacity);
                }
            }
        }
        Ok(ctx)
    }

    fn composite_scene(
        &self,
        context: Rgba8,
        background: Option<&RefLayer>,
        items: &[RefItem],
        x: i64,
        y: i64,
    ) -> CoreResult<Rgba8> {
        let mut ctx = context;
        if let Some(background) = background {
            ctx = self.composite_layer_direct(ctx, background, x, y)?;
        }
        self.composite_items(ctx, items, x, y)
    }

    fn composite_scope_layer(&self, context: Rgba8, layer_id: &LayerId, x: i64, y: i64) -> CoreResult<Rgba8> {
        let Some(layer) = self.document.sprite.layer(layer_id) else {
            return Ok(context);
        };
        if layer.kind == LayerKind::Group || !layer.flags.visible || !self.layer_included(layer) {
            return Ok(context);
        }
        let Some(cel) = self.document.sprite.cel(layer_id, self.frame_id).cloned() else {
            return Ok(context);
        };
        let ref_layer = RefLayer {
            layer: layer.clone(),
            cel: Some(cel),
        };
        let opacity = ref_layer.effective_opacity();
        if opacity == 0 {
            return Ok(context);
        }
        let source = self.sample_layer_raw(&ref_layer, x, y)?;
        if source.a == 0 {
            return Ok(context);
        }
        Ok(composite_pixel(BlendMode::Normal, context, source, opacity))
    }
}

fn background_pixel(background: RenderBackground, x: u32, y: u32) -> Rgba8 {
    match background {
        RenderBackground::Transparent => Rgba8::TRANSPARENT,
        RenderBackground::Color(color) => color,
        RenderBackground::Checker => {
            if ((x / 8) + (y / 8)).is_multiple_of(2) {
                Rgba8::new(255, 255, 255, 255)
            } else {
                Rgba8::new(204, 204, 204, 255)
            }
        }
    }
}

fn ghost_pixel(
    document: &Document,
    ghost: &super::compositor::OnionGhost,
    options: &OnionSkinOptions,
    include_reference_layers: bool,
    x: i64,
    y: i64,
) -> CoreResult<Rgba8> {
    let frame_id = document.sprite.frames[ghost.frame_index].id.clone();
    let ctx = RefContext::new(document, &frame_id, include_reference_layers)?;
    let mut pixel = Rgba8::TRANSPARENT;
    if options.current_layer_only || options.scope_layer_id.is_some() {
        let layer_id = options.scope_layer_id.as_ref().ok_or_else(|| {
            CoreError::invalid_argument("Onion skin current_layer_only requires scope_layer_id")
        })?;
        pixel = ctx.composite_scope_layer(pixel, layer_id, x, y)?;
    } else {
        let (background, items) = build_ref_items(document, &frame_id, None, true);
        pixel = ctx.composite_scene(pixel, background.as_ref(), &items, x, y)?;
    }
    if pixel.a == 0 {
        return Ok(pixel);
    }
    if options.kind == OnionSkinType::RedBlueTint {
        pixel = onion_tint(pixel, ghost.is_previous);
    }
    Ok(pixel)
}

/// Independent per-pixel reference renderer.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReferenceCompositor;

impl ReferenceCompositor {
    /// Renders `request` using the per-pixel reference implementation.
    pub fn render(document: &Document, request: &RenderRequest) -> CoreResult<Surface> {
        if document.sprite.frame_index(&request.frame_id).is_none() {
            return Err(CoreError::new(
                ErrorCode::FrameNotFound,
                format!("Frame {} does not exist", request.frame_id),
            ));
        }
        request.validate_onion(u32::MAX)?;
        let region = super::compositor::resolve_region(document, request.region)?;
        let width = u32::try_from(region.width()).unwrap_or(0);
        let height = u32::try_from(region.height()).unwrap_or(0);
        let (background_layer, items) = build_ref_items(document, &request.frame_id, None, true);
        let main_ctx = RefContext::new(document, &request.frame_id, request.include_reference_layers)?;
        let mut pixels = Vec::with_capacity(width as usize * height as usize);
        let onion = request.onion_skin.as_ref().filter(|options| options.enabled);
        let ghosts = onion
            .map(|options| compute_onion_ghosts(document, &request.frame_id, options))
            .unwrap_or_default();
        for local_y in 0..height {
            for local_x in 0..width {
                let x = region.x0 + i64::from(local_x);
                let y = region.y0 + i64::from(local_y);
                let mut pixel = background_pixel(request.background, x as u32, y as u32);
                if let Some(options) = onion {
                    if options.position == OnionSkinPosition::Behind {
                        for ghost in &ghosts {
                            let g = ghost_pixel(
                                document,
                                ghost,
                                options,
                                request.include_reference_layers,
                                x,
                                y,
                            )?;
                            if g.a != 0 && ghost.opacity != 0 {
                                pixel = composite_pixel(BlendMode::Normal, pixel, g, ghost.opacity);
                            }
                        }
                    }
                }
                pixel = main_ctx.composite_scene(pixel, background_layer.as_ref(), &items, x, y)?;
                if let Some(options) = onion {
                    if options.position == OnionSkinPosition::InFront {
                        for ghost in &ghosts {
                            let g = ghost_pixel(
                                document,
                                ghost,
                                options,
                                request.include_reference_layers,
                                x,
                                y,
                            )?;
                            if g.a != 0 && ghost.opacity != 0 {
                                pixel = composite_pixel(BlendMode::Normal, pixel, g, ghost.opacity);
                            }
                        }
                    }
                }
                pixels.push(pixel);
            }
        }
        Surface::from_pixels(width, height, &pixels)
    }
}
