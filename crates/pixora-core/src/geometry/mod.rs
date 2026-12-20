//! Integer geometry: points, API rectangles, internal half-open rectangles,
//! normalized regions and dense bit masks.

pub mod bitmask;
pub mod rect;

pub mod region;

pub use bitmask::BitMask;
pub use rect::{IntRect, Point, Rect};
pub use region::Region;
