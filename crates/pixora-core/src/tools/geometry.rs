//! Pure rasterization geometry shared by every drawing tool and primitive.
//!
//! All coordinates are integer canvas pixels; a point `(x, y)` addresses the
//! pixel whose center is `(x + 0.5, y + 0.5)`. Algorithms are deterministic
//! integer/Bresenham/scanline routines with explicit clipping against an
//! [`IntRect`].

use std::collections::{BTreeMap, VecDeque};

use crate::geometry::{BitMask, IntRect, Point, Rect};

use super::ink::Brush;

/// A horizontal run of pixels `[x0, x1)` on row `y`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PixelRun {
    /// Row coordinate.
    pub y: i32,
    /// Inclusive left column.
    pub x0: i32,
    /// Exclusive right column.
    pub x1: i32,
}

impl PixelRun {
    /// Creates a run if it is non-empty.
    pub fn new(y: i32, x0: i32, x1: i32) -> Option<Self> {
        (x0 < x1).then_some(Self { y, x0, x1 })
    }

    /// Number of pixels in the run.
    pub fn len(&self) -> u32 {
        (self.x1 - self.x0).max(0) as u32
    }

    /// Returns `true` when the run is empty (should not be constructed).
    pub fn is_empty(&self) -> bool {
        self.x0 >= self.x1
    }
}

fn intersect_x(x0: i64, x1: i64, clip: &IntRect) -> Option<(i64, i64)> {
    let a = x0.max(clip.x0);
    let b = x1.min(clip.x1);
    (a < b).then_some((a, b))
}

fn push_run(out: &mut Vec<PixelRun>, y: i64, x0: i64, x1: i64, clip: &IntRect) {
    if y < clip.y0 || y >= clip.y1 {
        return;
    }
    let Some((x0, x1)) = intersect_x(x0, x1, clip) else {
        return;
    };
    if let (Ok(y), Ok(x0), Ok(x1)) = (i32::try_from(y), i32::try_from(x0), i32::try_from(x1)) {
        if let Some(run) = PixelRun::new(y, x0, x1) {
            out.push(run);
        }
    }
}

/// Bresenham line from `from` to `to` (both endpoints included).
///
/// The rasterization is endpoint-symmetric: `line_points(a, b)` equals the
/// reverse of `line_points(b, a)` regardless of tie-breaking direction.
pub fn line_points(from: Point, to: Point) -> Vec<Point> {
    if (from.x, from.y) > (to.x, to.y) {
        let mut points = line_points(to, from);
        points.reverse();
        return points;
    }
    let mut points = Vec::new();
    let mut x = i64::from(from.x);
    let mut y = i64::from(from.y);
    let x1 = i64::from(to.x);
    let y1 = i64::from(to.y);
    let dx = (x1 - x).abs();
    let dy = (y1 - y).abs();
    let sx = if x < x1 { 1 } else { -1 };
    let sy = if y < y1 { 1 } else { -1 };
    let mut err = dx - dy;
    loop {
        points.push(Point::new(x as i32, y as i32));
        if x == x1 && y == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 > -dy {
            err -= dy;
            x += sx;
        }
        if e2 < dx {
            err += dx;
            y += sy;
        }
    }
    points
}

/// Snaps `to` relative to `from` onto the nearest 45° direction (angle snap).
///
/// Horizontal/vertical snapping keeps the dominant axis; diagonal snapping
/// projects the dominant axis length onto the 45° line. `from == to` is
/// returned unchanged.
pub fn snap_to_angle(from: Point, to: Point) -> Point {
    let dx = i64::from(to.x) - i64::from(from.x);
    let dy = i64::from(to.y) - i64::from(from.y);
    if dx == 0 && dy == 0 {
        return to;
    }
    let adx = dx.abs();
    let ady = dy.abs();
    let sx = if dx < 0 { -1 } else { 1 };
    let sy = if dy < 0 { -1 } else { 1 };
    let (ndx, ndy) = if adx >= ady {
        // Horizontal dominant: diagonal when the minor axis exceeds ~22.5°.
        if ady * 5 >= adx * 2 {
            (adx * sx, adx * sy)
        } else {
            (adx * sx, 0)
        }
    } else if adx * 5 >= ady * 2 {
        (ady * sx, ady * sy)
    } else {
        (0, ady * sy)
    };
    Point::new((i64::from(from.x) + ndx) as i32, (i64::from(from.y) + ndy) as i32)
}

/// Removes L-corner pixels from a 1px stroke (classic pixel-perfect filter).
pub fn pixel_perfect_filter(points: &[Point]) -> Vec<Point> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut out = Vec::with_capacity(points.len());
    out.push(points[0]);
    for i in 1..points.len() - 1 {
        // Compare against the last kept point so chains of L-corners drop
        // only one pixel per corner instead of collapsing the whole elbow.
        let prev = *out.last().expect("seed point");
        let cur = points[i];
        let next = points[i + 1];
        let prev_aligned = prev.x == cur.x || prev.y == cur.y;
        let next_aligned = next.x == cur.x || next.y == cur.y;
        let corner = prev_aligned
            && next_aligned
            && prev.x != next.x
            && prev.y != next.y
            && (prev.x == cur.x || prev.y == cur.y)
            && prev != cur;
        if !corner {
            out.push(cur);
        }
    }
    out.push(points[points.len() - 1]);
    out
}

/// Rasterizes a rectangle (filled) or its inward border of `stroke_width`.
pub fn rect_runs(rect: Rect, filled: bool, stroke_width: u32, clip: &IntRect) -> Vec<PixelRun> {
    if rect.is_empty() {
        return Vec::new();
    }
    let rx0 = rect.x0();
    let ry0 = rect.y0();
    let rx1 = rect.x1();
    let ry1 = rect.y1();
    let y_start = ry0.max(clip.y0);
    let y_end = ry1.min(clip.y1);
    let mut runs = Vec::new();
    let stroke = i64::from(stroke_width.max(1));
    for y in y_start..y_end {
        if filled || y < ry0 + stroke || y >= ry1 - stroke {
            push_run(&mut runs, y, rx0, rx1, clip);
        } else {
            push_run(&mut runs, y, rx0, rx0 + stroke, clip);
            push_run(&mut runs, y, rx1 - stroke, rx1, clip);
        }
    }
    runs
}

fn ellipse_contains(cx2: i64, cy2: i64, a: i64, b: i64, x: i64, y: i64) -> bool {
    let dx = 2 * x - cx2;
    let dy = 2 * y - cy2;
    if a == 0 && b == 0 {
        return dx == 0 && dy == 0;
    }
    if a == 0 {
        return dx == 0 && dy.abs() <= b;
    }
    if b == 0 {
        return dy == 0 && dx.abs() <= a;
    }
    let lhs = (i128::from(dx) * i128::from(b)).pow(2) + (i128::from(dy) * i128::from(a)).pow(2);
    let rhs = (i128::from(a) * i128::from(b)).pow(2);
    lhs <= rhs
}

/// Rasterizes an ellipse inscribed into `rect` (filled) or its inward rim.
pub fn ellipse_runs(rect: Rect, filled: bool, stroke_width: u32, clip: &IntRect) -> Vec<PixelRun> {
    if rect.is_empty() {
        return Vec::new();
    }
    let rx0 = rect.x0();
    let ry0 = rect.y0();
    let rx1 = rect.x1();
    let ry1 = rect.y1();
    let cx2 = rx0 + rx1 - 1;
    let cy2 = ry0 + ry1 - 1;
    let a = i64::from(rect.width) - 1;
    let b = i64::from(rect.height) - 1;
    let stroke = i64::from(stroke_width.max(1));
    // Inner ellipse (inset by stroke); invalid when the rectangle collapses.
    let inner = {
        let ix0 = rx0 + stroke;
        let iy0 = ry0 + stroke;
        let ix1 = rx1 - stroke;
        let iy1 = ry1 - stroke;
        (ix0 < ix1 && iy0 < iy1).then_some((a - 2 * stroke, b - 2 * stroke))
    };
    let x_start = rx0.max(clip.x0);
    let x_end = rx1.min(clip.x1);
    let y_start = ry0.max(clip.y0);
    let y_end = ry1.min(clip.y1);
    let mut runs = Vec::new();
    for y in y_start..y_end {
        let mut run_start: Option<i64> = None;
        for x in x_start..x_end {
            let inside_outer = ellipse_contains(cx2, cy2, a, b, x, y);
            let selected = inside_outer
                && (filled
                    || match inner {
                        Some((ia, ib)) => !ellipse_contains(cx2, cy2, ia, ib, x, y),
                        None => true,
                    });
            match (selected, run_start) {
                (true, None) => run_start = Some(x),
                (false, Some(start)) => {
                    push_run(&mut runs, y, start, x, clip);
                    run_start = None;
                }
                _ => {}
            }
        }
        if let Some(start) = run_start {
            push_run(&mut runs, y, start, x_end, clip);
        }
    }
    runs
}

/// Merges a set of pixels into row runs clipped to `clip`.
pub fn pixels_to_runs(pixels: &[(i32, i32)], clip: &IntRect) -> Vec<PixelRun> {
    let mut rows: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
    for &(x, y) in pixels {
        let yi = i64::from(y);
        if yi < clip.y0 || yi >= clip.y1 {
            continue;
        }
        let xi = i64::from(x);
        if xi < clip.x0 || xi >= clip.x1 {
            continue;
        }
        rows.entry(y).or_default().push(x);
    }
    let mut runs = Vec::new();
    for (y, mut xs) in rows {
        xs.sort_unstable();
        xs.dedup();
        let mut start = xs[0];
        let mut prev = xs[0];
        for &x in &xs[1..] {
            if x == prev + 1 {
                prev = x;
            } else {
                if let Some(run) = PixelRun::new(y, start, prev + 1) {
                    runs.push(run);
                }
                start = x;
                prev = x;
            }
        }
        if let Some(run) = PixelRun::new(y, start, prev + 1) {
            runs.push(run);
        }
    }
    runs
}

/// Rasterizes a (closed) polygon with even-odd filled interior or a stroked
/// outline along its edges (using the brush footprint for thickness).
pub fn polygon_runs(
    points: &[Point],
    closed: bool,
    filled: bool,
    stroke_width: u32,
    clip: &IntRect,
) -> Vec<PixelRun> {
    if points.is_empty() {
        return Vec::new();
    }
    if filled {
        if points.len() < 3 {
            return Vec::new();
        }
        let mut runs = Vec::new();
        let min_y = points.iter().map(|p| p.y).min().unwrap_or(0);
        let max_y = points.iter().map(|p| p.y).max().unwrap_or(0);
        let y_start = i64::from(min_y).max(clip.y0);
        let y_end = (i64::from(max_y) + 1).min(clip.y1);
        let edges: Vec<(f64, f64, f64, f64)> = (0..points.len())
            .map(|i| {
                let a = points[i];
                let b = points[(i + 1) % points.len()];
                (
                    f64::from(a.x) + 0.5,
                    f64::from(a.y) + 0.5,
                    f64::from(b.x) + 0.5,
                    f64::from(b.y) + 0.5,
                )
            })
            .collect();
        for y in y_start..y_end {
            let yc = y as f64 + 0.5;
            let mut xs: Vec<f64> = Vec::new();
            for &(ax, ay, bx, by) in &edges {
                let crosses = (ay <= yc && by > yc) || (by <= yc && ay > yc);
                if !crosses {
                    continue;
                }
                let t = (yc - ay) / (by - ay);
                xs.push(ax + t * (bx - ax));
            }
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let mut index = 0;
            while index + 1 < xs.len() {
                let a = xs[index];
                let b = xs[index + 1];
                // Pixel x (center x+0.5) inside [a, b): x >= a-0.5, x < b-0.5.
                let x0 = (a - 0.5).ceil() as i64;
                let x1 = (b - 0.5).ceil() as i64;
                if x0 < x1 {
                    push_run(&mut runs, y, x0, x1, clip);
                }
                index += 2;
            }
        }
        return runs;
    }
    // Outline: brush-stamped line segments.
    let brush = if stroke_width <= 1 {
        Brush::pixel()
    } else {
        Brush::square(stroke_width)
    };
    let mut pixels: Vec<(i32, i32)> = Vec::new();
    let segment_count = if closed {
        points.len()
    } else {
        points.len().saturating_sub(1)
    };
    for i in 0..segment_count {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        for point in line_points(a, b) {
            for (dx, dy) in brush.stamp_offsets() {
                let x = i64::from(point.x) + i64::from(dx);
                let y = i64::from(point.y) + i64::from(dy);
                if i64::from(i32::MIN) <= x
                    && x <= i64::from(i32::MAX)
                    && i64::from(i32::MIN) <= y
                    && y <= i64::from(i32::MAX)
                {
                    pixels.push((x as i32, y as i32));
                }
            }
        }
    }
    pixels_to_runs(&pixels, clip)
}

/// Rasterizes a brush footprint centered at `center` into clipped runs.
pub fn brush_runs(brush: &Brush, center: Point, clip: &IntRect) -> Vec<PixelRun> {
    let mut pixels = Vec::new();
    for (dx, dy) in brush.stamp_offsets() {
        let x = i64::from(center.x) + i64::from(dx);
        let y = i64::from(center.y) + i64::from(dy);
        if i64::from(i32::MIN) <= x
            && x <= i64::from(i32::MAX)
            && i64::from(i32::MIN) <= y
            && y <= i64::from(i32::MAX)
        {
            pixels.push((x as i32, y as i32));
        }
    }
    pixels_to_runs(&pixels, clip)
}

/// Flood fill over a canvas bitmask (4- or 8-connected, or global when
/// `contiguous == false`).
///
/// `allowed` restricts which pixels may be visited (canvas ∩ selection);
/// `matches` decides whether a pixel has the seed value (tolerance/colour
/// comparison lives in the caller). Returns the set of matched pixels.
pub fn flood_fill_mask(
    width: u32,
    height: u32,
    start: (u32, u32),
    allowed: &BitMask,
    contiguous: bool,
    connectivity: u8,
    matches: &dyn Fn(u32, u32) -> bool,
) -> BitMask {
    let mut result = BitMask::new(width, height);
    if width == 0 || height == 0 || allowed.width() != width || allowed.height() != height {
        return result;
    }
    let (sx, sy) = start;
    if sx >= width || sy >= height || !allowed.get(sx, sy) || !matches(sx, sy) {
        return result;
    }
    if !contiguous {
        for y in 0..height {
            for x in 0..width {
                if allowed.get(x, y) && matches(x, y) {
                    result.set(x, y, true);
                }
            }
        }
        return result;
    }
    let diagonal = connectivity == 8;
    let mut queue: VecDeque<(u32, u32)> = VecDeque::new();
    result.set(sx, sy, true);
    queue.push_back((sx, sy));
    while let Some((x, y)) = queue.pop_front() {
        let _mut = 0;
        let visit = |nx: i64, ny: i64, result: &mut BitMask, queue: &mut VecDeque<(u32, u32)>| {
            if nx < 0 || ny < 0 || nx >= i64::from(width) || ny >= i64::from(height) {
                return;
            }
            let (nx, ny) = (nx as u32, ny as u32);
            if result.get(nx, ny) || !allowed.get(nx, ny) || !matches(nx, ny) {
                return;
            }
            result.set(nx, ny, true);
            queue.push_back((nx, ny));
        };
        let (xi, yi) = (i64::from(x), i64::from(y));
        visit(xi - 1, yi, &mut result, &mut queue);
        visit(xi + 1, yi, &mut result, &mut queue);
        visit(xi, yi - 1, &mut result, &mut queue);
        visit(xi, yi + 1, &mut result, &mut queue);
        if diagonal {
            visit(xi - 1, yi - 1, &mut result, &mut queue);
            visit(xi + 1, yi - 1, &mut result, &mut queue);
            visit(xi - 1, yi + 1, &mut result, &mut queue);
            visit(xi + 1, yi + 1, &mut result, &mut queue);
        }
    }
    result
}
