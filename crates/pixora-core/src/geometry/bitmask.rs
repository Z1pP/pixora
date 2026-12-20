//! Dense 1-bit-per-pixel mask in canvas coordinates.
//!
//! Used for document selection and masked blits. Bits are stored row-major
//! (index = `y * width + x`); unused bits in the last word are always zero.

use super::rect::Rect;

/// A `width × height` bit mask.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BitMask {
    width: u32,
    height: u32,
    words: Vec<u64>,
}

impl BitMask {
    fn word_count(bits: u64) -> usize {
        usize::try_from(bits.div_ceil(64)).unwrap_or(usize::MAX)
    }

    fn total_bits(width: u32, height: u32) -> u64 {
        u64::from(width) * u64::from(height)
    }

    fn last_word_mask(width: u32, height: u32) -> u64 {
        let bits = Self::total_bits(width, height) % 64;
        if bits == 0 {
            u64::MAX
        } else {
            (1u64 << bits) - 1
        }
    }

    /// Creates an empty mask.
    pub fn new(width: u32, height: u32) -> Self {
        let words = Self::word_count(Self::total_bits(width, height));
        Self {
            width,
            height,
            words: vec![0; words],
        }
    }

    /// Creates a mask filled with `value`.
    pub fn filled(width: u32, height: u32, value: bool) -> Self {
        let mut mask = Self::new(width, height);
        if value {
            mask.fill_all();
        }
        mask
    }

    /// Creates a mask with all pixels inside `rect` set (clipped to mask bounds).
    pub fn from_rect(width: u32, height: u32, rect: &Rect) -> Self {
        let mut mask = Self::new(width, height);
        if mask.words.is_empty() || rect.is_empty() {
            return mask;
        }
        let x0 = rect.x0().max(0);
        let y0 = rect.y0().max(0);
        let x1 = rect.x1().min(i64::from(width));
        let y1 = rect.y1().min(i64::from(height));
        if x0 >= x1 || y0 >= y1 {
            return mask;
        }
        for y in y0 as u32..y1 as u32 {
            for x in x0 as u32..x1 as u32 {
                mask.set(x, y, true);
            }
        }
        mask
    }

    /// Mask width.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Mask height.
    pub fn height(&self) -> u32 {
        self.height
    }

    fn bit_index(&self, x: u32, y: u32) -> Option<usize> {
        if x < self.width && y < self.height {
            Some(y as usize * self.width as usize + x as usize)
        } else {
            None
        }
    }

    /// Returns the bit at `(x, y)`; out of bounds is `false`.
    pub fn get(&self, x: u32, y: u32) -> bool {
        let Some(index) = self.bit_index(x, y) else {
            return false;
        };
        let word = self.words[index / 64];
        (word >> (index % 64)) & 1 != 0
    }

    /// Sets the bit at `(x, y)`. Returns `true` if the bit changed.
    pub fn set(&mut self, x: u32, y: u32, value: bool) -> bool {
        let Some(index) = self.bit_index(x, y) else {
            return false;
        };
        let word = &mut self.words[index / 64];
        let mask = 1u64 << (index % 64);
        let was_set = (*word & mask) != 0;
        if was_set == value {
            return false;
        }
        if value {
            *word |= mask;
        } else {
            *word &= !mask;
        }
        true
    }

    /// Clears all bits.
    pub fn clear_all(&mut self) {
        self.words.fill(0);
    }

    /// Sets all bits.
    pub fn fill_all(&mut self) {
        self.words.fill(u64::MAX);
        if let Some(last) = self.words.last_mut() {
            *last &= Self::last_word_mask(self.width, self.height);
        }
    }

    /// Inverts all valid bits.
    pub fn invert(&mut self) {
        for word in &mut self.words {
            *word = !*word;
        }
        if let Some(last) = self.words.last_mut() {
            *last &= Self::last_word_mask(self.width, self.height);
        }
    }

    /// Number of set bits.
    pub fn count_ones(&self) -> u64 {
        self.words.iter().map(|word| u64::from(word.count_ones())).sum()
    }

    /// Returns `true` if no bit is set.
    pub fn is_empty(&self) -> bool {
        self.words.iter().all(|&word| word == 0)
    }

    /// Bounding box of all set bits, if any.
    pub fn bounds(&self) -> Option<Rect> {
        if self.is_empty() {
            return None;
        }
        let mut min_x = self.width;
        let mut min_y = self.height;
        let mut max_x = 0u32;
        let mut max_y = 0u32;
        for y in 0..self.height {
            for x in 0..self.width {
                if self.get(x, y) {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }
        Some(Rect::new(
            i32::try_from(min_x).ok()?,
            i32::try_from(min_y).ok()?,
            max_x - min_x + 1,
            max_y - min_y + 1,
        ))
    }

    /// Access to raw words (for tests/diagnostics).
    pub fn words(&self) -> &[u64] {
        &self.words
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_filled_masks() {
        let mut mask = BitMask::new(10, 3);
        assert_eq!(mask.width(), 10);
        assert_eq!(mask.height(), 3);
        assert!(mask.is_empty());
        assert_eq!(mask.count_ones(), 0);
        assert_eq!(mask.bounds(), None);
        assert!(!mask.get(0, 0));
        assert!(!mask.get(10, 0));
        assert!(!mask.get(0, 3));

        mask.fill_all();
        assert_eq!(mask.count_ones(), 30);
        assert_eq!(mask.bounds(), Some(Rect::new(0, 0, 10, 3)));
        assert!(mask.get(9, 2));
        // Unused high bits stay zero.
        assert_eq!(mask.words()[0] >> 30, 0);

        mask.invert();
        assert!(mask.is_empty());
        assert_eq!(mask.count_ones(), 0);
    }

    #[test]
    fn set_get_and_invert_across_word_boundary() {
        let mut mask = BitMask::new(17, 5); // 85 bits → 2 words
        assert!(mask.set(16, 4, true));
        assert!(!mask.set(16, 4, true)); // no change
        assert!(mask.get(16, 4));
        assert_eq!(mask.count_ones(), 1);
        assert_eq!(mask.bounds(), Some(Rect::new(16, 4, 1, 1)));
        assert!(!mask.set(17, 4, true)); // out of bounds ignored

        mask.invert();
        assert_eq!(mask.count_ones(), 84);
        assert!(!mask.get(16, 4));
        assert!(mask.get(0, 0));
        // 64-bit boundary: (13, 3) is index 3*17+13 = 64.
        assert!(mask.get(13, 3));
        assert_eq!(mask.words()[1] & 1, 1);

        mask.clear_all();
        assert!(mask.is_empty());
    }

    #[test]
    fn from_rect_clips_to_bounds() {
        let mask = BitMask::from_rect(4, 3, &Rect::new(-1, -1, 3, 3));
        assert_eq!(mask.count_ones(), 4);
        assert!(mask.get(0, 0) && mask.get(1, 0) && mask.get(0, 1) && mask.get(1, 1));
        assert!(!mask.get(2, 0));
        assert_eq!(mask.bounds(), Some(Rect::new(0, 0, 2, 2)));

        let outside = BitMask::from_rect(4, 3, &Rect::new(10, 10, 2, 2));
        assert!(outside.is_empty());
        let empty_rect = BitMask::from_rect(4, 3, &Rect::new(0, 0, 0, 0));
        assert!(empty_rect.is_empty());
        let zero_size_mask = BitMask::new(0, 0);
        assert!(zero_size_mask.is_empty());
        assert_eq!(zero_size_mask.bounds(), None);
        assert_eq!(zero_size_mask.count_ones(), 0);
    }

    #[test]
    fn full_word_multiple_has_no_extra_mask_bits() {
        let mut mask = BitMask::filled(64, 2, true); // exactly 128 bits
        assert_eq!(mask.count_ones(), 128);
        mask.invert();
        assert_eq!(mask.count_ones(), 0);
        assert_eq!(mask.words().len(), 2);
    }
}
