use serde::{Deserialize, Serialize};

/// Small, explicit, serializable deterministic random stream.
///
/// This generator is intended for simulation reproducibility, not cryptography.
/// Give subsystems independent streams derived from a world seed and stable
/// subsystem identifier; never share a mutable global generator.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeterministicRng {
    state: u64,
}

impl DeterministicRng {
    pub const fn seeded(seed: u64) -> Self {
        Self { state: seed }
    }

    pub const fn state(self) -> u64 { self.state }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniformly samples the half-open range [0, upper_exclusive).
    /// Returns None for an empty range.
    pub fn index(&mut self, upper_exclusive: u64) -> Option<u64> {
        if upper_exclusive == 0 { return None; }
        // Rejection sampling avoids modulo bias.
        let zone = u64::MAX - u64::MAX % upper_exclusive;
        loop {
            let value = self.next_u64();
            if value < zone { return Some(value % upper_exclusive); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_replay_from_seed_and_state() {
        let mut a = DeterministicRng::seeded(17);
        let mut b = DeterministicRng::seeded(17);
        for _ in 0..128 { assert_eq!(a.next_u64(), b.next_u64()); }
        assert_eq!(a.state(), b.state());
    }

    #[test]
    fn index_rejects_empty_range() {
        assert_eq!(DeterministicRng::seeded(1).index(0), None);
    }
}
