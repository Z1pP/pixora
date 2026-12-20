//! Sprite Sheet layout (horizontal/vertical/rows/columns/packed), trim,
//! extrude, scaling, power-of-two padding and JSON hash/array metadata.

use crate::color::{composite_pixel, BlendMode, Rgba8};
use crate::geometry::Rect;
use crate::util::{CoreError, CoreResult, ErrorCode, JsonValue, ToJson};

/// Sprite sheet layout algorithm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetType {
    /// Single horizontal row.
    Horizontal,
    /// Single vertical column.
    Vertical,
    /// Grid with a fixed number of rows (`rows` option).
    Rows,
    /// Grid with a fixed number of columns (`columns` option).
    Columns,
    /// Deterministic shelf packing.
    Packed,
}

impl SheetType {
    /// Parses a sheet type name.
    pub fn parse(input: &str) -> CoreResult<Self> {
        match input {
            "horizontal" => Ok(SheetType::Horizontal),
            "vertical" => Ok(SheetType::Vertical),
            "rows" => Ok(SheetType::Rows),
            "columns" => Ok(SheetType::Columns),
            "packed" => Ok(SheetType::Packed),
            other => Err(
                CoreError::invalid_argument(format!("Unsupported spritesheet type {other:?}"))
                    .with_details(JsonValue::object([("field", "type".into())])),
            ),
        }
    }
}

/// JSON data format for the sheet metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetDataFormat {
    /// Object keyed by frame file name.
    Hash,
    /// Array of frame descriptors (`filename` field).
    Array,
}

impl SheetDataFormat {
    /// Parses `hash` or `array`.
    pub fn parse(input: &str) -> CoreResult<Self> {
        match input {
            "hash" => Ok(SheetDataFormat::Hash),
            "array" => Ok(SheetDataFormat::Array),
            other => Err(CoreError::invalid_argument(format!(
                "Unsupported spritesheet data_format {other:?}"
            ))
            .with_details(JsonValue::object([("field", "data_format".into())]))),
        }
    }
}

/// Render/compose input for one frame.
#[derive(Clone, Debug)]
pub struct SheetFrameInput {
    /// Frame identifier.
    pub frame_id: String,
    /// Frame index in the document.
    pub frame_index: usize,
    /// Duration in ms (written to JSON `duration`).
    pub duration_ms: u16,
    /// Image width.
    pub width: u32,
    /// Image height.
    pub height: u32,
    /// Straight RGBA8 pixels (row-major).
    pub rgba: Vec<u8>,
}

/// Sprite sheet options.
#[derive(Clone, Debug)]
pub struct SheetOptions {
    /// Layout algorithm.
    pub sheet_type: SheetType,
    /// Fixed columns for `Columns` (and derived for `Rows`).
    pub columns: Option<u32>,
    /// Fixed rows for `Rows`.
    pub rows: Option<u32>,
    /// Outer padding in pixels.
    pub border_padding: u32,
    /// Padding between cells in pixels.
    pub shape_padding: u32,
    /// Additional padding around each frame inside its cell.
    pub inner_padding: u32,
    /// Trim transparent borders of each frame.
    pub trim: bool,
    /// Extrude edge pixels into surrounding padding (0..=16).
    pub extrude: u32,
    /// Skip fully transparent frames.
    pub ignore_empty: bool,
    /// Nearest-neighbor integer scale (1..=16).
    pub scale: u32,
    /// Pad final sheet dimensions to powers of two.
    pub power_of_two: bool,
    /// Optional opaque background color composited behind frames.
    pub background: Option<Rgba8>,
    /// JSON data format.
    pub data_format: SheetDataFormat,
}

impl Default for SheetOptions {
    fn default() -> Self {
        Self {
            sheet_type: SheetType::Horizontal,
            columns: None,
            rows: None,
            border_padding: 0,
            shape_padding: 0,
            inner_padding: 0,
            trim: false,
            extrude: 0,
            ignore_empty: false,
            scale: 1,
            power_of_two: false,
            background: None,
            data_format: SheetDataFormat::Hash,
        }
    }
}

/// One placed frame in the sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetPlacement {
    /// Source frame id.
    pub frame_id: String,
    /// Source frame index.
    pub frame_index: usize,
    /// Frame name in the JSON (`<title> <index>.png`).
    pub name: String,
    /// Frame duration in ms.
    pub duration_ms: u16,
    /// Frame rectangle on the sheet (scaled/trimmed dimensions).
    pub frame: Rect,
    /// Whether transparent borders were trimmed.
    pub trimmed: bool,
    /// `spriteSourceSize` rectangle in scaled source coordinates.
    pub sprite_source: Rect,
    /// `sourceSize` (scaled source dimensions).
    pub source_size: (u32, u32),
}

/// Completed sheet image and placements.
#[derive(Clone, Debug)]
pub struct SheetResult {
    /// Sheet width.
    pub width: u32,
    /// Sheet height.
    pub height: u32,
    /// Straight RGBA8 sheet pixels.
    pub rgba: Vec<u8>,
    /// Placements in input frame order.
    pub placements: Vec<SheetPlacement>,
}

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::invalid_argument(message.into())
}

fn validate_options(options: &SheetOptions) -> CoreResult<()> {
    if !(1..=16).contains(&options.scale) {
        return Err(invalid("scale must be in 1..=16"));
    }
    if options.extrude > 16 {
        return Err(invalid("extrude must be in 0..=16"));
    }
    if options.extrude > options.shape_padding && options.extrude > 0 {
        return Err(invalid("extrude must not exceed shape_padding"));
    }
    if options.columns.is_some() && options.rows.is_some() {
        return Err(invalid("columns and rows are mutually exclusive"));
    }
    match options.sheet_type {
        SheetType::Rows => {
            if options.rows.is_none() || options.columns.is_some() {
                return Err(invalid("type=rows requires rows (and not columns)"));
            }
        }
        SheetType::Columns => {
            if options.columns.is_none() || options.rows.is_some() {
                return Err(invalid("type=columns requires columns (and not rows)"));
            }
        }
        _ => {
            if options.columns.is_some() || options.rows.is_some() {
                return Err(invalid("columns/rows are only valid for type=rows/columns"));
            }
        }
    }
    if options.columns == Some(0) || options.rows == Some(0) {
        return Err(invalid("columns/rows must be >= 1"));
    }
    Ok(())
}

fn scale_pixels(input: &SheetFrameInput, scale: u32) -> (u32, u32, Vec<u8>) {
    if scale == 1 {
        return (input.width, input.height, input.rgba.clone());
    }
    let w = input.width * scale;
    let h = input.height * scale;
    let mut out = vec![0u8; w as usize * h as usize * 4];
    for y in 0..h {
        let sy = y / scale;
        for x in 0..w {
            let sx = x / scale;
            let src = ((sy * input.width + sx) * 4) as usize;
            let dst = ((y * w + x) * 4) as usize;
            out[dst..dst + 4].copy_from_slice(&input.rgba[src..src + 4]);
        }
    }
    (w, h, out)
}

fn alpha_at(rgba: &[u8], width: u32, x: u32, y: u32) -> u8 {
    rgba[((y * width + x) * 4 + 3) as usize]
}

fn trim_rect(rgba: &[u8], width: u32, height: u32) -> Option<(u32, u32, u32, u32)> {
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut any = false;
    for y in 0..height {
        for x in 0..width {
            if alpha_at(rgba, width, x, y) != 0 {
                any = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if any {
        Some((min_x, min_y, max_x - min_x + 1, max_y - min_y + 1))
    } else {
        None
    }
}

fn crop_rgba(rgba: &[u8], width: u32, x: u32, y: u32, w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![0u8; w as usize * h as usize * 4];
    for row in 0..h {
        let src = (((y + row) * width + x) * 4) as usize;
        let dst = (row * w * 4) as usize;
        out[dst..dst + w as usize * 4].copy_from_slice(&rgba[src..src + w as usize * 4]);
    }
    out
}

struct PreparedFrame {
    input_index: usize,
    width: u32,
    height: u32,
    source_width: u32,
    source_height: u32,
    sprite_x: u32,
    sprite_y: u32,
    trimmed: bool,
    rgba: Vec<u8>,
}

fn prepare_frames(frames: &[SheetFrameInput], options: &SheetOptions) -> CoreResult<Vec<PreparedFrame>> {
    let mut prepared = Vec::new();
    for (index, frame) in frames.iter().enumerate() {
        if frame.rgba.len() != frame.width as usize * frame.height as usize * 4 {
            return Err(invalid("frame RGBA length does not match dimensions"));
        }
        if frame.width == 0 || frame.height == 0 {
            return Err(invalid("frame dimensions must be positive"));
        }
        let (sw, sh, scaled) = scale_pixels(frame, options.scale);
        if options.ignore_empty && trim_rect(&scaled, sw, sh).is_none() {
            continue;
        }
        let trim = if options.trim {
            trim_rect(&scaled, sw, sh)
        } else {
            Some((0, 0, sw, sh))
        };
        let (sprite_x, sprite_y, fw, fh, cropped, trimmed) = match trim {
            Some((x, y, w, h)) if options.trim => {
                let cropped = crop_rgba(&scaled, sw, x, y, w, h);
                (x, y, w, h, cropped, true)
            }
            Some((x, y, w, h)) => {
                let cropped = if x == 0 && y == 0 && w == sw && h == sh {
                    scaled
                } else {
                    crop_rgba(&scaled, sw, x, y, w, h)
                };
                (x, y, w, h, cropped, false)
            }
            None => (0, 0, sw, sh, scaled, false),
        };
        prepared.push(PreparedFrame {
            input_index: index,
            width: fw,
            height: fh,
            source_width: sw,
            source_height: sh,
            sprite_x,
            sprite_y,
            trimmed,
            rgba: cropped,
        });
    }
    if prepared.is_empty() {
        return Err(invalid("No frames to export (ignore_empty removed all frames)"));
    }
    Ok(prepared)
}

#[derive(Clone, Copy)]
struct CellSlot {
    prepared_index: usize,
    x: u32,
    y: u32,
}

fn padded_cell(frame: &PreparedFrame, inner: u32) -> (u32, u32) {
    (frame.width + inner * 2, frame.height + inner * 2)
}

fn layout_grid(
    prepared: &[PreparedFrame],
    options: &SheetOptions,
    cols: usize,
    rows: usize,
) -> (u32, u32, Vec<CellSlot>) {
    let inner = options.inner_padding;
    let gap = options.shape_padding;
    let border = options.border_padding;
    let mut col_widths = vec![0u32; cols];
    let mut row_heights = vec![0u32; rows];
    for (index, frame) in prepared.iter().enumerate() {
        let col = index % cols;
        let row = index / cols;
        let (cw, ch) = padded_cell(frame, inner);
        col_widths[col] = col_widths[col].max(cw);
        row_heights[row] = row_heights[row].max(ch);
    }
    let mut col_x = Vec::with_capacity(cols);
    let mut x = border;
    for width in &col_widths {
        col_x.push(x);
        x += width + gap;
    }
    let sheet_w = x.saturating_sub(gap) + border;
    let mut row_y = Vec::with_capacity(rows);
    let mut y = border;
    for height in &row_heights {
        row_y.push(y);
        y += height + gap;
    }
    let sheet_h = y.saturating_sub(gap) + border;
    let mut slots = Vec::with_capacity(prepared.len());
    for (index, frame) in prepared.iter().enumerate() {
        let col = index % cols;
        let row = index / cols;
        let (cw, _ch) = padded_cell(frame, inner);
        let (_, ch) = padded_cell(frame, inner);
        // Center frame inside its cell horizontally/vertically.
        let cell_x = col_x[col] + (col_widths[col].saturating_sub(cw)) / 2;
        let cell_y = row_y[row] + (row_heights[row].saturating_sub(ch)) / 2;
        slots.push(CellSlot {
            prepared_index: index,
            x: cell_x + inner,
            y: cell_y + inner,
        });
    }
    (sheet_w.max(1), sheet_h.max(1), slots)
}

fn layout_packed(prepared: &[PreparedFrame], options: &SheetOptions) -> (u32, u32, Vec<CellSlot>) {
    let inner = options.inner_padding;
    let gap = options.shape_padding;
    let border = options.border_padding;
    let cells: Vec<(u32, u32)> = prepared.iter().map(|f| padded_cell(f, inner)).collect();
    let mut order: Vec<usize> = (0..prepared.len()).collect();
    order.sort_by(|&a, &b| {
        cells[b]
            .1
            .cmp(&cells[a].1)
            .then_with(|| cells[b].0.cmp(&cells[a].0))
            .then_with(|| a.cmp(&b))
    });
    let total_area: u64 = cells.iter().map(|(w, h)| u64::from(*w) * u64::from(*h)).sum();
    let max_w = cells.iter().map(|(w, _)| *w).max().unwrap_or(1);
    let sum_w: u32 = cells.iter().map(|(w, _)| *w).sum();
    let mut candidates: Vec<u32> = vec![
        max_w,
        ((total_area as f64 * 1.2).sqrt().ceil() as u32).max(max_w),
        (total_area as f64).sqrt().ceil().max(1.0).max(max_w as f64) as u32,
        sum_w.max(max_w),
    ];
    candidates.sort_unstable();
    candidates.dedup();
    let mut best: Option<(u64, u32, u32, Vec<CellSlot>)> = None;
    for width in candidates {
        let mut x = border;
        let mut y = border;
        let mut shelf_height = 0u32;
        let mut slots = Vec::with_capacity(order.len());
        let mut used_width = border;
        for &idx in &order {
            let (cw, ch) = cells[idx];
            if x > border && x + cw > border + width {
                x = border;
                y += shelf_height + gap;
                shelf_height = 0;
            }
            slots.push(CellSlot {
                prepared_index: idx,
                x: x + inner,
                y: y + inner,
            });
            x += cw + gap;
            shelf_height = shelf_height.max(ch);
            used_width = used_width.max(x.saturating_sub(gap));
        }
        let sheet_w = used_width.max(1);
        let sheet_h = (y + shelf_height + border).max(1);
        let area = u64::from(sheet_w) * u64::from(sheet_h);
        let replace = match &best {
            None => true,
            Some((best_area, best_h, best_w, _)) => (area, sheet_h, sheet_w) < (*best_area, *best_h, *best_w),
        };
        if replace {
            best = Some((area, sheet_h, sheet_w, slots));
        }
    }
    match best {
        Some((_, h, w, slots)) => (w, h, slots),
        None => (1, 1, Vec::new()),
    }
}

/// Builds the sheet pixels and placement metadata.
pub fn build_sheet(frames: &[SheetFrameInput], options: &SheetOptions) -> CoreResult<SheetResult> {
    validate_options(options)?;
    if frames.is_empty() {
        return Err(invalid("No frames to export"));
    }
    let prepared = prepare_frames(frames, options)?;
    let (mut width, mut height, mut slots) = match options.sheet_type {
        SheetType::Horizontal => layout_grid(&prepared, options, prepared.len(), 1),
        SheetType::Vertical => layout_grid(&prepared, options, 1, prepared.len()),
        SheetType::Columns => {
            let cols = options.columns.unwrap_or(1) as usize;
            let cols = cols.min(prepared.len()).max(1);
            let rows = prepared.len().div_ceil(cols);
            layout_grid(&prepared, options, cols, rows)
        }
        SheetType::Rows => {
            let rows = options.rows.unwrap_or(1) as usize;
            let rows = rows.min(prepared.len()).max(1);
            let cols = prepared.len().div_ceil(rows);
            layout_grid(&prepared, options, cols, rows)
        }
        SheetType::Packed => layout_packed(&prepared, options),
    };
    // Ensure instead of move for placements.
    let _ = (&mut width, &mut height, &mut slots);
    if options.power_of_two {
        width = width.next_power_of_two();
        height = height.next_power_of_two();
    }
    let max_pixels = width as u64 * height as u64;
    let mut rgba = vec![0u8; max_pixels as usize * 4];
    // Sort slots by original frame order for deterministic drawing.
    slots.sort_by_key(|slot| prepared[slot.prepared_index].input_index);
    let extrude = options.extrude;
    for slot in &slots {
        let frame = &prepared[slot.prepared_index];
        // Draw the frame body.
        for row in 0..frame.height {
            for col in 0..frame.width {
                let x = slot.x + col;
                let y = slot.y + row;
                if x >= width || y >= height {
                    continue;
                }
                let src = ((row * frame.width + col) * 4) as usize;
                let dst = ((y * width + x) * 4) as usize;
                rgba[dst..dst + 4].copy_from_slice(&frame.rgba[src..src + 4]);
            }
        }
        // Extrude edge pixels outward by `extrude`.
        if extrude > 0 && frame.width > 0 && frame.height > 0 {
            for e in 1..=extrude {
                for col in 0..frame.width {
                    let top_y = slot.y;
                    let bottom_y = slot.y + frame.height - 1;
                    let src_top = (col * 4) as usize;
                    let src_bottom = (((frame.height - 1) * frame.width + col) * 4) as usize;
                    for (target_y, src) in [(top_y.checked_sub(e), src_top), (Some(bottom_y + e), src_bottom)]
                    {
                        if let Some(y) = target_y {
                            if y < height && slot.x + col < width {
                                let dst = ((y * width + slot.x + col) * 4) as usize;
                                rgba[dst..dst + 4].copy_from_slice(&frame.rgba[src..src + 4]);
                            }
                        }
                    }
                }
                for row in 0..frame.height {
                    let left_x = slot.x;
                    let right_x = slot.x + frame.width - 1;
                    let src_left = ((row * frame.width) * 4) as usize;
                    let src_right = ((row * frame.width + frame.width - 1) * 4) as usize;
                    for (target_x, src) in [(left_x.checked_sub(e), src_left), (Some(right_x + e), src_right)]
                    {
                        if let Some(x) = target_x {
                            if x < width && slot.y + row < height {
                                let dst = (((slot.y + row) * width + x) * 4) as usize;
                                rgba[dst..dst + 4].copy_from_slice(&frame.rgba[src..src + 4]);
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(bg) = options.background {
        for pixel in rgba.as_chunks_mut::<4>().0 {
            let src = Rgba8::new(pixel[0], pixel[1], pixel[2], pixel[3]);
            let out = composite_pixel(BlendMode::Normal, bg, src, 255);
            let arr = out.to_array();
            pixel.copy_from_slice(&arr);
        }
    }
    let placement_by_prepared: std::collections::BTreeMap<usize, (u32, u32)> = slots
        .iter()
        .map(|slot| (slot.prepared_index, (slot.x, slot.y)))
        .collect();
    let mut placements = Vec::with_capacity(prepared.len());
    for (prepared_index, frame) in prepared.iter().enumerate() {
        let (x, y) = placement_by_prepared
            .get(&prepared_index)
            .copied()
            .unwrap_or((0, 0));
        let input = &frames[frame.input_index];
        let name = format!("frame_{}.png", input.frame_index);
        placements.push(SheetPlacement {
            frame_id: input.frame_id.clone(),
            frame_index: input.frame_index,
            name,
            duration_ms: input.duration_ms,
            frame: Rect::new(x as i32, y as i32, frame.width, frame.height),
            trimmed: frame.trimmed,
            sprite_source: Rect::new(
                frame.sprite_x as i32,
                frame.sprite_y as i32,
                frame.width,
                frame.height,
            ),
            source_size: (frame.source_width, frame.source_height),
        });
    }
    Ok(SheetResult {
        width,
        height,
        rgba,
        placements,
    })
}

/// Tag summary for spritesheet JSON metadata.
#[derive(Clone, Debug)]
pub struct SheetTagMeta {
    /// Tag name.
    pub name: String,
    /// First animation index.
    pub from: usize,
    /// Last animation index (inclusive).
    pub to: usize,
    /// Direction wire name (`forward`/`reverse`/`ping_pong`/`ping_pong_reverse`).
    pub direction: String,
    /// Color hex (`#RRGGBB`).
    pub color: String,
}

/// Layer summary for spritesheet JSON metadata.
#[derive(Clone, Debug)]
pub struct SheetLayerMeta {
    /// Layer name.
    pub name: String,
    /// Opacity 0..=255.
    pub opacity: u8,
    /// Blend mode wire name.
    pub blend_mode: String,
}

/// Additional metadata embedded in the sheet JSON.
#[derive(Clone, Debug)]
pub struct SheetMeta {
    /// `meta.image` filename.
    pub image_filename: String,
    /// Animation scale integer.
    pub scale: u32,
    /// PNG format string (`RGBA8888`).
    pub format: String,
    /// Tag summaries.
    pub tags: Vec<SheetTagMeta>,
    /// Layer summaries.
    pub layers: Vec<SheetLayerMeta>,
}

fn frame_json(placement: &SheetPlacement) -> JsonValue {
    JsonValue::object([
        (
            "frame",
            JsonValue::object([
                ("x", i64::from(placement.frame.x).into()),
                ("y", i64::from(placement.frame.y).into()),
                ("w", i64::from(placement.frame.width).into()),
                ("h", i64::from(placement.frame.height).into()),
            ]),
        ),
        ("rotated", false.into()),
        ("trimmed", placement.trimmed.into()),
        (
            "spriteSourceSize",
            JsonValue::object([
                ("x", i64::from(placement.sprite_source.x).into()),
                ("y", i64::from(placement.sprite_source.y).into()),
                ("w", i64::from(placement.sprite_source.width).into()),
                ("h", i64::from(placement.sprite_source.height).into()),
            ]),
        ),
        (
            "sourceSize",
            JsonValue::object([
                ("w", i64::from(placement.source_size.0).into()),
                ("h", i64::from(placement.source_size.1).into()),
            ]),
        ),
        ("duration", i64::from(placement.duration_ms).into()),
    ])
}

/// Builds the sheet JSON metadata (`hash` or `array`).
pub fn build_sheet_json(result: &SheetResult, options: &SheetOptions, meta: &SheetMeta) -> JsonValue {
    let mut frames_obj = JsonValue::empty_object();
    let mut frames_arr = Vec::new();
    for placement in &result.placements {
        let mut descriptor = frame_json(placement);
        match options.data_format {
            SheetDataFormat::Hash => {
                frames_obj.insert(placement.name.clone(), descriptor);
            }
            SheetDataFormat::Array => {
                descriptor.insert("filename", placement.name.clone());
                frames_arr.push(descriptor);
            }
        }
    }
    let frames_value = match options.data_format {
        SheetDataFormat::Hash => frames_obj,
        SheetDataFormat::Array => JsonValue::Array(frames_arr),
    };
    let tags = JsonValue::array(meta.tags.iter().map(|tag| {
        JsonValue::object([
            ("name", tag.name.clone().into()),
            ("from", (tag.from as u64).into()),
            ("to", (tag.to as u64).into()),
            ("direction", tag.direction.clone().into()),
            ("color", tag.color.clone().into()),
        ])
    }));
    let layers = JsonValue::array(meta.layers.iter().map(|layer| {
        JsonValue::object([
            ("name", layer.name.clone().into()),
            ("opacity", i64::from(layer.opacity).into()),
            ("blendMode", layer.blend_mode.clone().into()),
        ])
    }));
    JsonValue::object([
        ("frames", frames_value),
        (
            "meta",
            JsonValue::object([
                ("app", "Pixora".into()),
                ("version", "1.0.0".into()),
                ("image", meta.image_filename.clone().into()),
                ("format", meta.format.clone().into()),
                (
                    "size",
                    JsonValue::object([
                        ("w", i64::from(result.width).into()),
                        ("h", i64::from(result.height).into()),
                    ]),
                ),
                ("scale", i64::from(meta.scale).into()),
                ("frameTags", tags),
                ("layers", layers),
            ]),
        ),
    ])
}

/// Parses a sheet JSON back into a minimal summary (used by tests/tools).
pub fn sheet_json_dimensions(value: &JsonValue) -> Option<(u32, u32)> {
    let size = value.get("meta")?.get("size")?;
    Some((
        u32::try_from(size.get("w")?.as_i64()?).ok()?,
        u32::try_from(size.get("h")?.as_i64()?).ok()?,
    ))
}

/// Error helper for limit checks shared by callers.
pub fn limit_error(limit: u64, actual: u64, what: &str) -> CoreError {
    CoreError::new(
        ErrorCode::LimitExceeded,
        format!("{what} exceeds limit {limit} (actual {actual})"),
    )
    .with_details(JsonValue::object([
        ("limit", limit.into()),
        ("actual", actual.into()),
    ]))
}

/// Keeps `Rect` import meaningful for downstream callers.
pub fn rect_to_json(rect: Rect) -> JsonValue {
    rect.to_json()
}
