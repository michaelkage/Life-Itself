use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

/// Logical simulation time. It is never derived from host time.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SimInstant(u64);

impl SimInstant {
    pub const ZERO: Self = Self(0);

    pub const fn from_ticks(ticks: u64) -> Self {
        Self(ticks)
    }

    pub const fn ticks(self) -> u64 {
        self.0
    }

    pub fn checked_add(self, duration: SimDuration) -> Option<Self> {
        self.0.checked_add(duration.0).map(Self)
    }

    pub fn duration_since(self, earlier: Self) -> Option<SimDuration> {
        self.0.checked_sub(earlier.0).map(SimDuration)
    }
}

/// A non-negative duration measured in logical ticks.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SimDuration(u64);

impl SimDuration {
    pub const ZERO: Self = Self(0);

    pub const fn from_ticks(ticks: u64) -> Self {
        Self(ticks)
    }

    pub const fn ticks(self) -> u64 {
        self.0
    }
}

/// Defines the number of logical ticks in one simulated hour.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TickRate(NonZeroU32);

impl TickRate {
    pub const fn new(ticks_per_hour: NonZeroU32) -> Self {
        Self(ticks_per_hour)
    }

    pub const fn ticks_per_hour(self) -> u32 {
        self.0.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_time_arithmetic_is_checked() {
        let now = SimInstant::from_ticks(41);
        assert_eq!(now.checked_add(SimDuration::from_ticks(1)), Some(SimInstant::from_ticks(42)));
        assert_eq!(SimInstant::ZERO.duration_since(now), None);
        assert_eq!(now.duration_since(SimInstant::from_ticks(40)), Some(SimDuration::from_ticks(1)));
    }
}
