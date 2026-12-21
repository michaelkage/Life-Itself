use std::fmt;

/// Mutable authoritative state with a monotonically increasing revision.
#[derive(Clone, Debug)]
pub struct VersionedState<S> {
    state: S,
    revision: u64,
}

impl<S> VersionedState<S> {
    pub const fn new(state: S) -> Self { Self { state, revision: 0 } }
    pub const fn revision(&self) -> u64 { self.revision }
    pub const fn state(&self) -> &S { &self.state }
    pub fn state_mut_unchecked(&mut self) -> &mut S { &mut self.state }
}

/// Private working copy for an atomic in-memory tick.
///
/// A transaction never mutates published state before commit. Dropping it
/// rolls back by discarding the working copy. The revision check prevents a
/// stale transaction from overwriting a newer committed tick.
#[derive(Clone, Debug)]
pub struct TickTransaction<S> {
    base_revision: u64,
    working: S,
}

impl<S: Clone> TickTransaction<S> {
    pub fn begin(target: &VersionedState<S>) -> Self {
        Self { base_revision: target.revision, working: target.state.clone() }
    }

    pub fn state(&self) -> &S { &self.working }
    pub fn state_mut(&mut self) -> &mut S { &mut self.working }

    pub fn commit(self, target: &mut VersionedState<S>) -> Result<u64, CommitError> {
        if target.revision != self.base_revision {
            return Err(CommitError::RevisionConflict {
                expected: self.base_revision,
                actual: target.revision,
            });
        }

        let next_revision = target.revision.checked_add(1).ok_or(CommitError::RevisionOverflow)?;
        target.state = self.working;
        target.revision = next_revision;
        Ok(next_revision)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommitError {
    RevisionConflict { expected: u64, actual: u64 },
    RevisionOverflow,
}

impl fmt::Display for CommitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RevisionConflict { expected, actual } =>
                write!(f, "tick transaction revision conflict: expected {expected}, actual {actual}"),
            Self::RevisionOverflow => f.write_str("tick transaction revision overflow"),
        }
    }
}

impl std::error::Error for CommitError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, Eq, PartialEq)]
    struct State { balance: i64, applied: Vec<u64> }

    #[test]
    fn unpublished_work_is_discarded_on_rollback() {
        let mut world = VersionedState::new(State { balance: 100, applied: vec![] });
        {
            let mut tick = TickTransaction::begin(&world);
            tick.state_mut().balance -= 30;
            tick.state_mut().applied.push(1);
        }
        assert_eq!(world.state().balance, 100);
        assert!(world.state().applied.is_empty());
        assert_eq!(world.revision(), 0);
    }

    #[test]
    fn commit_publishes_all_changes_as_one_revision() {
        let mut world = VersionedState::new(State { balance: 100, applied: vec![] });
        let mut tick = TickTransaction::begin(&world);
        tick.state_mut().balance -= 30;
        tick.state_mut().applied.push(1);
        assert_eq!(tick.commit(&mut world), Ok(1));
        assert_eq!(world.state(), &State { balance: 70, applied: vec![1] });
        assert_eq!(world.revision(), 1);
    }

    #[test]
    fn stale_transaction_cannot_overwrite_newer_state() {
        let mut world = VersionedState::new(State { balance: 100, applied: vec![] });
        let mut stale = TickTransaction::begin(&world);
        stale.state_mut().balance = 20;
        let mut current = TickTransaction::begin(&world);
        current.state_mut().balance = 80;
        current.commit(&mut world).unwrap();
        assert_eq!(stale.commit(&mut world), Err(CommitError::RevisionConflict {
            expected: 0, actual: 1
        }));
        assert_eq!(world.state().balance, 80);
    }
}
