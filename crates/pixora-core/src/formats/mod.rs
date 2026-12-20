//! File Format Engine (P6): compression/checksums, PNG, `.pixora` container,
//! palette codecs, sprite sheets, GIF and ASE adapters. All modules are
//! dependency-free and work on byte slices / document snapshots.

pub mod ase;
pub mod compression;
pub mod gif;
pub mod palette_codecs;
pub mod pixora;
pub mod png;
pub mod spritesheet;
