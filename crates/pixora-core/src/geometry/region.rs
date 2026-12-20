//! Normalized regions: sets of disjoint half-open rectangles.
//!
//! Regions are used for dirty areas, invalidation and selection bounds.
//! Operations are exact and deterministic; results are normalized: rectangles
//! are non-empty, pairwise non-overlapping, sorted by `(y0, x0)` and merged
//! horizontally/vertically where possible.

use std::collections::BTreeMap;

use super::rect::{IntRect, Rect};

/// A normalized set of disjoint half-open integer rectangles.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Region {
    rects: Vec<IntRect>,
}

impl Region {
    /// Empty region.
    pub fn empty() -> Self {
        Self { rects: Vec::new() }
    }

    /// Region containing a single API rectangle (empty rectangles are ignored).
    pub fn from_rect(rect: Rect) -> Self {
        match rect.to_int_rect() {
            Some(int_rect) => Self::from_int_rect(int_rect),
            None => Self::empty(),
        }
    }

    /// Region containing a single internal rectangle.
    pub fn from_int_rect(rect: IntRect) -> Self {
        Self { rects: vec![rect] }
    }

    /// Region equal to the union of the given API rectangles.
    pub fn from_rects(rects: impl IntoIterator<Item = Rect>) -> Self {
        Self::from_int_rects(rects.into_iter().filter_map(|rect| rect.to_int_rect()))
    }

    /// Region equal to the union of the given internal rectangles.
    pub fn from_int_rects(rects: impl IntoIterator<Item = IntRect>) -> Self {
        let mut accumulated: Vec<IntRect> = Vec::new();
        for rect in rects {
            accumulated = combine(&accumulated, &[rect], |a, b| a || b);
        }
        Self { rects: accumulated }
    }

    /// Returns `true` if the region contains no pixels.
    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    /// Normalized rectangles, sorted by `(y0, x0)`.
    pub fn rects(&self) -> &[IntRect] {
        &self.rects
    }

    /// Smallest rectangle containing the whole region.
    pub fn bounds(&self) -> Option<IntRect> {
        let first = self.rects.first()?;
        let mut bounds = *first;
        for rect in &self.rects[1..] {
            bounds = bounds.union(rect);
        }
        Some(bounds)
    }

    /// Total area in pixels.
    pub fn area(&self) -> u128 {
        self.rects.iter().map(IntRect::area).sum()
    }

    /// Tests whether pixel `(x, y)` belongs to the region.
    pub fn contains(&self, x: i64, y: i64) -> bool {
        self.rects.iter().any(|rect| rect.contains(x, y))
    }

    /// Tests whether the region has any intersection with `other`.
    pub fn intersects(&self, other: &Region) -> bool {
        self.rects
            .iter()
            .any(|a| other.rects.iter().any(|b| a.intersects(b)))
    }

    /// Union with another region.
    pub fn union(&self, other: &Region) -> Region {
        Region {
            rects: combine(&self.rects, &other.rects, |a, b| a || b),
        }
    }

    /// Union with a single rectangle.
    pub fn union_rect(&self, rect: IntRect) -> Region {
        Region {
            rects: combine(&self.rects, &[rect], |a, b| a || b),
        }
    }

    /// Intersection with another region.
    pub fn intersect(&self, other: &Region) -> Region {
        Region {
            rects: combine(&self.rects, &other.rects, |a, b| a && b),
        }
    }

    /// Clips the region to `rect` (equivalent to intersection with that rectangle).
    pub fn clip(&self, rect: IntRect) -> Region {
        Region {
            rects: combine(&self.rects, &[rect], |a, b| a && b),
        }
    }

    /// Difference `self \ other`.
    pub fn subtract(&self, other: &Region) -> Region {
        Region {
            rects: combine(&self.rects, &other.rects, |a, b| a && !b),
        }
    }

    /// Difference with a single rectangle.
    pub fn subtract_rect(&self, rect: IntRect) -> Region {
        Region {
            rects: combine(&self.rects, &[rect], |a, b| a && !b),
        }
    }

    /// Translates the region, returning `None` on `i64` overflow.
    pub fn translate(&self, dx: i64, dy: i64) -> Option<Region> {
        let mut out = Vec::with_capacity(self.rects.len());
        for rect in &self.rects {
            out.push(rect.translate(dx, dy)?);
        }
        Some(Region { rects: out })
    }

    /// Validates normalization invariants (used by tests and diagnostics).
    pub fn is_normalized(&self) -> bool {
        for (idx, rect) in self.rects.iter().enumerate() {
            if rect.x0 >= rect.x1 || rect.y0 >= rect.y1 {
                return false;
            }
            if idx > 0 {
                let prev = &self.rects[idx - 1];
                if (prev.y0, prev.x0) > (rect.y0, rect.x0) {
                    return false;
                }
                for other in &self.rects[..idx] {
                    if other.intersects(rect) {
                        return false;
                    }
                }
            }
        }
        true
    }
}

impl From<Rect> for Region {
    fn from(value: Rect) -> Self {
        Region::from_rect(value)
    }
}

impl From<IntRect> for Region {
    fn from(value: IntRect) -> Self {
        Region::from_int_rect(value)
    }
}

/// Boolean combination over coordinate-compressed grids, followed by
/// horizontal and vertical merging into normalized rectangles.
fn combine(a: &[IntRect], b: &[IntRect], op: impl Fn(bool, bool) -> bool) -> Vec<IntRect> {
    if a.is_empty() && (b.is_empty() || !op(false, true)) {
        return Vec::new();
    }
    if b.is_empty() && (a.is_empty() || !op(true, false)) {
        return Vec::new();
    }

    let mut xs: Vec<i64> = Vec::with_capacity((a.len() + b.len()) * 2);
    let mut ys: Vec<i64> = Vec::with_capacity((a.len() + b.len()) * 2);
    for rect in a.iter().chain(b.iter()) {
        xs.push(rect.x0);
        xs.push(rect.x1);
        ys.push(rect.y0);
        ys.push(rect.y1);
    }
    xs.sort_unstable();
    xs.dedup();
    ys.sort_unstable();
    ys.dedup();
    if xs.len() < 2 || ys.len() < 2 {
        return Vec::new();
    }
    let nx = xs.len() - 1;
    let ny = ys.len() - 1;

    let mut flags = vec![0u8; nx * ny];
    mark(&mut flags, &xs, &ys, nx, ny, a, 1);
    mark(&mut flags, &xs, &ys, nx, ny, b, 2);

    let mut out: Vec<IntRect> = Vec::new();
    let mut active: BTreeMap<(i64, i64), IntRect> = BTreeMap::new();

    for j in 0..ny {
        let y0 = ys[j];
        let y1 = ys[j + 1];

        // Horizontal runs of true cells in row `j`.
        let mut runs: Vec<(i64, i64)> = Vec::new();
        let mut i = 0usize;
        while i < nx {
            let covered = op(flags[j * nx + i] & 1 != 0, flags[j * nx + i] & 2 != 0);
            if !covered {
                i += 1;
                continue;
            }
            let start = i;
            while i < nx && op(flags[j * nx + i] & 1 != 0, flags[j * nx + i] & 2 != 0) {
                i += 1;
            }
            runs.push((xs[start], xs[i]));
        }

        // Extend rectangles that continue from the previous row with the same x-range.
        let mut next_active: BTreeMap<(i64, i64), IntRect> = BTreeMap::new();
        for (x0, x1) in runs {
            if let Some(mut rect) = active.remove(&(x0, x1)) {
                rect.y1 = y1;
                next_active.insert((x0, x1), rect);
            } else {
                next_active.insert((x0, x1), IntRect { x0, y0, x1, y1 });
            }
        }
        // Any remaining active rectangles ended on the previous row.
        for (_, rect) in active {
            out.push(rect);
        }
        active = next_active;
    }
    for (_, rect) in active {
        out.push(rect);
    }

    out.sort_by_key(|rect| (rect.y0, rect.x0));
    out
}

fn mark(flags: &mut [u8], xs: &[i64], ys: &[i64], nx: usize, ny: usize, rects: &[IntRect], bit: u8) {
    for rect in rects {
        let Ok(i0) = xs.binary_search(&rect.x0) else {
            continue;
        };
        let Ok(i1) = xs.binary_search(&rect.x1) else {
            continue;
        };
        let Ok(j0) = ys.binary_search(&rect.y0) else {
            continue;
        };
        let Ok(j1) = ys.binary_search(&rect.y1) else {
            continue;
        };
        for j in j0..j1.min(ny) {
            for i in i0..i1.min(nx) {
                flags[j * nx + i] |= bit;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ir(x0: i64, y0: i64, x1: i64, y1: i64) -> IntRect {
        IntRect::new(x0, y0, x1, y1).unwrap()
    }

    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }

        fn range(&mut self, min: i64, max_exclusive: i64) -> i64 {
            min + (self.next() % (max_exclusive - min) as u64) as i64
        }

        fn rect(&mut self) -> IntRect {
            loop {
                let x0 = self.range(-6, 8);
                let y0 = self.range(-6, 8);
                let x1 = x0 + 1 + self.range(0, 6);
                let y1 = y0 + 1 + self.range(0, 6);
                if let Some(rect) = IntRect::new(x0, y0, x1, y1) {
                    return rect;
                }
            }
        }
    }

    #[test]
    fn empty_region_behaviour() {
        let empty = Region::empty();
        assert!(empty.is_empty());
        assert_eq!(empty.bounds(), None);
        assert_eq!(empty.area(), 0);
        assert!(!empty.contains(0, 0));
        assert!(!empty.intersects(&Region::from_int_rect(ir(0, 0, 1, 1))));
        assert!(empty.is_normalized());

        let r = Region::from_int_rect(ir(0, 0, 2, 2));
        assert_eq!(empty.union(&r), r);
        assert_eq!(r.union(&empty), r);
        assert_eq!(empty.intersect(&r), empty);
        assert_eq!(empty.subtract(&r), empty);
        assert_eq!(r.subtract(&empty), r);
        assert_eq!(r.subtract(&r), empty);
        assert_eq!(empty.clip(ir(0, 0, 5, 5)), empty);
        assert_eq!(r.clip(ir(2, 0, 3, 1)), empty);
    }

    #[test]
    fn rect_conversion_and_bounds() {
        let region = Region::from_rect(Rect::new(-1, 2, 3, 4));
        assert_eq!(region.rects(), &[ir(-1, 2, 2, 6)]);
        assert_eq!(region.bounds(), Some(ir(-1, 2, 2, 6)));
        assert_eq!(region.area(), 12);
        assert!(region.contains(-1, 2));
        assert!(region.contains(1, 5));
        assert!(!region.contains(2, 5));
        assert!(!region.contains(-2, 2));
        assert!(Region::from_rect(Rect::new(0, 0, 0, 10)).is_empty());

        let mut region = Region::from_rects([
            Rect::new(0, 0, 2, 2),
            Rect::new(1, 1, 2, 2),
            Rect::new(10, 10, 2, 2),
            Rect::new(0, 0, 0, 0),
        ]);
        assert!(region.is_normalized());
        assert_eq!(region.bounds(), Some(ir(0, 0, 12, 12)));
        assert_eq!(region.area(), 4 + 4 + 4 - 1);
        region = region.union_rect(ir(2, 0, 10, 1));
        assert!(region.is_normalized());
    }

    #[test]
    fn merges_adjacent_rectangles_deterministically() {
        let row = Region::from_int_rects([ir(0, 0, 1, 2), ir(1, 0, 2, 2), ir(2, 0, 3, 2)]);
        assert_eq!(row.rects(), &[ir(0, 0, 3, 2)]);

        let column = Region::from_int_rects([ir(0, 0, 2, 1), ir(0, 1, 2, 2), ir(0, 2, 2, 3)]);
        assert_eq!(column.rects(), &[ir(0, 0, 2, 3)]);

        // L-shape: two rectangles remain, merged per row.
        let l = Region::from_int_rects([ir(0, 0, 2, 1), ir(0, 1, 1, 2)]);
        assert_eq!(l.rects(), &[ir(0, 0, 2, 1), ir(0, 1, 1, 2)]);
        assert!(l.is_normalized());
    }

    #[test]
    fn boolean_operations_on_known_shapes() {
        let a = Region::from_int_rect(ir(0, 0, 4, 4));
        let b = Region::from_int_rect(ir(2, 2, 6, 6));
        let union = a.union(&b);
        assert!(union.is_normalized());
        assert_eq!(union.area(), 16 + 16 - 4);
        assert_eq!(union.rects(), &[ir(0, 0, 4, 2), ir(0, 2, 6, 4), ir(2, 4, 6, 6)]);

        let inter = a.intersect(&b);
        assert_eq!(inter.rects(), &[ir(2, 2, 4, 4)]);
        assert!(a.intersects(&b));

        let left = a.subtract(&b);
        assert!(left.is_normalized());
        assert_eq!(left.area(), 12);
        assert!(!left.contains(2, 2));
        assert!(left.contains(1, 3));
        assert!(left.contains(3, 1));
    }

    #[test]
    fn translate_and_clip() {
        let r = Region::from_int_rects([ir(0, 0, 2, 2), ir(4, 0, 5, 1)]);
        let moved = r.translate(3, -1).unwrap();
        assert_eq!(moved.rects(), &[ir(3, -1, 5, 1), ir(7, -1, 8, 0)]);
        assert_eq!(moved.translate(-3, 1).unwrap(), r);
        let clipped = r.clip(ir(1, 0, 5, 1));
        assert_eq!(clipped.rects(), &[ir(1, 0, 2, 1), ir(4, 0, 5, 1)]);
        assert_eq!(
            Region::from_int_rect(ir(i64::MAX - 1, 0, i64::MAX, 1)).translate(1, 0),
            None
        );
    }

    #[test]
    fn property_matches_point_oracle_on_random_rects() {
        let mut rng = Lcg(0x5EED_1234_ABCD_9876);
        for _ in 0..120 {
            let a_rects: Vec<IntRect> = (0..rng.range(1, 5)).map(|_| rng.rect()).collect();
            let b_rects: Vec<IntRect> = (0..rng.range(0, 5)).map(|_| rng.rect()).collect();
            let a = Region::from_int_rects(a_rects.iter().copied());
            let b = Region::from_int_rects(b_rects.iter().copied());
            assert!(a.is_normalized());
            assert!(b.is_normalized());

            let union = a.union(&b);
            let inter = a.intersect(&b);
            let diff = a.subtract(&b);
            assert!(union.is_normalized());
            assert!(inter.is_normalized());
            assert!(diff.is_normalized());

            let a_area: u128 = a.rects().iter().map(IntRect::area).sum();
            let b_area: u128 = b.rects().iter().map(IntRect::area).sum();
            let i_area: u128 = inter.rects().iter().map(IntRect::area).sum();
            assert_eq!(union.area(), a_area + b_area - i_area);
            assert_eq!(diff.area(), a_area - i_area);

            for y in -8..16 {
                for x in -8..16 {
                    let in_a = a_rects.iter().any(|r| r.contains(x, y));
                    let in_b = b_rects.iter().any(|r| r.contains(x, y));
                    assert_eq!(a.contains(x, y), in_a, "a containment at ({x},{y})");
                    assert_eq!(union.contains(x, y), in_a || in_b);
                    assert_eq!(inter.contains(x, y), in_a && in_b);
                    assert_eq!(diff.contains(x, y), in_a && !in_b);
                }
            }
        }
    }
}
