//! CPU canvas presentation: client tile LRU cache, nearest-neighbor viewport
//! compositor and deterministic overlay rasterizer (grid, selection, tool
//! preview, cursor, AI staged badge).
//!
//! Scene data comes exclusively from `get_render_tiles`; zoom/pan never
//! trigger recomposition on the AppHost, only visible-tile lookups.

use std::collections::BTreeMap;

use pixora_app::JsonValue;

/// Canvas tile geometry (matches engine tile size).
pub const TILE_SIZE: i64 = 64;

/// Cache key for one rendered tile.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TileKey {
    pub document_id: String,
    pub frame_id: String,
    pub tx: i32,
    pub ty: i32,
    pub render_token: String,
}

/// Decoded tile ready for CPU blitting.
#[derive(Clone, Debug)]
pub struct TileData {
    pub tx: i32,
    pub ty: i32,
    pub x: i64,
    pub y: i64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub token: String,
}

impl TileData {
    /// Parses one API tile object (`tx,ty,x,y,width,height,rgba_base64,token`).
    pub fn from_api_json(tile: &JsonValue) -> Option<Self> {
        let tx = tile.get("tx").and_then(JsonValue::as_i64)? as i32;
        let ty = tile.get("ty").and_then(JsonValue::as_i64)? as i32;
        let x = tile.get("x").and_then(JsonValue::as_i64)?;
        let y = tile.get("y").and_then(JsonValue::as_i64)?;
        let width = tile.get("width").and_then(JsonValue::as_i64)? as u32;
        let height = tile.get("height").and_then(JsonValue::as_i64)? as u32;
        let token = tile.get("token").and_then(JsonValue::as_str)?.to_string();
        let rgba = pixora_app::base64_decode(tile.get("rgba_base64").and_then(JsonValue::as_str)?)?;
        if rgba.len() != (width as usize) * (height as usize) * 4 {
            return None;
        }
        Some(Self {
            tx,
            ty,
            x,
            y,
            width,
            height,
            rgba,
            token,
        })
    }

    /// Returns RGBA at local tile coordinates.
    pub fn pixel(&self, lx: i64, ly: i64) -> [u8; 4] {
        if lx < 0 || ly < 0 || lx >= i64::from(self.width) || ly >= i64::from(self.height) {
            return [0, 0, 0, 0];
        }
        let offset = ((ly as usize) * (self.width as usize) + (lx as usize)) * 4;
        [
            self.rgba[offset],
            self.rgba[offset + 1],
            self.rgba[offset + 2],
            self.rgba[offset + 3],
        ]
    }
}

#[derive(Clone, Debug)]
struct CachedTile {
    data: TileData,
    bytes: usize,
    last_used: u64,
}

/// Client-side scene tile LRU cache bounded by bytes.
#[derive(Clone, Debug)]
pub struct TileCache {
    max_bytes: usize,
    current_bytes: usize,
    tick: u64,
    tiles: BTreeMap<TileKey, CachedTile>,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl TileCache {
    /// Creates a cache bounded by `max_bytes` (minimum 1 tile ≈ 16 KiB).
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes: max_bytes.max(16 * 1024),
            current_bytes: 0,
            tick: 0,
            tiles: BTreeMap::new(),
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    /// Current memory usage in bytes.
    pub fn bytes(&self) -> usize {
        self.current_bytes
    }

    /// Number of cached tiles.
    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// Whether the cache is empty.
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Looks up a tile and refreshes its LRU timestamp.
    pub fn get(&mut self, key: &TileKey) -> Option<&TileData> {
        let tick = self.tick + 1;
        if let Some(entry) = self.tiles.get_mut(key) {
            entry.last_used = tick;
            self.tick = tick;
            self.hits += 1;
            Some(&entry.data)
        } else {
            self.misses += 1;
            None
        }
    }

    /// Checks presence without affecting hit/miss statistics.
    pub fn peek(&self, key: &TileKey) -> Option<&TileData> {
        self.tiles.get(key).map(|entry| &entry.data)
    }

    /// Inserts/replaces a tile and evicts least-recently-used tiles over budget.
    pub fn insert(&mut self, key: TileKey, data: TileData) {
        let bytes = data.rgba.len();
        self.tick += 1;
        if let Some(old) = self.tiles.remove(&key) {
            self.current_bytes = self.current_bytes.saturating_sub(old.bytes);
        }
        self.tiles.insert(
            key,
            CachedTile {
                data,
                bytes,
                last_used: self.tick,
            },
        );
        self.current_bytes += bytes;
        while self.current_bytes > self.max_bytes && self.tiles.len() > 1 {
            let Some(victim) = self
                .tiles
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(removed) = self.tiles.remove(&victim) {
                self.current_bytes = self.current_bytes.saturating_sub(removed.bytes);
                self.evictions += 1;
            }
        }
    }

    /// Invalidates all tiles of a document.
    pub fn invalidate_document(&mut self, document_id: &str) {
        let victims: Vec<TileKey> = self
            .tiles
            .keys()
            .filter(|key| key.document_id == document_id)
            .cloned()
            .collect();
        for key in victims {
            if let Some(removed) = self.tiles.remove(&key) {
                self.current_bytes = self.current_bytes.saturating_sub(removed.bytes);
            }
        }
    }

    /// Invalidates tiles of a frame (or every frame when `None`).
    pub fn invalidate_frame(&mut self, document_id: &str, frame_id: Option<&str>) {
        let victims: Vec<TileKey> = self
            .tiles
            .keys()
            .filter(|key| {
                key.document_id == document_id && frame_id.is_none_or(|frame| key.frame_id == frame)
            })
            .cloned()
            .collect();
        for key in victims {
            if let Some(removed) = self.tiles.remove(&key) {
                self.current_bytes = self.current_bytes.saturating_sub(removed.bytes);
            }
        }
    }

    /// Invalidates tiles overlapping a dirty canvas region on selected frames.
    pub fn invalidate_region(&mut self, document_id: &str, frame_ids: &[String], rect: CanvasRect) {
        let victims: Vec<TileKey> = self
            .tiles
            .iter()
            .filter(|(key, entry)| {
                if key.document_id != document_id {
                    return false;
                }
                if !frame_ids.is_empty() && !frame_ids.iter().any(|f| f == &key.frame_id) {
                    return false;
                }
                let tile = &entry.data;
                let tx0 = i64::from(tile.tx) * TILE_SIZE;
                let ty0 = i64::from(tile.ty) * TILE_SIZE;
                let tx1 = tx0 + i64::from(tile.width);
                let ty1 = ty0 + i64::from(tile.height);
                let rx0 = rect.x;
                let ry0 = rect.y;
                let rx1 = rect.x + rect.width;
                let ry1 = rect.y + rect.height;
                tx0 < rx1 && tx1 > rx0 && ty0 < ry1 && ty1 > ry0
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in victims {
            if let Some(removed) = self.tiles.remove(&key) {
                self.current_bytes = self.current_bytes.saturating_sub(removed.bytes);
            }
        }
    }

    /// Removes tiles for frames not in `valid_frames` (after frame deletion).
    pub fn retain_frames(&mut self, document_id: &str, valid_frames: &[String]) {
        let victims: Vec<TileKey> = self
            .tiles
            .keys()
            .filter(|key| key.document_id == document_id && !valid_frames.contains(&key.frame_id))
            .cloned()
            .collect();
        for key in victims {
            if let Some(removed) = self.tiles.remove(&key) {
                self.current_bytes = self.current_bytes.saturating_sub(removed.bytes);
            }
        }
    }

    /// Cache statistics for UI/benchmarks.
    pub fn stats(&self) -> JsonValue {
        JsonValue::object([
            ("tiles", (self.tiles.len() as i64).into()),
            ("bytes", (self.current_bytes as i64).into()),
            ("max_bytes", (self.max_bytes as i64).into()),
            ("hits", (self.hits as i64).into()),
            ("misses", (self.misses as i64).into()),
            ("evictions", (self.evictions as i64).into()),
        ])
    }
}

/// Integer rectangle in canvas pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CanvasRect {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

impl CanvasRect {
    pub fn from_json(value: &JsonValue) -> Option<Self> {
        Some(Self {
            x: value.get("x")?.as_i64()?,
            y: value.get("y")?.as_i64()?,
            width: value.get("width")?.as_i64()?,
            height: value.get("height")?.as_i64()?,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct CanvasOverlays {
    pub grid_spacing: Option<(i64, i64)>,
    pub selection_bounds: Option<CanvasRect>,
    pub tool_preview_bounds: Option<CanvasRect>,
    pub cursor: Option<(i32, i32, u32)>,
    pub staged: bool,
}

pub fn overlay_pixel(buffer: &mut [u8], width: u32, height: u32, x: i64, y: i64, color: [u8; 4]) {
    if x < 0 || y < 0 || x >= i64::from(width) || y >= i64::from(height) {
        return;
    }
    let offset = ((y as usize) * (width as usize) + (x as usize)) * 4;
    let dst = &mut buffer[offset..offset + 4];
    let alpha = u32::from(color[3]);
    let inv = 255 - alpha;
    for channel in 0..3 {
        dst[channel] =
            ((u32::from(color[channel]) * alpha + u32::from(dst[channel]) * inv + 127) / 255) as u8;
    }
    dst[3] = 255;
}

fn source_over(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    let sa = u32::from(src[3]);
    if sa == 0 {
        return dst;
    }
    if sa == 255 {
        return src;
    }
    let inv = 255 - sa;
    let out_a = sa + (u32::from(dst[3]) * inv + 127) / 255;
    if out_a == 0 {
        return [0, 0, 0, 0];
    }
    let mut out = [0u8, 0, 0, 255];
    for channel in 0..3 {
        let value = (u32::from(src[channel]) * sa + u32::from(dst[channel]) * inv + 127) / 255;
        out[channel] = value as u8;
    }
    out[3] = out_a.min(255) as u8;
    out
}

#[allow(clippy::too_many_arguments)]
fn draw_rect_outline(
    buffer: &mut [u8],
    width: u32,
    height: u32,
    x0: i64,
    y0: i64,
    x1: i64,
    y1: i64,
    color: [u8; 4],
    thickness: i64,
) {
    if x1 < x0 || y1 < y0 {
        return;
    }
    let thickness = thickness.max(1);
    for t in 0..thickness {
        for x in x0..=x1 {
            overlay_pixel(buffer, width, height, x, y0 + t, color);
            overlay_pixel(buffer, width, height, x, y1 - t, color);
        }
        for y in y0..=y1 {
            overlay_pixel(buffer, width, height, x0 + t, y, color);
            overlay_pixel(buffer, width, height, x1 - t, y, color);
        }
    }
}

/// Composes the viewport RGBA buffer from cached tiles and overlays.
///
/// * `zoom` is screen pixels per canvas pixel (nearest-neighbor);
/// * `pan_x/pan_y` is the screen position of canvas pixel `(0,0)`;
/// * outside the canvas uses a dark neutral backdrop;
/// * transparent canvas pixels use an 8×8 checkerboard.
#[allow(clippy::too_many_arguments)]
pub fn compose_viewport(
    viewport_width: u32,
    viewport_height: u32,
    canvas_width: u32,
    canvas_height: u32,
    zoom: f64,
    pan_x: f64,
    pan_y: f64,
    tiles: &[&TileData],
    overlays: &CanvasOverlays,
) -> Vec<u8> {
    let width = viewport_width.max(1);
    let height = viewport_height.max(1);
    let mut buffer = vec![0u8; (width as usize) * (height as usize) * 4];
    // 1. Backdrop + checkerboard.
    for y in 0..height {
        for x in 0..width {
            let offset = ((y as usize) * (width as usize) + (x as usize)) * 4;
            let checker = ((x / 8) + (y / 8)) % 2 == 0;
            let color: [u8; 4] = if checker {
                [196, 196, 200, 255]
            } else {
                [160, 160, 166, 255]
            };
            buffer[offset..offset + 4].copy_from_slice(&color);
        }
    }
    let canvas_sx0 = pan_x;
    let canvas_sy0 = pan_y;
    let canvas_sx1 = pan_x + f64::from(canvas_width) * zoom;
    let canvas_sy1 = pan_y + f64::from(canvas_height) * zoom;
    for y in 0..height {
        for x in 0..width {
            let sx = f64::from(x) + 0.5;
            let sy = f64::from(y) + 0.5;
            if sx < canvas_sx0 || sy < canvas_sy0 || sx >= canvas_sx1 || sy >= canvas_sy1 {
                let offset = ((y as usize) * (width as usize) + (x as usize)) * 4;
                buffer[offset..offset + 4].copy_from_slice(&[24, 24, 28, 255]);
            }
        }
    }
    // 2. Tiles (nearest sampling, source-over).
    for tile in tiles {
        let tx0 = pan_x + (tile.x as f64) * zoom;
        let ty0 = pan_y + (tile.y as f64) * zoom;
        let tx1 = pan_x + f64::from(tile.x as i32 + tile.width as i32) * zoom;
        let ty1 = pan_y + f64::from(tile.y as i32 + tile.height as i32) * zoom;
        let sx0 = tx0.floor().max(0.0) as i64;
        let sy0 = ty0.floor().max(0.0) as i64;
        let sx1 = tx1.ceil().min(f64::from(width)) as i64;
        let sy1 = ty1.ceil().min(f64::from(height)) as i64;
        if sx1 <= sx0 || sy1 <= sy0 {
            continue;
        }
        let tw = tile.width as usize;
        let th = tile.height as usize;
        // Precompute the nearest-neighbor source column/row per screen column/row
        // once per tile instead of doing floating-point math per visible pixel.
        let columns: Vec<i64> = (sx0..sx1)
            .map(|sx| (((sx as f64 + 0.5 - pan_x) / zoom).floor() as i64) - tile.x)
            .collect();
        let rows: Vec<i64> = (sy0..sy1)
            .map(|sy| (((sy as f64 + 0.5 - pan_y) / zoom).floor() as i64) - tile.y)
            .collect();
        let width_px = width as usize;
        for (row_index, &ly) in rows.iter().enumerate() {
            if ly < 0 || ly >= th as i64 {
                continue;
            }
            let sy = (sy0 + row_index as i64) as usize;
            let screen_row = sy * width_px * 4;
            let tile_row = (ly as usize) * tw * 4;
            for (col_index, &lx) in columns.iter().enumerate() {
                if lx < 0 || lx >= tw as i64 {
                    continue;
                }
                let src_offset = tile_row + (lx as usize) * 4;
                let src = [
                    tile.rgba[src_offset],
                    tile.rgba[src_offset + 1],
                    tile.rgba[src_offset + 2],
                    tile.rgba[src_offset + 3],
                ];
                if src[3] == 0 {
                    continue;
                }
                let sx = (sx0 + col_index as i64) as usize;
                let offset = screen_row + sx * 4;
                if src[3] == 255 {
                    buffer[offset..offset + 4].copy_from_slice(&src);
                    continue;
                }
                let dst = [
                    buffer[offset],
                    buffer[offset + 1],
                    buffer[offset + 2],
                    buffer[offset + 3],
                ];
                let out = source_over(dst, src);
                buffer[offset..offset + 4].copy_from_slice(&out);
            }
        }
    }
    // 3. Grid overlay (lines at canvas-space spacing).
    if let Some((step_x, step_y)) = overlays.grid_spacing {
        let step_x = step_x.max(1);
        let step_y = step_y.max(1);
        let grid_color = [255, 255, 255, 46];
        let mut cx = 0i64;
        while cx <= i64::from(canvas_width) {
            let sx = (pan_x + (cx as f64) * zoom).round() as i64;
            if sx >= 0 && sx < i64::from(width) {
                let y_start = pan_y.max(0.0).round() as i64;
                let y_end = canvas_sy1.min(f64::from(height)).round() as i64;
                for y in y_start..y_end {
                    overlay_pixel(&mut buffer, width, height, sx, y, grid_color);
                }
            }
            cx += step_x;
        }
        let mut cy = 0i64;
        while cy <= i64::from(canvas_height) {
            let sy = (pan_y + (cy as f64) * zoom).round() as i64;
            if sy >= 0 && sy < i64::from(height) {
                let x_start = pan_x.max(0.0).round() as i64;
                let x_end = canvas_sx1.min(f64::from(width)).round() as i64;
                for x in x_start..x_end {
                    overlay_pixel(&mut buffer, width, height, x, sy, grid_color);
                }
            }
            cy += step_y;
        }
    }
    // 4. Selection bounds overlay.
    if let Some(rect) = overlays.selection_bounds {
        let sx0 = (pan_x + rect.x as f64 * zoom).floor() as i64;
        let sy0 = (pan_y + rect.y as f64 * zoom).floor() as i64;
        let sx1 = (pan_x + (rect.x + rect.width) as f64 * zoom).ceil() as i64 - 1;
        let sy1 = (pan_y + (rect.y + rect.height) as f64 * zoom).ceil() as i64 - 1;
        // Dashed cyan outline (marching ants static representation).
        let color = [32, 200, 255, 235];
        for x in sx0..=sx1 {
            if ((x - sx0) / 4) % 2 == 0 {
                overlay_pixel(&mut buffer, width, height, x, sy0, color);
                overlay_pixel(&mut buffer, width, height, x, sy1, color);
            }
        }
        for y in sy0..=sy1 {
            if ((y - sy0) / 4) % 2 == 0 {
                overlay_pixel(&mut buffer, width, height, sx0, y, color);
                overlay_pixel(&mut buffer, width, height, sx1, y, color);
            }
        }
    }
    // 5. Tool preview bounds.
    if let Some(rect) = overlays.tool_preview_bounds {
        let sx0 = (pan_x + rect.x as f64 * zoom).floor() as i64;
        let sy0 = (pan_y + rect.y as f64 * zoom).floor() as i64;
        let sx1 = (pan_x + (rect.x + rect.width) as f64 * zoom).ceil() as i64 - 1;
        let sy1 = (pan_y + (rect.y + rect.height) as f64 * zoom).ceil() as i64 - 1;
        draw_rect_outline(
            &mut buffer,
            width,
            height,
            sx0,
            sy0,
            sx1,
            sy1,
            [255, 176, 32, 240],
            1,
        );
    }
    // 6. Brush cursor.
    if let Some((cx, cy, size)) = overlays.cursor {
        let brush = i64::from(size.max(1));
        let sx0 = (pan_x + cx as f64 * zoom).floor() as i64;
        let sy0 = (pan_y + cy as f64 * zoom).floor() as i64;
        let sx1 = (pan_x + (cx as f64 + brush as f64) * zoom).ceil() as i64 - 1;
        let sy1 = (pan_y + (cy as f64 + brush as f64) * zoom).ceil() as i64 - 1;
        draw_rect_outline(
            &mut buffer,
            width,
            height,
            sx0,
            sy0,
            sx1.max(sx0),
            sy1.max(sy0),
            [255, 255, 255, 230],
            1,
        );
    }
    // 7. AI staged frame marker (thin magenta border around canvas).
    if overlays.staged {
        let sx0 = canvas_sx0.floor() as i64;
        let sy0 = canvas_sy0.floor() as i64;
        let sx1 = (canvas_sx1.ceil() as i64 - 1).max(sx0);
        let sy1 = (canvas_sy1.ceil() as i64 - 1).max(sy0);
        draw_rect_outline(
            &mut buffer,
            width,
            height,
            sx0,
            sy0,
            sx1,
            sy1,
            [255, 64, 200, 220],
            2,
        );
    }
    buffer
}

/// Encodes viewport RGBA to deterministic PNG bytes.
pub fn encode_viewport_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    pixora_app::encode_png_rgba(width, height, rgba)
}

/// Extracts a preview bounds object (`{x,y,width,height}`) into a rect.
pub fn preview_bounds(preview: &JsonValue) -> Option<CanvasRect> {
    preview.get("bounds").and_then(CanvasRect::from_json)
}
