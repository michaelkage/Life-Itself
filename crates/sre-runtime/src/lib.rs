//! Runtime transaction contracts. Subsystem execution is deliberately injected.

mod atomic;
mod transaction;

pub use atomic::{AtomicTickError, AtomicTickRuntime, RuntimeRestoreError, TickCommit};
pub use transaction::{CommitError, TickTransaction, VersionedState};

use sre_core::{SimDuration, SimInstant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TickContext {
    pub tick: SimInstant,
    pub elapsed: SimDuration,
}

/// A subsystem computes a staged change. The runtime decides whether the
/// complete tick is committed; subsystem code must not publish partial state.
pub trait TickSubsystem<State> {
    type Error;

    fn stage(&mut self, state: &State, context: TickContext) -> Result<(), Self::Error>;
    fn commit(&mut self, state: &mut State);
    fn rollback(&mut self);
}

/// Explicit lifecycle prevents accidental publication before all stages pass.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TickStatus {
    Staging,
    Validated,
    Committed,
    RolledBack,
}
