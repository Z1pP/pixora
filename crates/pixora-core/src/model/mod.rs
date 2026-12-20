//! Document model, invariants and P1 intermediate representation (`ModelIr`).

pub mod ir;
pub mod types;
pub mod validate;

pub use crate::color::{BlendMode, ColorMode, Palette, PaletteEntry, PaletteSet, PixelFormat, Rgba8};
pub use crate::pixel::CelContent;
pub use ir::{ContentDescriptor, ModelIr, DOCUMENT_FORMAT_VERSION};
pub use types::{
    Assets, BackgroundPreference, CanvasSpec, Cel, CelKey, ColorSpace, Document, DocumentMetadata,
    DocumentSettings, Frame, FrameTag, GridSpec, Layer, LayerFlags, LayerKind, PixelRatio, RgbColor,
    Selection, Sprite, TagDirection,
};
pub use validate::{validate_document, validate_sprite, TAG_NAME_MAX_LEN};
