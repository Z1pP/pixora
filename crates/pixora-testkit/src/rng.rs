//! Deterministic PRNG for property tests and dataset generators.
//!
//! `SplitMix64` is small, fast and fully deterministic for a given seed.
//! It is not cryptographically secure and must only be used in tests/tools.

/// Deterministic SplitMix64 generator.
#[derive(Clone, Debug)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    /// Creates a generator with the given seed.
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// Returns the next 64-bit value.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Returns the next 32-bit value.
    pub fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    /// Uniform float in `[0, 1)` with 53 bits of precision.
    pub fn next_f64(&mut self) -> f64 {
        const DENOM: f64 = (1u64 << 53) as f64;
        (self.next_u64() >> 11) as f64 / DENOM
    }

    /// Value in `[min, max_exclusive)`.
    ///
    /// # Panics
    /// Panics if `min >= max_exclusive`. Modulo bias is acceptable for tests.
    pub fn range_u64(&mut self, min: u64, max_exclusive: u64) -> u64 {
        assert!(min < max_exclusive, "empty range [{min}, {max_exclusive})");
        min + self.next_u64() % (max_exclusive - min)
    }

    /// Value in `[min, max_exclusive)`.
    ///
    /// # Panics
    /// Panics if `min >= max_exclusive`.
    pub fn range_u32(&mut self, min: u32, max_exclusive: u32) -> u32 {
        assert!(min < max_exclusive, "empty range [{min}, {max_exclusive})");
        min + self.next_u32() % (max_exclusive - min)
    }

    /// Value in `[min, max_exclusive)`.
    ///
    /// # Panics
    /// Panics if `min >= max_exclusive`.
    pub fn range_i32(&mut self, min: i32, max_exclusive: i32) -> i32 {
        assert!(min < max_exclusive, "empty range [{min}, {max_exclusive})");
        let span = (i64::from(max_exclusive) - i64::from(min)) as u64;
        let offset = self.next_u64() % span;
        (i64::from(min) + offset as i64) as i32
    }

    /// Returns `true` with probability `p` (clamped to `[0, 1]`).
    pub fn bool_with_probability(&mut self, p: f64) -> bool {
        if p <= 0.0 {
            return false;
        }
        if p >= 1.0 {
            return true;
        }
        self.next_f64() < p
    }

    /// Shuffles a slice in place (Fisher–Yates).
    pub fn shuffle<T>(&mut self, slice: &mut [T]) {
        if slice.len() < 2 {
            return;
        }
        for i in (1..slice.len()).rev() {
            let j = (self.next_u64() % (i as u64 + 1)) as usize;
            slice.swap(i, j);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_sequence() {
        let mut a = SplitMix64::new(42);
        let mut b = SplitMix64::new(42);
        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        let mut c = SplitMix64::new(43);
        assert_ne!(SplitMix64::new(42).next_u64(), c.next_u64());
    }

    #[test]
    fn known_vector() {
        // Reference values of SplitMix64 for seed 0.
        let mut rng = SplitMix64::new(0);
        assert_eq!(rng.next_u64(), 0xE220_A839_7B1D_CDAF);
        assert_eq!(rng.next_u64(), 0x6E78_9E6A_A1B9_65F4);
    }

    #[test]
    fn ranges_respect_bounds() {
        let mut rng = SplitMix64::new(7);
        for _ in 0..1000 {
            let v = rng.range_u32(5, 10);
            assert!((5..10).contains(&v));
            let i = rng.range_i32(-3, 4);
            assert!((-3..4).contains(&i));
            let u = rng.range_u64(0, 1);
            assert_eq!(u, 0);
            let f = rng.next_f64();
            assert!((0.0..1.0).contains(&f));
        }
        assert!(!rng.bool_with_probability(0.0));
        assert!(rng.bool_with_probability(1.0));
    }

    #[test]
    fn shuffle_is_a_permutation_and_deterministic() {
        let mut a: Vec<u32> = (0..20).collect();
        let mut b = a.clone();
        let mut rng1 = SplitMix64::new(99);
        let mut rng2 = SplitMix64::new(99);
        rng1.shuffle(&mut a);
        rng2.shuffle(&mut b);
        assert_eq!(a, b);
        let mut sorted = a.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..20).collect::<Vec<_>>());
        let mut single = [1u8];
        rng1.shuffle(&mut single);
        assert_eq!(single, [1]);
    }
}
