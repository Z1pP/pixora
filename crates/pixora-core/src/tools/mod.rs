//! Reusable tool engine primitives: rasterization geometry, ink/brush
//! formulas, descriptors/registry and gesture session state.

pub mod geometry;
pub mod ink;
pub mod registry;
pub mod session;

pub use geometry::{
    brush_runs, ellipse_runs, flood_fill_mask, line_points, pixel_perfect_filter, pixels_to_runs,
    polygon_runs, rect_runs, snap_to_angle, PixelRun,
};
pub use ink::{
    erase_value, paint_value, rgba_within_tolerance, values_within_tolerance, Brush, BrushShape, Ink,
    MAX_BRUSH_SIZE,
};
pub use registry::{ToolDescriptor, ToolRegistry};
pub use session::{
    PointerEvent, PointerEventKind, ToolChangeSet, ToolPreview, ToolSession, ToolSessionState, ViewIntent,
};
