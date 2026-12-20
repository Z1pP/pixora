//! Color management: RGBA8, `ColorValue`, palettes, canonical blend math and quantization.

pub mod blend;
pub mod format;
pub mod math;
pub mod palette;
pub mod quantize;
pub mod rgba;

pub use blend::{blend_rgb, composite_pixel, effective_opacity, onion_tint, BlendMode};
pub use format::{gray_to_rgba, rgba_to_gray, ColorMode, PixelFormat, PixelValue};
pub use math::{clamp8, lerp8, luma601, mul8};
pub use palette::{
    color_distance_sq, indexed_to_rgba, nearest_index_in_slice, rgba_to_index, validate_palette,
    validate_palette_set, ColorMapper, Palette, PaletteEntry, PaletteSet, DEFAULT_COLOR_MAPPER_CACHE,
    MAX_INDEXED_PALETTE_ENTRIES,
};
pub use quantize::{median_cut, quantize_pixels, QuantizeReport, QuantizeResult};
pub use rgba::{ColorValue, Rgba8};
