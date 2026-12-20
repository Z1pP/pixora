//! Document palettes, palette-set rules, index mapping and the LRU color mapper.

use std::collections::{BTreeMap, VecDeque};

use crate::util::{CoreError, CoreResult, ErrorCode, FrameId, JsonValue, PaletteId};

use super::format::ColorMode;
use super::rgba::Rgba8;

/// Maximum entries in an indexed palette (indices are 8-bit).
pub const MAX_INDEXED_PALETTE_ENTRIES: usize = 256;
/// Default capacity of the [`ColorMapper`] LRU cache.
pub const DEFAULT_COLOR_MAPPER_CACHE: usize = 512;

/// One palette entry: RGBA color and optional name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteEntry {
    /// Entry color (alpha may be < 255; `transparent_index` takes priority).
    pub color: Rgba8,
    /// Optional display name.
    pub name: Option<String>,
}

impl PaletteEntry {
    /// Creates an unnamed entry.
    pub fn new(color: Rgba8) -> Self {
        Self { color, name: None }
    }

    /// Creates a named entry.
    pub fn named(color: Rgba8, name: impl Into<String>) -> Self {
        Self {
            color,
            name: Some(name.into()),
        }
    }
}

/// A palette valid from `frame_id` onward.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    /// Palette identifier (`pal_...`).
    pub id: PaletteId,
    /// First frame to which this palette applies.
    pub frame_id: FrameId,
    /// Ordered entries (index = position).
    pub entries: Vec<PaletteEntry>,
    /// Optional palette name.
    pub name: Option<String>,
    /// Optional source annotation.
    pub source: Option<String>,
    /// Index treated as transparent (required for indexed documents).
    pub transparent_index: Option<u8>,
}

impl Palette {
    /// Creates a palette.
    pub fn new(
        id: PaletteId,
        frame_id: FrameId,
        entries: Vec<PaletteEntry>,
        transparent_index: Option<u8>,
    ) -> Self {
        Self {
            id,
            frame_id,
            entries,
            name: None,
            source: None,
            transparent_index,
        }
    }

    /// Raw RGBA colors of all entries.
    pub fn colors(&self) -> Vec<Rgba8> {
        self.entries.iter().map(|entry| entry.color).collect()
    }

    /// Returns `true` if `index` is the palette's transparent index.
    pub fn is_transparent(&self, index: u8) -> bool {
        self.transparent_index == Some(index)
    }
}

/// All palettes of a document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaletteSet {
    /// Palettes in deterministic order.
    pub palettes: Vec<Palette>,
    /// Optional active-palette hint (runtime/context preference).
    pub active_palette_id: Option<PaletteId>,
}

impl PaletteSet {
    /// Creates an empty palette set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Palette with the given id.
    pub fn by_id(&self, id: &PaletteId) -> Option<&Palette> {
        self.palettes.iter().find(|palette| &palette.id == id)
    }

    /// Active palette for `frame_id`: the palette with the greatest frame
    /// position not after the requested frame.
    pub fn active_palette<'a>(&'a self, frame_ids: &[FrameId], frame_id: &FrameId) -> Option<&'a Palette> {
        let target_index = frame_ids.iter().position(|id| id == frame_id)?;
        let mut best: Option<(usize, &Palette)> = None;
        for palette in &self.palettes {
            let Some(palette_index) = frame_ids.iter().position(|id| id == &palette.frame_id) else {
                continue;
            };
            if palette_index <= target_index && best.is_none_or(|(best_idx, _)| palette_index > best_idx) {
                best = Some((palette_index, palette));
            }
        }
        best.map(|(_, palette)| palette)
    }
}

fn palette_error(message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::InvalidPalette, message)
}

fn with_path(error: CoreError, path: &str) -> CoreError {
    let mut details = error.details.unwrap_or_else(JsonValue::empty_object);
    details.insert("path", path.to_string());
    CoreError {
        details: Some(details),
        ..error
    }
}

/// Validates a single palette against the document color mode and policy limit.
pub fn validate_palette(palette: &Palette, color_mode: ColorMode, max_entries: u32) -> CoreResult<()> {
    let len = palette.entries.len();
    if len == 0 || len > max_entries as usize {
        return Err(palette_error(format!(
            "Palette {} must contain 1..={} entries, found {}",
            palette.id, max_entries, len
        ))
        .with_details(JsonValue::object([
            ("palette_id", palette.id.as_str().into()),
            ("limit", max_entries.into()),
            ("actual", (len as u64).into()),
        ])));
    }
    match color_mode {
        ColorMode::Indexed => {
            if len > MAX_INDEXED_PALETTE_ENTRIES {
                return Err(
                    palette_error(format!("Indexed palette {} exceeds 256 entries", palette.id))
                        .with_details(JsonValue::object([
                            ("palette_id", palette.id.as_str().into()),
                            ("actual", (len as u64).into()),
                        ])),
                );
            }
            match palette.transparent_index {
                Some(index) if usize::from(index) < len => {}
                Some(index) => {
                    return Err(CoreError::new(
                        ErrorCode::InvalidPaletteIndex,
                        format!(
                            "Palette {} transparent_index {} is out of range for {} entries",
                            palette.id, index, len
                        ),
                    )
                    .with_details(JsonValue::object([
                        ("palette_id", palette.id.as_str().into()),
                        ("palette_index", u64::from(index).into()),
                        ("entry_count", (len as u64).into()),
                    ])));
                }
                None => {
                    return Err(palette_error(format!(
                        "Indexed palette {} must define transparent_index",
                        palette.id
                    ))
                    .with_details(JsonValue::object([("palette_id", palette.id.as_str().into())])));
                }
            }
        }
        ColorMode::Rgba | ColorMode::Grayscale => {
            if palette.transparent_index.is_some() {
                return Err(CoreError::new(
                    ErrorCode::UnsupportedColorMode,
                    format!(
                        "Palette {} must not define transparent_index for {} documents",
                        palette.id,
                        color_mode.as_str()
                    ),
                )
                .with_details(JsonValue::object([("palette_id", palette.id.as_str().into())])));
            }
        }
    }
    Ok(())
}

/// Validates a palette set against the document frames and color mode.
pub fn validate_palette_set(
    set: &PaletteSet,
    frame_ids: &[FrameId],
    color_mode: ColorMode,
    max_entries: u32,
) -> CoreResult<()> {
    let mut ids = std::collections::BTreeSet::new();
    let mut frame_keys = std::collections::BTreeSet::new();
    for (position, palette) in set.palettes.iter().enumerate() {
        let path = format!("palettes[{position}]");
        if !ids.insert(palette.id.as_str().to_string()) {
            return Err(with_path(
                palette_error(format!("Duplicate palette id {}", palette.id)),
                &path,
            ));
        }
        if !frame_ids.contains(&palette.frame_id) {
            return Err(with_path(
                palette_error(format!(
                    "Palette {} references unknown frame {}",
                    palette.id, palette.frame_id
                )),
                &format!("{path}.frameId"),
            ));
        }
        if !frame_keys.insert(palette.frame_id.as_str().to_string()) {
            return Err(with_path(
                palette_error(format!(
                    "More than one palette is bound to frame {}",
                    palette.frame_id
                )),
                &format!("{path}.frameId"),
            ));
        }
        validate_palette(palette, color_mode, max_entries).map_err(|error| with_path(error, &path))?;
    }
    if let Some(active) = &set.active_palette_id {
        if !set.palettes.iter().any(|palette| &palette.id == active) {
            return Err(with_path(
                palette_error(format!("active_palette_id {} does not exist", active)),
                "activePaletteId",
            ));
        }
    }
    if color_mode == ColorMode::Indexed {
        if set.palettes.is_empty() {
            return Err(palette_error("Indexed documents require at least one palette"));
        }
        let Some(first_frame) = frame_ids.first() else {
            return Err(palette_error("Document has no frames for palette validation"));
        };
        if !set
            .palettes
            .iter()
            .any(|palette| &palette.frame_id == first_frame)
        {
            return Err(
                palette_error("Indexed documents require a palette bound to the first frame")
                    .with_details(JsonValue::object([("frame_id", first_frame.as_str().into())])),
            );
        }
    } else if set.palettes.is_empty() && set.active_palette_id.is_some() {
        return Err(palette_error(
            "active_palette_id is set but there are no palettes",
        ));
    }
    Ok(())
}

/// Resolves an index to RGBA using `transparent_index` and entry alpha.
///
/// `transparent_index` wins over the stored entry color. Out-of-range indices
/// resolve to transparent black.
pub fn indexed_to_rgba(index: u8, palette: &Palette) -> Rgba8 {
    if palette.transparent_index == Some(index) {
        return Rgba8::TRANSPARENT;
    }
    palette
        .entries
        .get(usize::from(index))
        .map(|entry| entry.color)
        .unwrap_or(Rgba8::TRANSPARENT)
}

/// Weighted squared RGBA distance: `2ΔR² + 4ΔG² + 3ΔB² + 4ΔA²`.
pub fn color_distance_sq(a: Rgba8, b: Rgba8) -> u64 {
    let dr = i64::from(a.r) - i64::from(b.r);
    let dg = i64::from(a.g) - i64::from(b.g);
    let db = i64::from(a.b) - i64::from(b.b);
    let da = i64::from(a.a) - i64::from(b.a);
    (2 * dr * dr + 4 * dg * dg + 3 * db * db + 4 * da * da) as u64
}

/// Finds the nearest color in `colors`: exact match first, otherwise minimum
/// weighted distance; ties resolve to the smaller index.
pub fn nearest_index_in_slice(rgba: Rgba8, colors: &[Rgba8]) -> Option<usize> {
    let first = colors.first()?;
    if let Some(exact) = colors.iter().position(|color| *color == rgba) {
        return Some(exact);
    }
    let mut best_index = 0usize;
    let mut best_distance = color_distance_sq(rgba, *first);
    for (index, color) in colors.iter().enumerate().skip(1) {
        let distance = color_distance_sq(rgba, *color);
        if distance < best_distance {
            best_distance = distance;
            best_index = index;
        }
    }
    Some(best_index)
}

/// Maps an RGBA color to an index in `palette`.
///
/// Rules (10_COLOR_MANAGEMENT.md §3.3):
/// 1. fully transparent color (`a == 0`) maps to `transparent_index` when defined;
/// 2. otherwise an exact `(R,G,B,A)` match wins (first index);
/// 3. otherwise the nearest color by weighted distance (ties → smaller index).
pub fn rgba_to_index(rgba: Rgba8, palette: &Palette) -> Option<u8> {
    if palette.entries.is_empty() {
        return None;
    }
    if rgba.a == 0 {
        if let Some(index) = palette.transparent_index {
            return Some(index);
        }
    }
    let colors: Vec<Rgba8> = palette.entries.iter().map(|entry| entry.color).collect();
    nearest_index_in_slice(rgba, &colors).map(|index| index as u8)
}

/// LRU-cached RGBA → palette-index mapper bound to one palette snapshot.
#[derive(Clone, Debug)]
pub struct ColorMapper {
    palette: Palette,
    cache: BTreeMap<Rgba8, u8>,
    lru: VecDeque<Rgba8>,
    capacity: usize,
    hits: u64,
    misses: u64,
}

impl ColorMapper {
    /// Creates a mapper with a bounded LRU cache (capacity 0 disables caching).
    pub fn new(palette: Palette, capacity: usize) -> Self {
        Self {
            palette,
            cache: BTreeMap::new(),
            lru: VecDeque::new(),
            capacity,
            hits: 0,
            misses: 0,
        }
    }

    /// Palette snapshot used by this mapper.
    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// Maps a color to an index using the cache.
    pub fn map(&mut self, rgba: Rgba8) -> Option<u8> {
        if let Some(&index) = self.cache.get(&rgba) {
            self.hits += 1;
            if let Some(position) = self.lru.iter().position(|key| *key == rgba) {
                self.lru.remove(position);
            }
            self.lru.push_back(rgba);
            return Some(index);
        }
        let index = rgba_to_index(rgba, &self.palette)?;
        self.misses += 1;
        if self.capacity > 0 {
            if self.cache.len() == self.capacity {
                if let Some(oldest) = self.lru.pop_front() {
                    self.cache.remove(&oldest);
                }
            }
            self.cache.insert(rgba, index);
            self.lru.push_back(rgba);
        }
        Some(index)
    }

    /// Cache hits.
    pub fn hits(&self) -> u64 {
        self.hits
    }

    /// Cache misses (successful computations).
    pub fn misses(&self) -> u64 {
        self.misses
    }

    /// Current cached entries.
    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }

    /// Cache capacity.
    pub fn capacity(&self) -> usize {
        self.capacity
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::{FrameId, PaletteId};

    fn pid(s: &str) -> PaletteId {
        PaletteId::parse(s).unwrap()
    }

    fn fid(s: &str) -> FrameId {
        FrameId::parse(s).unwrap()
    }

    fn pal(entries: &[Rgba8], transparent: Option<u8>) -> Palette {
        Palette::new(
            pid("pal_1"),
            fid("frm_1"),
            entries.iter().copied().map(PaletteEntry::new).collect(),
            transparent,
        )
    }

    #[test]
    fn weighted_distance_metric() {
        let base = Rgba8::new(0, 0, 0, 255);
        assert_eq!(color_distance_sq(base, base), 0);
        assert_eq!(color_distance_sq(base, Rgba8::new(1, 0, 0, 255)), 2);
        assert_eq!(color_distance_sq(base, Rgba8::new(0, 1, 0, 255)), 4);
        assert_eq!(color_distance_sq(base, Rgba8::new(0, 0, 1, 255)), 3);
        assert_eq!(color_distance_sq(base, Rgba8::new(0, 0, 0, 254)), 4);
        assert_eq!(
            color_distance_sq(Rgba8::new(255, 0, 0, 255), Rgba8::new(0, 0, 0, 255)),
            2 * 255 * 255
        );
    }

    #[test]
    fn nearest_index_exact_nearest_and_tie() {
        let colors = [
            Rgba8::opaque(0, 0, 0),
            Rgba8::opaque(10, 0, 0),
            Rgba8::opaque(20, 0, 0),
        ];
        assert_eq!(nearest_index_in_slice(Rgba8::opaque(20, 0, 0), &colors), Some(2));
        assert_eq!(nearest_index_in_slice(Rgba8::opaque(14, 0, 0), &colors), Some(1));
        // Exactly between index 1 (10) and index 2 (20): distances equal, smaller index wins.
        assert_eq!(nearest_index_in_slice(Rgba8::opaque(15, 0, 0), &colors), Some(1));
        // Between index 0 and 1 (5) → smaller index 0.
        assert_eq!(nearest_index_in_slice(Rgba8::opaque(5, 0, 0), &colors), Some(0));
        assert_eq!(nearest_index_in_slice(Rgba8::opaque(1, 1, 1), &[]), None);
    }

    #[test]
    fn palette_validation_rules() {
        let frames = vec![fid("frm_1"), fid("frm_2")];
        let indexed = pal(&[Rgba8::TRANSPARENT, Rgba8::opaque(10, 20, 30)], Some(0));
        validate_palette(&indexed, ColorMode::Indexed, 256).unwrap();
        validate_palette_set(
            &PaletteSet {
                palettes: vec![indexed.clone()],
                active_palette_id: Some(indexed.id.clone()),
            },
            &frames,
            ColorMode::Indexed,
            256,
        )
        .unwrap();

        // Indexed requires transparent_index in range.
        let no_transparent = pal(&[Rgba8::BLACK], None);
        assert_eq!(
            validate_palette(&no_transparent, ColorMode::Indexed, 256)
                .unwrap_err()
                .code,
            ErrorCode::InvalidPalette
        );
        let bad_transparent = pal(&[Rgba8::BLACK], Some(1));
        assert_eq!(
            validate_palette(&bad_transparent, ColorMode::Indexed, 256)
                .unwrap_err()
                .code,
            ErrorCode::InvalidPaletteIndex
        );

        // RGBA/grayscale must not define transparent_index.
        let rgba_with_ti = pal(&[Rgba8::BLACK], Some(0));
        assert_eq!(
            validate_palette(&rgba_with_ti, ColorMode::Rgba, 256)
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedColorMode
        );
        validate_palette(&pal(&[Rgba8::BLACK], None), ColorMode::Grayscale, 256).unwrap();
        // Empty palettes invalid.
        assert_eq!(
            validate_palette(&pal(&[], None), ColorMode::Rgba, 256)
                .unwrap_err()
                .code,
            ErrorCode::InvalidPalette
        );
        // Policy limit.
        let big: Vec<Rgba8> = (0..10).map(|i| Rgba8::opaque(i, 0, 0)).collect();
        assert_eq!(
            validate_palette(&pal(&big, None), ColorMode::Rgba, 5)
                .unwrap_err()
                .code,
            ErrorCode::InvalidPalette
        );

        // Set-level rules.
        let second = Palette::new(
            pid("pal_2"),
            fid("frm_2"),
            vec![PaletteEntry::new(Rgba8::BLACK)],
            None,
        );
        let duplicate_frame = PaletteSet {
            palettes: vec![
                pal(&[Rgba8::BLACK], None),
                Palette::new(
                    pid("pal_3"),
                    fid("frm_1"),
                    vec![PaletteEntry::new(Rgba8::WHITE)],
                    None,
                ),
            ],
            active_palette_id: None,
        };
        assert!(validate_palette_set(&duplicate_frame, &frames, ColorMode::Rgba, 256).is_err());
        let unknown_frame = PaletteSet {
            palettes: vec![Palette::new(
                pid("pal_4"),
                fid("frm_9"),
                vec![PaletteEntry::new(Rgba8::BLACK)],
                None,
            )],
            active_palette_id: None,
        };
        assert!(validate_palette_set(&unknown_frame, &frames, ColorMode::Rgba, 256).is_err());

        // Indexed must cover the first frame.
        let missing_first = PaletteSet {
            palettes: vec![second.clone()],
            active_palette_id: None,
        };
        assert!(validate_palette_set(&missing_first, &frames, ColorMode::Indexed, 256).is_err());
        // RGBA may have zero palettes, but active id then must be none.
        validate_palette_set(&PaletteSet::default(), &frames, ColorMode::Rgba, 256).unwrap();
        let bad_active = PaletteSet {
            palettes: vec![],
            active_palette_id: Some(pid("pal_x")),
        };
        assert!(validate_palette_set(&bad_active, &frames, ColorMode::Rgba, 256).is_err());
        // Active id must exist.
        let bad_active2 = PaletteSet {
            palettes: vec![second],
            active_palette_id: Some(pid("pal_x")),
        };
        assert!(validate_palette_set(&bad_active2, &frames, ColorMode::Rgba, 256).is_err());
    }

    #[test]
    fn active_palette_resolution_by_frame() {
        let frames = vec![fid("frm_1"), fid("frm_2"), fid("frm_3")];
        let p1 = Palette::new(
            pid("pal_1"),
            fid("frm_1"),
            vec![PaletteEntry::new(Rgba8::BLACK)],
            Some(0),
        );
        let p2 = Palette::new(
            pid("pal_2"),
            fid("frm_2"),
            vec![PaletteEntry::new(Rgba8::WHITE)],
            Some(0),
        );
        let set = PaletteSet {
            palettes: vec![p1.clone(), p2.clone()],
            active_palette_id: None,
        };
        assert_eq!(set.active_palette(&frames, &fid("frm_1")).unwrap().id, p1.id);
        assert_eq!(set.active_palette(&frames, &fid("frm_2")).unwrap().id, p2.id);
        assert_eq!(set.active_palette(&frames, &fid("frm_3")).unwrap().id, p2.id);
        assert!(set.active_palette(&frames, &fid("frm_9")).is_none());
        let only_second = PaletteSet {
            palettes: vec![p2.clone()],
            active_palette_id: None,
        };
        assert!(only_second.active_palette(&frames, &fid("frm_1")).is_none());
        assert_eq!(
            only_second.active_palette(&frames, &fid("frm_2")).unwrap().id,
            p2.id
        );
    }

    #[test]
    fn indexed_to_rgba_rules() {
        let palette = Palette::new(
            pid("pal_1"),
            fid("frm_1"),
            vec![
                PaletteEntry::new(Rgba8::opaque(255, 0, 0)),
                PaletteEntry::new(Rgba8::new(0, 255, 0, 128)),
                PaletteEntry::new(Rgba8::opaque(1, 2, 3)),
            ],
            Some(1),
        );
        assert_eq!(indexed_to_rgba(0, &palette), Rgba8::opaque(255, 0, 0));
        // transparent_index wins over its entry color.
        assert_eq!(indexed_to_rgba(1, &palette), Rgba8::TRANSPARENT);
        assert_eq!(indexed_to_rgba(2, &palette), Rgba8::opaque(1, 2, 3));
        assert_eq!(indexed_to_rgba(3, &palette), Rgba8::TRANSPARENT);

        // Entry alpha is preserved when index is not transparent_index.
        let palette2 = Palette::new(
            pid("pal_1"),
            fid("frm_1"),
            vec![
                PaletteEntry::new(Rgba8::TRANSPARENT),
                PaletteEntry::new(Rgba8::new(10, 20, 30, 0)),
            ],
            Some(0),
        );
        assert_eq!(indexed_to_rgba(1, &palette2), Rgba8::new(10, 20, 30, 0));
    }

    #[test]
    fn rgba_to_index_rules() {
        let palette = Palette::new(
            pid("pal_1"),
            fid("frm_1"),
            vec![
                PaletteEntry::new(Rgba8::opaque(10, 10, 10)),
                PaletteEntry::new(Rgba8::opaque(200, 0, 0)),
                PaletteEntry::new(Rgba8::opaque(10, 10, 10)), // duplicate color, first index wins
                PaletteEntry::new(Rgba8::opaque(0, 0, 200)),
                PaletteEntry::new(Rgba8::TRANSPARENT),
            ],
            Some(4),
        );
        // Alpha 0 always maps to transparent_index.
        assert_eq!(rgba_to_index(Rgba8::TRANSPARENT, &palette), Some(4));
        assert_eq!(rgba_to_index(Rgba8::new(123, 45, 67, 0), &palette), Some(4));
        // Exact match picks first occurrence (index 0, not duplicate index 2).
        assert_eq!(rgba_to_index(Rgba8::opaque(10, 10, 10), &palette), Some(0));
        assert_eq!(rgba_to_index(Rgba8::opaque(200, 0, 0), &palette), Some(1));
        // Nearest: (195, 0, 0) closer to red entry than any other.
        assert_eq!(rgba_to_index(Rgba8::opaque(195, 0, 0), &palette), Some(1));
        assert_eq!(rgba_to_index(Rgba8::opaque(0, 0, 195), &palette), Some(3));
        // Empty palette.
        assert_eq!(rgba_to_index(Rgba8::BLACK, &pal(&[], None)), None);
        // RGBA palette without transparent_index: alpha 0 falls through to exact/nearest.
        let palette2 = pal(&[Rgba8::opaque(0, 0, 0), Rgba8::opaque(255, 255, 255)], None);
        assert_eq!(rgba_to_index(Rgba8::TRANSPARENT, &palette2), Some(0));
    }

    #[test]
    fn color_mapper_cache_hits_misses_and_lru_eviction() {
        let palette = pal(
            &[
                Rgba8::opaque(0, 0, 0),
                Rgba8::opaque(100, 0, 0),
                Rgba8::opaque(200, 0, 0),
            ],
            Some(1),
        );
        let mut mapper = ColorMapper::new(palette, 2);
        assert_eq!(mapper.capacity(), 2);
        assert_eq!(mapper.map(Rgba8::opaque(100, 0, 0)), Some(1));
        assert_eq!((mapper.hits(), mapper.misses(), mapper.cache_len()), (0, 1, 1));
        assert_eq!(mapper.map(Rgba8::opaque(100, 0, 0)), Some(1));
        assert_eq!((mapper.hits(), mapper.misses(), mapper.cache_len()), (1, 1, 1));

        // Insert second entry, then touch the first to refresh it.
        assert_eq!(mapper.map(Rgba8::opaque(0, 0, 0)), Some(0));
        assert_eq!(mapper.map(Rgba8::opaque(100, 0, 0)), Some(1));
        assert_eq!(mapper.map(Rgba8::opaque(0, 0, 0)), Some(0));
        assert_eq!(mapper.cache_len(), 2);
        assert_eq!(mapper.hits(), 3);
        assert_eq!(mapper.misses(), 2);

        // Third distinct color evicts the least recently used (100,0,0).
        assert_eq!(mapper.map(Rgba8::opaque(200, 0, 0)), Some(2));
        assert_eq!(mapper.cache_len(), 2);
        assert_eq!(mapper.map(Rgba8::opaque(100, 0, 0)), Some(1)); // miss again
        assert_eq!(mapper.misses(), 4);
        assert_eq!(mapper.palette().transparent_index, Some(1));
        assert_eq!(mapper.palette().colors().len(), 3);
    }

    #[test]
    fn color_mapper_zero_capacity_disables_cache() {
        let palette = pal(&[Rgba8::opaque(0, 0, 0)], None);
        let mut mapper = ColorMapper::new(palette, 0);
        assert_eq!(mapper.map(Rgba8::opaque(0, 0, 0)), Some(0));
        assert_eq!(mapper.map(Rgba8::opaque(0, 0, 0)), Some(0));
        assert_eq!(mapper.cache_len(), 0);
        assert_eq!((mapper.hits(), mapper.misses()), (0, 2));
    }

    #[test]
    fn palette_entry_helpers() {
        let e = PaletteEntry::named(Rgba8::BLACK, "ink");
        assert_eq!(e.name.as_deref(), Some("ink"));
        assert_eq!(PaletteEntry::new(Rgba8::WHITE).name, None);
        let palette = pal(&[Rgba8::BLACK, Rgba8::WHITE], Some(0));
        assert!(palette.is_transparent(0));
        assert!(!palette.is_transparent(1));
        assert_eq!(palette.colors(), vec![Rgba8::BLACK, Rgba8::WHITE]);
        let set = PaletteSet {
            palettes: vec![palette.clone()],
            active_palette_id: None,
        };
        assert_eq!(set.by_id(&palette.id), Some(&palette));
        assert_eq!(set.by_id(&pid("pal_missing")), None);
    }
}
