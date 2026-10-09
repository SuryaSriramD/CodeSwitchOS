//! Exact guarded-original read evidence. No write, retry or execution authority.
use crate::{commit_engine::PreparedCommit, *};

/// Owned original recipe tied to the actual Store allocation. Its fields are
/// private and it has no Clone, serialized form, or mutation method. Observing
/// authenticated historical data never supplies a fresh-operation permit.
pub struct GuardedCommitWitness {
    instance: Uuid,
    key: String,
    before_revision: u64,
    command: String,
    projection: Value,
    events: Vec<NewEvent>,
    guards: Vec<ProjectionGuard>,
}
impl GuardedCommitWitness {
    pub fn command_id(&self) -> &str {
        &self.command
    }
    fn prepared(&self) -> Result<PreparedCommit<'_>> {
        PreparedCommit::new(
            &self.key,
            self.before_revision,
            &self.command,
            &self.projection,
            &self.events,
            &[],
            &self.guards,
            None,
            0,
        )
    }
}
impl Store {
    /// Authenticate this exact ordinary guarded commit without invoking a write
    /// or the duplicate-commit path. Later unrelated primary updates are allowed;
    /// original/Q/private-footprint loss or disagreement is always an error.
    #[allow(clippy::too_many_arguments)]
    pub fn observe_guarded_commit_with_dispatch(
        &self,
        dispatch: &DispatchGuard<'_>,
        key: &str,
        before_revision: u64,
        command: &str,
        projection: &Value,
        events: &[NewEvent],
        guards: &[ProjectionGuard],
    ) -> Result<GuardedCommitWitness> {
        self.validate_dispatch_guard(dispatch)?;
        PreparedCommit::new(
            key,
            before_revision,
            command,
            projection,
            events,
            &[],
            guards,
            None,
            0,
        )?;
        let witness = GuardedCommitWitness {
            instance: self.archive_instance,
            key: key.into(),
            before_revision,
            command: command.into(),
            projection: projection.clone(),
            events: events.to_vec(),
            guards: guards.to_vec(),
        };
        self.validate_guarded_commit_witness(dispatch, &witness)?;
        Ok(witness)
    }
    pub fn validate_guarded_commit_witness(
        &self,
        dispatch: &DispatchGuard<'_>,
        witness: &GuardedCommitWitness,
    ) -> Result<()> {
        self.validate_dispatch_guard(dispatch)?;
        if self.archive_instance != witness.instance {
            return Err(Error::InvalidInput);
        }
        let prepared = witness.prepared()?;
        let mut connection = self.lock()?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        commit_engine::execution_receipts::authenticate_guarded_witness(&tx, &self.key, &prepared)?;
        tx.commit()?;
        self.validate_dispatch_guard(dispatch)
    }
}

#[cfg(test)]
#[path = "guarded_commit_witness_tests.rs"]
mod tests;
