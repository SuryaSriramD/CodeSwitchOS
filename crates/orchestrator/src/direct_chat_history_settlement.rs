//! Native settlement validation for an exact archived active owner. A terminal
//! transcript phase is never input. The eventual Store publication callback
//! rechecks the captured native values and original active pointer atomically.
//! The original attempt keeps its captures without holding the dispatch mutex
//! between calls. A saved publication UUID can recover history, not this owner.
use super::*;
use codeswitch_storage::ordinary_archive::{
    ArchiveActiveTurnView, ArchivePublicationReceipt, ArchiveWriterSettlementIntent,
};
use codeswitch_storage::AuthenticatedAnchoredProjection;

/// One original native bookkeeping attempt. This neither releases a writer nor
/// submits work. It cannot be cloned, serialized, or reconstructed from an ID.
/// Dropping it leaves any unconfirmed archive pointer held; historical receipt
/// lookup remains separate from a new native settlement attempt.
pub struct NativeArchiveWriterSettlement<'a> {
    store: &'a Store,
    core: CoreSession,
    writer: &'a DirectChatWriter,
    identity: RequestIdentity,
    writers: DirectChatWriterKeyObservation,
    activity: CurrentRunAssociations,
    intent: ArchiveWriterSettlementIntent,
}

impl CoordinatorService {
    pub fn prepare_archive_writer_settlement<'a>(
        &'a self,
        session: &CoreSession,
        writer: &'a DirectChatWriter,
        identity: &RequestIdentity,
    ) -> Result<NativeArchiveWriterSettlement<'a>> {
        same_original_core(session, writer)?;
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        // Verify actual current native lifecycle even before a Store intent is
        // prepared; the token's retained fields alone are not current state.
        validate_session(&ExecutionAuthority::new(&self.store).snapshot()?, session)?;
        let writers = self
            .store
            .observe_direct_chat_writer_keys(&gate)
            .map_err(persistence)?;
        let activity = historical::current(&self.store, &gate)?;
        let intent = self
            .store
            .prepare_archive_writer_settlement(&gate, identity, &writers, activity.anchor())
            .map_err(persistence)?;
        validate_settlement(
            session,
            writer,
            identity,
            intent.active(),
            &writers,
            activity.anchor(),
        )?;
        Ok(NativeArchiveWriterSettlement {
            store: &self.store,
            core: session.clone(),
            writer,
            identity: identity.clone(),
            writers,
            activity,
            intent,
        })
    }
}

impl NativeArchiveWriterSettlement<'_> {
    /// Historical status identity only. This UUID does not recreate the owner.
    pub fn publication_id(&self) -> Uuid {
        self.intent.publication_id()
    }

    /// A short guard spans this attempt only. After a committed/lost reply the
    /// same intent returns its immutable receipt, never clearing a newer active
    /// pointer or rerunning the callback. The receipt is not current inactivity.
    pub fn publish(&mut self, session: &CoreSession) -> Result<ArchivePublicationReceipt> {
        same_original_core(session, self.writer)?;
        if self.core.instance() != session.instance()
            || self.core.generation() != session.generation()
        {
            return Err(invalid());
        }
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        validate_session(&ExecutionAuthority::new(self.store).snapshot()?, session)?;
        let mut native_error = None;
        let result = self.store.publish_archive_writer_settlement(
            &gate,
            &self.intent,
            &self.writers,
            self.activity.anchor(),
            |identity, active, writers, activity| {
                if identity != &self.identity {
                    return Err(codeswitch_storage::Error::IntegrityFailed);
                }
                match validate_settlement(session, self.writer, identity, active, writers, activity)
                {
                    Ok(()) => Ok(()),
                    Err(error) => {
                        native_error = Some(error);
                        Err(codeswitch_storage::Error::IntegrityFailed)
                    }
                }
            },
        );
        if let Some(error) = native_error {
            return Err(error);
        }
        result.map_err(persistence)
    }
}

fn same_original_core(session: &CoreSession, writer: &DirectChatWriter) -> Result<()> {
    if writer.core_instance != session.instance() || writer.core_generation != session.generation()
    {
        return Err(invalid());
    }
    Ok(())
}

fn validate_settlement(
    session: &CoreSession,
    writer: &DirectChatWriter,
    identity: &RequestIdentity,
    active: &ArchiveActiveTurnView,
    writers: &DirectChatWriterKeyObservation,
    activity: &AuthenticatedAnchoredProjection,
) -> Result<()> {
    same_original_core(session, writer)?;
    let snapshot = native_snapshot::observe(writers, Some(activity), session)?;
    validate_native(&snapshot, session, writer, identity, active)
}

fn settled(run: &DirectChatExecutionRun) -> bool {
    run.finished
        && !run.unknown
        && !run.leases.is_empty()
        && run
            .leases
            .iter()
            .all(|lease| lease.state == LeaseState::Released)
}

fn original_association<'a>(
    snapshot: &native_snapshot::NativeSnapshot,
    run: Uuid,
    known: &'a KnownWriter,
) -> Result<&'a OriginalAssociation> {
    let original = known.association.as_ref().ok_or_else(invalid)?.value();
    if !association_matches(&known.native, original)
        || snapshot
            .activity
            .as_ref()
            .and_then(|current| current.get(&run))
            != Some(original)
    {
        return Err(invalid());
    }
    Ok(original)
}

fn validate_native(
    snapshot: &native_snapshot::NativeSnapshot,
    session: &CoreSession,
    writer: &DirectChatWriter,
    identity: &RequestIdentity,
    active: &ArchiveActiveTurnView,
) -> Result<()> {
    same_original_core(session, writer)?;
    identity.validate().map_err(persistence)?;
    active.record.validate().map_err(persistence)?;
    if active.epoch.is_nil()
        || active.revision == 0
        || active.record.identity.as_ref() != Some(identity)
        || active.record.project_id != identity.project_id
        || active.record.conversation_id != identity.conversation_id
        || identity.turn_id != writer.run_id
        || writer.working_copy.project_id != identity.project_id
        || writer.generation == 0
        || writer.scopes.is_empty()
        || !writer
            .scopes
            .iter()
            .any(|scope| scope.canonical_path == writer.root_path)
        || !snapshot.global_unknown.is_empty()
        || !snapshot.unclassified_keys.is_empty()
    {
        return Err(invalid());
    }
    let known = snapshot
        .known
        .get(&writer.run_id)
        .filter(|known| known.consistent)
        .ok_or_else(invalid)?;
    let original = &known.native.original.run;
    let association = original_association(snapshot, writer.run_id, known)?;
    if original.project_id != identity.project_id
        || original.human_workspace
        || original.native_file_operation
        || association.conversation_id != identity.conversation_id.to_string()
        || association.core_instance != writer.core_instance
        || association.core_generation != writer.core_generation
        || association.working_copy != writer.working_copy
        || original.leases.len() != writer.scopes.len()
        || original
            .leases
            .iter()
            .zip(&writer.scopes)
            .any(|(lease, scope)| {
                lease.scope != *scope
                    || lease.generation != writer.generation
                    || lease.admitted_core_generation != writer.core_generation
            })
        || !settled(&known.native.current.run)
    {
        return Err(invalid());
    }
    // A hidden/uncertain original must not become an empty conversation simply
    // because this one owner finished. Exclusions require authenticated native
    // type/project, or an exact original/current conversation association.
    for run in &snapshot.candidates {
        let known = snapshot
            .known
            .get(run)
            .filter(|known| known.consistent)
            .ok_or_else(invalid)?;
        let original = &known.native.original.run;
        if original.project_id != identity.project_id
            || original.human_workspace
            || original.native_file_operation
        {
            continue;
        }
        let association = original_association(snapshot, *run, known)?;
        let conversation = conversation_id(&association.conversation_id).ok_or_else(invalid)?;
        if conversation == identity.conversation_id && !settled(&known.native.current.run) {
            return Err(invalid());
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "direct_chat_history_settlement_tests.rs"]
mod tests;
