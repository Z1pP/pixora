//! CPU reference compositor (tile-based, deterministic) with groups, clipping,
//! blend modes, palette lookup, background fill and basic onion skin.

use crate::color::{composite_pixel, mul8, onion_tint, BlendMode, ColorMode, Palette, PixelValue, Rgba8};
use crate::geometry::IntRect;
use crate::model::{Cel, Document, Layer, LayerKind};
use crate::pixel::{CelContent, TileGeometry};
use crate::render::plan::{PlanClipGroup, PlanGroup, PlanItem, PlanItemKind, PlanLayer, RenderPlan};
use crate::render::request::{
    OnionSkinOptions, OnionSkinPosition, OnionSkinType, RenderBackground, RenderRequest,
};
use crate::render::surface::Surface;
use crate::util::{CoreError, CoreResult, ErrorCode, FrameId, JsonValue, LayerId};

pub(crate) struct Canvas {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<Rgba8>,
}

impl Canvas {
    pub(crate) fn new(width: u32, height: u32, fill: Rgba8) -> Self {
        let len = usize::try_from(u64::from(width) * u64::from(height)).unwrap_or(0);
        Self {
            width,
            height,
            pixels: vec![fill; len],
        }
    }

    pub(crate) fn transparent(width: u32, height: u32) -> Self {
        Self::new(width, height, Rgba8::TRANSPARENT)
    }

    pub(crate) fn to_surface(&self) -> CoreResult<Surface> {
        Surface::from_pixels(self.width, self.height, &self.pixels)
    }
}

pub(crate) fn overlay_canvas(destination: &mut Canvas, source: &Canvas, opacity: u8, blend: BlendMode) {
    if opacity == 0 {
        return;
    }
    for (dst, src) in destination.pixels.iter_mut().zip(&source.pixels) {
        if src.a == 0 {
            continue;
        }
        *dst = composite_pixel(blend, *dst, *src, opacity);
    }
}

pub(crate) fn resolve_palette<'a>(
    document: &'a Document,
    frame_id: &FrameId,
) -> CoreResult<Option<&'a Palette>> {
    if document.sprite.color_mode == ColorMode::Indexed {
        let palette = document.sprite.active_palette(frame_id).ok_or_else(|| {
            CoreError::new(
                ErrorCode::InvalidPalette,
                format!("No active palette for indexed frame {frame_id}"),
            )
        })?;
        Ok(Some(palette))
    } else {
        Ok(None)
    }
}

struct SceneRenderer<'a> {
    document: &'a Document,
    frame_id: &'a FrameId,
    palette: Option<&'a Palette>,
    include_reference_layers: bool,
    allow_pass_through: bool,
}

impl<'a> SceneRenderer<'a> {
    fn new(
        document: &'a Document,
        frame_id: &'a FrameId,
        include_reference_layers: bool,
        allow_pass_through: bool,
    ) -> CoreResult<Self> {
        let palette = resolve_palette(document, frame_id)?;
        Ok(Self {
            document,
            frame_id,
            palette,
            include_reference_layers,
            allow_pass_through,
        })
    }

    fn layer_included(&self, layer: &Layer) -> bool {
        layer.kind != LayerKind::Reference || self.include_reference_layers
    }

    fn content_for_cel(&self, cel: &Cel) -> CoreResult<&'a CelContent> {
        let content = self.document.contents.get(&cel.content_id).ok_or_else(|| {
            CoreError::new(
                ErrorCode::NotFound,
                format!("Cel content {} is missing", cel.content_id),
            )
        })?;
        if content.format() != self.document.sprite.color_mode.pixel_format() {
            return Err(CoreError::new(
                ErrorCode::UnsupportedColorMode,
                format!(
                    "Content {} format {} does not match document color mode {}",
                    content.id(),
                    content.format().as_str(),
                    self.document.sprite.color_mode.as_str()
                ),
            ));
        }
        Ok(content.as_ref())
    }

    fn resolve_pixel(&self, value: PixelValue) -> Rgba8 {
        value.to_rgba(self.palette)
    }

    fn draw_plan_layer(
        &self,
        plan_layer: &PlanLayer,
        tile_rect: IntRect,
        destination: &mut Canvas,
        blend: BlendMode,
        opacity: u8,
        mask: Option<&[u8]>,
    ) -> CoreResult<()> {
        let Some(cel) = &plan_layer.cel else {
            return Ok(());
        };
        let content = self.content_for_cel(cel)?;
        let cw = i64::from(content.width());
        let ch = i64::from(content.height());
        let cel_x = i64::from(cel.x);
        let cel_y = i64::from(cel.y);
        let x0 = tile_rect.x0.max(cel_x);
        let y0 = tile_rect.y0.max(cel_y);
        let x1 = tile_rect.x1.min(cel_x + cw);
        let y1 = tile_rect.y1.min(cel_y + ch);
        if x0 >= x1 || y0 >= y1 {
            return Ok(());
        }
        let buffer = content.buffer();
        for canvas_y in y0..y1 {
            let ly = (canvas_y - cel_y) as u32;
            let tile_y = (canvas_y - tile_rect.y0) as u32;
            for canvas_x in x0..x1 {
                let lx = (canvas_x - cel_x) as u32;
                let Some(value) = buffer.get_pixel(lx, ly) else {
                    continue;
                };
                let source = self.resolve_pixel(value);
                if source.a == 0 {
                    continue;
                }
                let tile_x = (canvas_x - tile_rect.x0) as u32;
                let index = (tile_y as usize) * (destination.width as usize) + tile_x as usize;
                if let Some(mask) = mask {
                    let Some(&mask_alpha) = mask.get(index) else {
                        continue;
                    };
                    if mask_alpha == 0 || opacity == 0 {
                        continue;
                    }
                    let effective_alpha = mul8(source.a, opacity);
                    if effective_alpha == 0 {
                        continue;
                    }
                    let masked_source = Rgba8::new(source.r, source.g, source.b, effective_alpha);
                    destination.pixels[index] =
                        composite_pixel(blend, destination.pixels[index], masked_source, mask_alpha);
                } else {
                    if opacity == 0 {
                        continue;
                    }
                    destination.pixels[index] =
                        composite_pixel(blend, destination.pixels[index], source, opacity);
                }
            }
        }
        Ok(())
    }

    fn render_direct_layer(
        &self,
        plan_layer: &PlanLayer,
        tile_rect: IntRect,
        destination: &mut Canvas,
    ) -> CoreResult<()> {
        if !plan_layer.layer.flags.visible
            || !self.layer_included(&plan_layer.layer)
            || plan_layer.effective_opacity() == 0
        {
            return Ok(());
        }
        let opacity = plan_layer.effective_opacity();
        self.draw_plan_layer(
            plan_layer,
            tile_rect,
            destination,
            plan_layer.layer.blend_mode,
            opacity,
            None,
        )
    }

    fn render_clip_group(
        &self,
        group: &PlanClipGroup,
        tile_rect: IntRect,
        destination: &mut Canvas,
    ) -> CoreResult<()> {
        let base = &group.base;
        if !base.layer.flags.visible
            || !self.layer_included(&base.layer)
            || base.cel.is_none()
            || base.effective_opacity() == 0
        {
            return Ok(());
        }
        let base_opacity = base.effective_opacity();
        let mut buffer = Canvas::transparent(
            u32::try_from(tile_rect.width()).unwrap_or(0),
            u32::try_from(tile_rect.height()).unwrap_or(0),
        );
        // Render base raw (without base layer/cel opacity) to build the alpha mask.
        self.draw_plan_layer(base, tile_rect, &mut buffer, BlendMode::Normal, 255, None)?;
        let mask: Vec<u8> = buffer.pixels.iter().map(|pixel| pixel.a).collect();
        for clip in &group.clips {
            if !clip.layer.flags.visible
                || !self.layer_included(&clip.layer)
                || clip.cel.is_none()
                || clip.effective_opacity() == 0
            {
                continue;
            }
            self.draw_plan_layer(
                clip,
                tile_rect,
                &mut buffer,
                clip.layer.blend_mode,
                clip.effective_opacity(),
                Some(&mask),
            )?;
        }
        // Apply base layer/cel opacity and blend once for the whole clip group.
        overlay_canvas(destination, &buffer, base_opacity, base.layer.blend_mode);
        Ok(())
    }

    fn render_group(
        &self,
        group: &PlanGroup,
        tile_rect: IntRect,
        destination: &mut Canvas,
        force_isolated: bool,
    ) -> CoreResult<()> {
        if !group.layer.flags.visible || group.layer.opacity == 0 {
            return Ok(());
        }
        if !force_isolated && self.allow_pass_through && group.pass_through {
            return self.render_items(&group.items, tile_rect, destination, false);
        }
        let mut buffer = Canvas::transparent(
            u32::try_from(tile_rect.width()).unwrap_or(0),
            u32::try_from(tile_rect.height()).unwrap_or(0),
        );
        self.render_items(&group.items, tile_rect, &mut buffer, false)?;
        overlay_canvas(destination, &buffer, group.layer.opacity, group.layer.blend_mode);
        Ok(())
    }

    fn render_items(
        &self,
        items: &[PlanItem],
        tile_rect: IntRect,
        destination: &mut Canvas,
        force_isolated: bool,
    ) -> CoreResult<()> {
        for item in items {
            match &item.kind {
                PlanItemKind::Layer(layer) => {
                    self.render_direct_layer(layer, tile_rect, destination)?;
                }
                PlanItemKind::ClipGroup(group) => {
                    self.render_clip_group(group, tile_rect, destination)?;
                }
                PlanItemKind::Group(group) => {
                    self.render_group(group, tile_rect, destination, force_isolated)?;
                }
            }
        }
        Ok(())
    }

    fn render_scene_into(
        &self,
        plan: &RenderPlan,
        tile_rect: IntRect,
        destination: &mut Canvas,
    ) -> CoreResult<()> {
        if let Some(background) = &plan.background_layer {
            if background.layer.flags.visible && self.layer_included(&background.layer) {
                // Background layer is rendered first without clipping interactions.
                if let Some(cel) = &background.cel {
                    let opacity = mul8(cel.opacity, background.layer.opacity);
                    self.draw_plan_layer(
                        background,
                        tile_rect,
                        destination,
                        background.layer.blend_mode,
                        opacity,
                        None,
                    )?;
                }
            }
        }
        self.render_items(&plan.items, tile_rect, destination, false)
    }

    fn render_scope_layer_into(
        &self,
        layer_id: &LayerId,
        tile_rect: IntRect,
        destination: &mut Canvas,
    ) -> CoreResult<()> {
        let Some(layer) = self.document.sprite.layer(layer_id) else {
            return Ok(());
        };
        if layer.kind == LayerKind::Group || !layer.flags.visible || !self.layer_included(layer) {
            return Ok(());
        }
        let Some(cel) = self.document.sprite.cel(layer_id, self.frame_id).cloned() else {
            return Ok(());
        };
        let plan_layer = PlanLayer {
            layer: layer.clone(),
            cel: Some(cel),
            base_order: 0,
        };
        let opacity = plan_layer.effective_opacity();
        if opacity == 0 {
            return Ok(());
        }
        self.draw_plan_layer(
            &plan_layer,
            tile_rect,
            destination,
            BlendMode::Normal,
            opacity,
            None,
        )
    }
}

pub(crate) fn fill_background(canvas: &mut Canvas, tile_rect: IntRect, background: RenderBackground) {
    match background {
        RenderBackground::Transparent => {}
        RenderBackground::Color(color) => canvas.fill_direct(color),
        RenderBackground::Checker => {
            const LIGHT: Rgba8 = Rgba8::new(255, 255, 255, 255);
            const DARK: Rgba8 = Rgba8::new(204, 204, 204, 255);
            for local_y in 0..canvas.height {
                let y = (tile_rect.y0 + i64::from(local_y)) as u32;
                for local_x in 0..canvas.width {
                    let x = (tile_rect.x0 + i64::from(local_x)) as u32;
                    let index = (local_y as usize) * (canvas.width as usize) + local_x as usize;
                    canvas.pixels[index] = if ((x / 8) + (y / 8)).is_multiple_of(2) {
                        LIGHT
                    } else {
                        DARK
                    };
                }
            }
        }
    }
}

impl Canvas {
    pub(crate) fn fill_direct(&mut self, color: Rgba8) {
        self.pixels.fill(color);
    }
}

/// Resolves and clips a request region to the canvas. `None` means full canvas.
pub(crate) fn resolve_region(
    document: &Document,
    region: Option<crate::geometry::Rect>,
) -> CoreResult<IntRect> {
    let canvas = IntRect::new(
        0,
        0,
        i64::from(document.sprite.canvas.width),
        i64::from(document.sprite.canvas.height),
    )
    .ok_or_else(|| CoreError::new(ErrorCode::InvalidArgument, "Canvas has zero size"))?;
    let Some(region) = region else {
        return Ok(canvas);
    };
    let Some(requested) = region.to_int_rect() else {
        return Err(CoreError::new(
            ErrorCode::OutOfBounds,
            "Render region is empty or outside the canvas",
        ));
    };
    requested.intersection(&canvas).ok_or_else(|| {
        CoreError::new(
            ErrorCode::OutOfBounds,
            "Render region does not intersect the canvas",
        )
        .with_details(JsonValue::object([
            ("x", region.x.into()),
            ("y", region.y.into()),
            ("width", region.width.into()),
            ("height", region.height.into()),
        ]))
    })
}

pub(crate) fn ensure_frame(document: &Document, frame_id: &FrameId) -> CoreResult<()> {
    if document.sprite.frame_index(frame_id).is_none() {
        return Err(CoreError::new(
            ErrorCode::FrameNotFound,
            format!("Frame {frame_id} does not exist"),
        )
        .with_details(JsonValue::object([("frameId", frame_id.as_str().into())])));
    }
    Ok(())
}

pub(crate) fn render_scene_tile(
    document: &Document,
    frame_id: &FrameId,
    tile_rect: IntRect,
    background: RenderBackground,
    include_reference_layers: bool,
    allow_pass_through: bool,
) -> CoreResult<Surface> {
    let width = u32::try_from(tile_rect.width())
        .map_err(|_| CoreError::new(ErrorCode::InvalidArgument, "Tile width does not fit u32"))?;
    let height = u32::try_from(tile_rect.height())
        .map_err(|_| CoreError::new(ErrorCode::InvalidArgument, "Tile height does not fit u32"))?;
    let mut canvas = Canvas::transparent(width, height);
    fill_background(&mut canvas, tile_rect, background);
    let renderer = SceneRenderer::new(document, frame_id, include_reference_layers, allow_pass_through)?;
    let plan = RenderPlan::build(document, frame_id);
    renderer.render_scene_into(&plan, tile_rect, &mut canvas)?;
    canvas.to_surface()
}

#[derive(Clone, Debug)]
pub(crate) struct OnionGhost {
    pub(crate) frame_index: usize,
    pub(crate) is_previous: bool,
    pub(crate) opacity: u8,
}

pub(crate) fn compute_onion_ghosts(
    document: &Document,
    current_frame: &FrameId,
    options: &OnionSkinOptions,
) -> Vec<OnionGhost> {
    if !options.enabled {
        return Vec::new();
    }
    let Some(current_index) = document.sprite.frame_index(current_frame) else {
        return Vec::new();
    };
    let timeline = crate::animation::Timeline::from_document(document);
    let neighbors = crate::animation::neighbor_frames(
        &timeline,
        current_index,
        u32::from(options.prev_frames),
        u32::from(options.next_frames),
        options.loop_tag,
        options.scope_tag_id.as_ref(),
    );
    let mut ghosts = Vec::new();
    for neighbor in neighbors {
        let value = i32::from(options.opacity_base)
            - i32::from(options.opacity_step) * (neighbor.distance as i32 - 1);
        let opacity = value.clamp(0, 255) as u8;
        if opacity == 0 {
            continue;
        }
        ghosts.push(OnionGhost {
            frame_index: neighbor.index,
            is_previous: neighbor.is_previous,
            opacity,
        });
    }
    ghosts
}

fn render_ghost_into(
    document: &Document,
    ghost: &OnionGhost,
    tile_rect: IntRect,
    options: &OnionSkinOptions,
    include_reference_layers: bool,
    destination: &mut Canvas,
) -> CoreResult<()> {
    let frame_id = document.sprite.frames[ghost.frame_index].id.clone();
    let width = u32::try_from(tile_rect.width()).unwrap_or(0);
    let height = u32::try_from(tile_rect.height()).unwrap_or(0);
    let mut ghost_canvas = Canvas::transparent(width, height);
    let renderer = SceneRenderer::new(document, &frame_id, include_reference_layers, true)?;
    if options.current_layer_only || options.scope_layer_id.is_some() {
        let layer_id = options.scope_layer_id.as_ref().ok_or_else(|| {
            CoreError::invalid_argument("Onion skin current_layer_only requires scope_layer_id")
        })?;
        renderer.render_scope_layer_into(layer_id, tile_rect, &mut ghost_canvas)?;
    } else {
        let plan = RenderPlan::build(document, &frame_id);
        renderer.render_scene_into(&plan, tile_rect, &mut ghost_canvas)?;
    }
    for pixel in &mut ghost_canvas.pixels {
        if pixel.a == 0 {
            continue;
        }
        if options.kind == OnionSkinType::RedBlueTint {
            *pixel = onion_tint(*pixel, ghost.is_previous);
        }
    }
    for (dst, src) in destination.pixels.iter_mut().zip(&ghost_canvas.pixels) {
        if src.a == 0 || ghost.opacity == 0 {
            continue;
        }
        *dst = composite_pixel(BlendMode::Normal, *dst, *src, ghost.opacity);
    }
    Ok(())
}

fn apply_onion_pass(
    document: &Document,
    current_frame_id: &FrameId,
    options: &OnionSkinOptions,
    tile_rect: IntRect,
    destination: &mut Canvas,
    position: OnionSkinPosition,
    include_reference_layers: bool,
) -> CoreResult<()> {
    if options.position != position {
        return Ok(());
    }
    for ghost in compute_onion_ghosts(document, current_frame_id, options) {
        render_ghost_into(
            document,
            &ghost,
            tile_rect,
            options,
            include_reference_layers,
            destination,
        )?;
    }
    Ok(())
}

pub(crate) fn render_tile_direct(
    document: &Document,
    request: &RenderRequest,
    tile_rect: IntRect,
) -> CoreResult<Surface> {
    let width = u32::try_from(tile_rect.width())
        .map_err(|_| CoreError::new(ErrorCode::InvalidArgument, "Tile width does not fit u32"))?;
    let height = u32::try_from(tile_rect.height())
        .map_err(|_| CoreError::new(ErrorCode::InvalidArgument, "Tile height does not fit u32"))?;
    let mut canvas = Canvas::transparent(width, height);
    fill_background(&mut canvas, tile_rect, request.background);
    let onion = request.onion_skin.as_ref().filter(|options| options.enabled);
    if let Some(options) = onion {
        apply_onion_pass(
            document,
            &request.frame_id,
            options,
            tile_rect,
            &mut canvas,
            OnionSkinPosition::Behind,
            request.include_reference_layers,
        )?;
    }
    let renderer = SceneRenderer::new(
        document,
        &request.frame_id,
        request.include_reference_layers,
        request.allow_pass_through,
    )?;
    let plan = RenderPlan::build(document, &request.frame_id);
    renderer.render_scene_into(&plan, tile_rect, &mut canvas)?;
    if let Some(options) = onion {
        apply_onion_pass(
            document,
            &request.frame_id,
            options,
            tile_rect,
            &mut canvas,
            OnionSkinPosition::InFront,
            request.include_reference_layers,
        )?;
    }
    canvas.to_surface()
}

/// Iterates global tile cells intersecting `region` (clipped to canvas) in deterministic order.
pub(crate) fn for_each_tile_in_region<F>(region: IntRect, mut f: F) -> CoreResult<()>
where
    F: FnMut(IntRect) -> CoreResult<()>,
{
    let first_tx = u32::try_from(region.x0 / i64::from(TileGeometry::TILE_SIZE))
        .map_err(|_| CoreError::new(ErrorCode::InvalidArgument, "Negative tile region"))?;
    let first_ty = u32::try_from(region.y0 / i64::from(TileGeometry::TILE_SIZE))
        .map_err(|_| CoreError::new(ErrorCode::InvalidArgument, "Negative tile region"))?;
    let last_tx = (u32::try_from((region.x1 - 1) / i64::from(TileGeometry::TILE_SIZE))).unwrap_or(first_tx);
    let last_ty = (u32::try_from((region.y1 - 1) / i64::from(TileGeometry::TILE_SIZE))).unwrap_or(first_ty);
    for ty in first_ty..=last_ty {
        for tx in first_tx..=last_tx {
            let tile_x0 = i64::from(tx) * i64::from(TileGeometry::TILE_SIZE);
            let tile_y0 = i64::from(ty) * i64::from(TileGeometry::TILE_SIZE);
            let tile_bounds = IntRect::new(
                tile_x0,
                tile_y0,
                tile_x0 + i64::from(TileGeometry::TILE_SIZE),
                tile_y0 + i64::from(TileGeometry::TILE_SIZE),
            );
            if let Some(tile_rect) = tile_bounds.and_then(|bounds| bounds.intersection(&region)) {
                f(tile_rect)?;
            }
        }
    }
    Ok(())
}

/// Public CPU reference compositor facade.
#[derive(Clone, Copy, Debug, Default)]
pub struct Compositor;

impl Compositor {
    /// Renders the requested frame/region without any cache (tile-by-tile).
    pub fn render(document: &Document, request: &RenderRequest) -> CoreResult<Surface> {
        ensure_frame(document, &request.frame_id)?;
        request.validate_onion(u32::MAX)?;
        let region = resolve_region(document, request.region)?;
        let width = u32::try_from(region.width()).unwrap_or(0);
        let height = u32::try_from(region.height()).unwrap_or(0);
        let mut output = Surface::empty(width, height);
        for_each_tile_in_region(region, |tile_rect| {
            let tile = render_tile_direct(document, request, tile_rect)?;
            blit_tile(&mut output, region, tile_rect, &tile);
            Ok(())
        })?;
        Ok(output)
    }

    /// Renders using a fixed number of scoped threads, concatenating tile results in canvas order.
    pub fn render_parallel(
        document: &Document,
        request: &RenderRequest,
        threads: usize,
    ) -> CoreResult<Surface> {
        ensure_frame(document, &request.frame_id)?;
        request.validate_onion(u32::MAX)?;
        let region = resolve_region(document, request.region)?;
        let width = u32::try_from(region.width()).unwrap_or(0);
        let height = u32::try_from(region.height()).unwrap_or(0);
        let mut tiles: Vec<IntRect> = Vec::new();
        for_each_tile_in_region(region, |tile_rect| {
            tiles.push(tile_rect);
            Ok(())
        })?;
        let thread_count = threads.max(1).min(tiles.len().max(1));
        if thread_count <= 1 || tiles.len() <= 1 {
            return Self::render(document, request);
        }
        let mut chunks: Vec<Vec<IntRect>> = vec![Vec::new(); thread_count];
        for (index, tile) in tiles.iter().enumerate() {
            chunks[index % thread_count].push(*tile);
        }
        let results: Vec<CoreResult<Vec<(IntRect, Surface)>>> = std::thread::scope(|scope| {
            let handles: Vec<_> = chunks
                .into_iter()
                .map(|chunk| {
                    scope.spawn(move || {
                        let mut out = Vec::with_capacity(chunk.len());
                        for tile_rect in chunk {
                            let tile = render_tile_direct(document, request, tile_rect)?;
                            out.push((tile_rect, tile));
                        }
                        Ok(out)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| {
                    handle.join().unwrap_or_else(|_| {
                        Err(CoreError::new(ErrorCode::InternalError, "Render thread panicked"))
                    })
                })
                .collect()
        });
        let mut output = Surface::empty(width, height);
        for result in results {
            for (tile_rect, tile) in result? {
                blit_tile(&mut output, region, tile_rect, &tile);
            }
        }
        Ok(output)
    }
}

fn blit_tile(output: &mut Surface, region: IntRect, tile_rect: IntRect, tile: &Surface) {
    let dx = (tile_rect.x0 - region.x0) as u32;
    let dy = (tile_rect.y0 - region.y0) as u32;
    for ty in 0..tile.height() {
        for tx in 0..tile.width() {
            if let Some(pixel) = tile.get_pixel(tx, ty) {
                output.set_pixel(dx + tx, dy + ty, pixel);
            }
        }
    }
}
