//! Read-only original association for a domain-origin witness. This shares the
//! complete retained native decoder; no current owner, release, or grant escapes.
use super::*;
use codeswitch_storage::AuthenticatedAnchoredProjection;

pub struct DomainOriginNativeRun {
    pub run_id: Uuid,
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub working_copy: crate::working_copy::WorkingCopyBinding,
    pub provider: crate::Provider,
}
pub(crate) fn domain_origin_native_run(
    identity: &RequestIdentity,
    writers: &DirectChatWriterKeyObservation,
    activity: &AuthenticatedAnchoredProjection,
    session: &CoreSession,
) -> Result<DomainOriginNativeRun> {
    identity.validate().map_err(persistence)?;
    let snapshot = native_snapshot::observe(writers, Some(activity), session)?;
    if !snapshot.global_unknown.is_empty() || !snapshot.unclassified_keys.is_empty() {
        return Err(invalid());
    }
    let known = snapshot
        .known
        .get(&identity.turn_id)
        .filter(|known| known.consistent)
        .ok_or_else(invalid)?;
    let original = known.association.as_ref().ok_or_else(invalid)?.value();
    if !association_matches(&known.native, original)
        || snapshot
            .activity
            .as_ref()
            .and_then(|values| values.get(&identity.turn_id))
            != Some(original)
        || known.native.original.run.human_workspace
        || known.native.original.run.native_file_operation
        || original.run_id != identity.turn_id
        || original.project_id != identity.project_id
        || original.conversation_id != identity.conversation_id.to_string()
    {
        return Err(invalid());
    }
    // Historical Core values remain bound to the immutable native registration
    // and original lease generation. They are not required to equal today's
    // Core and are never converted into a live ProjectRunHandle/DirectChatWriter.
    Ok(DomainOriginNativeRun {
        run_id: original.run_id,
        project_id: original.project_id,
        conversation_id: identity.conversation_id,
        working_copy: original.working_copy.clone(),
        provider: original.provider,
    })
}

#[cfg(test)]
#[path = "direct_chat_history_domain_backfill_tests.rs"]
mod tests;
