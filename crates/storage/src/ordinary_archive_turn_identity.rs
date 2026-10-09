//! Exact turn selectors are authenticated content observations, never reusable
//! request identities. No active/latest index or history-page scan participates.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveTurnIdentity {
    pub identity: RequestIdentity,
    pub revision: u64,
    pub epoch: Uuid,
    pub lifecycle_revision: u64,
}

impl Store {
    pub fn read_archive_turn_identity(
        &self,
        dispatch: &DispatchGuard<'_>,
        project: Uuid,
        conversation: Uuid,
        turn: Uuid,
    ) -> Result<ArchiveRecordRead<ArchiveTurnIdentity>> {
        self.dispatch_gate.validate(dispatch)?;
        if conversation.is_nil() || turn.is_nil() {
            return Err(Error::InvalidInput);
        }
        classify((|| {
            let mut c = self.lock()?;
            let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (epoch, lifecycle_revision) = scope(&tx, &self.key, project)?;
            let (indexed, proof) =
                record::<IndexedTurnRecord>(&tx, &self.key, project, &turn_key(project, turn))?;
            indexed.validate().map_err(|_| Error::IntegrityFailed)?;
            let identity = indexed.identity;
            if identity.project_id != project
                || identity.conversation_id != conversation
                || identity.turn_id != turn
                || metadata_in(&tx, &self.key, project, identity.request_id)?
                    .is_none_or(|original| original.identity != identity)
            {
                return Err(Error::IntegrityFailed);
            }
            tx.commit()?;
            Ok(ArchiveTurnIdentity {
                identity,
                revision: proof.result.revision,
                epoch,
                lifecycle_revision,
            })
        })())
    }
}
