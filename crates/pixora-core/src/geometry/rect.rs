//! Integer geometry primitives: points, API rectangles and half-open internal rectangles.

use crate::util::json::{JsonValue, ToJson};

/// A pixel coordinate or offset in canvas space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Point {
    /// X coordinate.
    pub x: i32,
    /// Y coordinate.
    pub y: i32,
}

impl Point {
    /// Creates a point.
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    /// Offsets the point, returning `None` on `i32` overflow.
    pub fn offset(self, dx: i32, dy: i32) -> Option<Self> {
        let x = i64::from(self.x) + i64::from(dx);
        let y = i64::from(self.y) + i64::from(dy);
        Some(Self {
            x: i32::try_from(x).ok()?,
            y: i32::try_from(y).ok()?,
        })
    }
}

impl ToJson for Point {
    fn to_json(&self) -> JsonValue {
        JsonValue::object([("x", self.x.into()), ("y", self.y.into())])
    }
}

/// API rectangle: `{ x, y, width, height }` with unsigned dimensions.
///
/// A rectangle with zero width or height is empty. Geometry operations never
/// assume that the rectangle lies inside a canvas; clipping is an explicit step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rect {
    /// Left coordinate (inclusive).
    pub x: i32,
    /// Top coordinate (inclusive).
    pub y: i32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl Rect {
    /// Creates a rectangle.
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self { x, y, width, height }
    }

    /// Returns `true` when width or height is zero.
    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Left edge as `i64`.
    pub const fn x0(&self) -> i64 {
        self.x as i64
    }

    /// Top edge as `i64`.
    pub const fn y0(&self) -> i64 {
        self.y as i64
    }

    /// Exclusive right edge as `i64`.
    pub const fn x1(&self) -> i64 {
        self.x as i64 + self.width as i64
    }

    /// Exclusive bottom edge as `i64`.
    pub const fn y1(&self) -> i64 {
        self.y as i64 + self.height as i64
    }

    /// Area in pixels (`0` for an empty rectangle).
    pub fn area(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    /// Tests whether the pixel `(x, y)` is inside this rectangle.
    pub fn contains(&self, x: i64, y: i64) -> bool {
        x >= self.x0() && x < self.x1() && y >= self.y0() && y < self.y1()
    }

    /// Converts to a half-open [`IntRect`]; returns `None` if the rectangle is empty.
    pub fn to_int_rect(&self) -> Option<IntRect> {
        IntRect::new(self.x0(), self.y0(), self.x1(), self.y1())
    }

    /// Intersection of two rectangles, if non-empty.
    pub fn intersection(&self, other: &Rect) -> Option<Rect> {
        let a = self.to_int_rect()?;
        let b = other.to_int_rect()?;
        a.intersection(&b)?.to_rect()
    }

    /// Smallest bounding rectangle containing both rectangles.
    ///
    /// Returns `None` if either rectangle is empty or the result does not fit
    /// the API `Rect` coordinate ranges.
    pub fn union(&self, other: &Rect) -> Option<Rect> {
        let a = self.to_int_rect()?;
        let b = other.to_int_rect()?;
        a.union(&b).to_rect()
    }

    /// Translates the rectangle, returning `None` on coordinate overflow.
    pub fn translate(&self, dx: i32, dy: i32) -> Option<Rect> {
        let x = i64::from(self.x) + i64::from(dx);
        let y = i64::from(self.y) + i64::from(dy);
        Some(Rect {
            x: i32::try_from(x).ok()?,
            y: i32::try_from(y).ok()?,
            width: self.width,
            height: self.height,
        })
    }
}

impl ToJson for Rect {
    fn to_json(&self) -> JsonValue {
        JsonValue::object([
            ("x", self.x.into()),
            ("y", self.y.into()),
            ("width", self.width.into()),
            ("height", self.height.into()),
        ])
    }
}

/// Half-open integer rectangle `[x0, x1) × [y0, y1)` used internally for
/// regions, clipping and dirty areas. Always non-empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct IntRect {
    /// Left edge (inclusive).
    pub x0: i64,
    /// Top edge (inclusive).
    pub y0: i64,
    /// Right edge (exclusive).
    pub x1: i64,
    /// Bottom edge (exclusive).
    pub y1: i64,
}

impl IntRect {
    /// Creates a half-open rectangle if it has positive width and height.
    pub const fn new(x0: i64, y0: i64, x1: i64, y1: i64) -> Option<Self> {
        if x0 < x1 && y0 < y1 {
            Some(Self { x0, y0, x1, y1 })
        } else {
            None
        }
    }

    /// Width in pixels.
    pub const fn width(&self) -> i64 {
        self.x1 - self.x0
    }

    /// Height in pixels.
    pub const fn height(&self) -> i64 {
        self.y1 - self.y0
    }

    /// Area in pixels as `u128` (cannot overflow for any `i64` coordinates).
    pub fn area(&self) -> u128 {
        (self.width() as u128) * (self.height() as u128)
    }

    /// Tests whether `(x, y)` is inside the half-open rectangle.
    pub const fn contains(&self, x: i64, y: i64) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }

    /// Tests whether two rectangles overlap.
    pub const fn intersects(&self, other: &IntRect) -> bool {
        self.x0 < other.x1 && other.x0 < self.x1 && self.y0 < other.y1 && other.y0 < self.y1
    }

    /// Intersection, if non-empty.
    pub const fn intersection(&self, other: &IntRect) -> Option<IntRect> {
        let x0 = if self.x0 > other.x0 { self.x0 } else { other.x0 };
        let y0 = if self.y0 > other.y0 { self.y0 } else { other.y0 };
        let x1 = if self.x1 < other.x1 { self.x1 } else { other.x1 };
        let y1 = if self.y1 < other.y1 { self.y1 } else { other.y1 };
        IntRect::new(x0, y0, x1, y1)
    }

    /// Smallest rectangle containing both rectangles.
    pub fn union(&self, other: &IntRect) -> IntRect {
        IntRect {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    /// Translates the rectangle, returning `None` on `i64` overflow.
    pub fn translate(&self, dx: i64, dy: i64) -> Option<IntRect> {
        let rect = IntRect {
            x0: self.x0.checked_add(dx)?,
            y0: self.y0.checked_add(dy)?,
            x1: self.x1.checked_add(dx)?,
            y1: self.y1.checked_add(dy)?,
        };
        // Adding the same delta keeps x0 < x1 and y0 < y1, but keep the check defensive.
        let _ = IntRect::new(rect.x0, rect.y0, rect.x1, rect.y1)?;
        Some(rect)
    }

    /// Converts to an API [`Rect`] when coordinates fit.
    pub fn to_rect(&self) -> Option<Rect> {
        Some(Rect {
            x: i32::try_from(self.x0).ok()?,
            y: i32::try_from(self.y0).ok()?,
            width: u32::try_from(self.width()).ok()?,
            height: u32::try_from(self.height()).ok()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_offsets_and_overflow() {
        let p = Point::new(10, -5);
        assert_eq!(p.offset(5, 7), Some(Point::new(15, 2)));
        assert_eq!(p.offset(i32::MAX, 0), None);
        assert_eq!(p.offset(0, i32::MIN), None);
        assert_eq!(p.to_json().to_json_string(), r#"{"x":10,"y":-5}"#);
    }

    #[test]
    fn rect_basics_and_contains() {
        let r = Rect::new(-2, 3, 4, 2);
        assert!(!r.is_empty());
        assert_eq!((r.x0(), r.y0(), r.x1(), r.y1()), (-2, 3, 2, 5));
        assert_eq!(r.area(), 8);
        assert!(r.contains(-2, 3));
        assert!(r.contains(1, 4));
        assert!(!r.contains(2, 4));
        assert!(!r.contains(-3, 3));
        assert!(!r.contains(-2, 5));
        let empty = Rect::new(0, 0, 0, 5);
        assert!(empty.is_empty());
        assert_eq!(empty.area(), 0);
        assert!(!empty.contains(0, 0));
        assert!(empty.to_int_rect().is_none());
        assert_eq!(
            r.to_json().to_json_string(),
            r#"{"height":2,"width":4,"x":-2,"y":3}"#
        );
    }

    #[test]
    fn rect_intersection_union_translate() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(5, 5, 10, 10);
        assert_eq!(a.intersection(&b), Some(Rect::new(5, 5, 5, 5)));
        assert_eq!(a.union(&b), Some(Rect::new(0, 0, 15, 15)));
        assert_eq!(a.intersection(&Rect::new(10, 0, 5, 5)), None);
        assert_eq!(a.union(&Rect::new(0, 0, 0, 0)), None);
        assert_eq!(a.translate(3, -4), Some(Rect::new(3, -4, 10, 10)));
        assert_eq!(Rect::new(i32::MAX, 0, 1, 1).translate(1, 0), None);
        let huge = Rect::new(i32::MAX - 1, 0, 10, 1);
        assert_eq!(huge.intersection(&Rect::new(0, 0, 1, 1)), None);
        // The union spans 2^32 pixels, which does not fit `u32` width.
        assert_eq!(
            Rect::new(i32::MAX, 0, 1, 1).union(&Rect::new(i32::MIN, 0, 1, 1)),
            None
        );
        // A union that still fits the `Rect` ranges is returned even across the sign boundary.
        assert_eq!(
            Rect::new(-5, 0, 2, 1).union(&Rect::new(0, 0, 1, 1)),
            Some(Rect::new(-5, 0, 6, 1))
        );
    }

    #[test]
    fn int_rect_operations() {
        assert!(IntRect::new(0, 0, 0, 1).is_none());
        assert!(IntRect::new(1, 0, 0, 1).is_none());
        let a = IntRect::new(0, 0, 4, 4).unwrap();
        let b = IntRect::new(2, 2, 6, 3).unwrap();
        assert!(a.intersects(&b));
        assert_eq!(a.intersection(&b), IntRect::new(2, 2, 4, 3));
        assert_eq!(a.union(&b), IntRect::new(0, 0, 6, 4).unwrap());
        assert_eq!(a.area(), 16);
        assert!(a.contains(3, 3));
        assert!(!a.contains(4, 3));
        assert_eq!(a.translate(1, -1), IntRect::new(1, -1, 5, 3));
        assert_eq!(
            IntRect::new(i64::MAX - 1, 0, i64::MAX, 1)
                .unwrap()
                .translate(1, 0),
            None
        );
        assert_eq!(a.to_rect(), Some(Rect::new(0, 0, 4, 4)));
        assert_eq!(
            IntRect::new(-1, 0, 1, 1).unwrap().to_rect(),
            Some(Rect::new(-1, 0, 2, 1))
        );
        assert_eq!(
            IntRect::new(i64::from(i32::MAX), 0, i64::from(i32::MAX) + 1, 1)
                .unwrap()
                .to_rect(),
            Some(Rect::new(i32::MAX, 0, 1, 1))
        );
        assert_eq!(
            IntRect::new(i64::from(i32::MAX) + 1, 0, i64::from(i32::MAX) + 2, 1)
                .unwrap()
                .to_rect(),
            None
        );
        assert!(!a.intersects(&IntRect::new(4, 0, 5, 4).unwrap()));
    }
}
