use serde::{Deserialize, Serialize};

/// Strongly typed stable identifier backed by a compact integer.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StableId(u64);

impl StableId {
    pub const fn new(raw: u64) -> Self { Self(raw) }
    pub const fn get(self) -> u64 { self.0 }
}

macro_rules! stable_id {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(StableId);

        impl $name {
            pub const fn new(raw: u64) -> Self { Self(StableId::new(raw)) }
            pub const fn get(self) -> u64 { self.0.get() }
        }

        impl From<$name> for StableId {
            fn from(value: $name) -> Self { value.0 }
        }
    };
}

stable_id!(EntityId);
stable_id!(EventId);
