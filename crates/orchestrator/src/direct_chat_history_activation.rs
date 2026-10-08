//! Final native owner coverage check. The Store callback supplies current,
//! rechecked captures and authenticated scope membership. These functions never
//! grant quiescence, release a writer, or activate storage on their own.
use super::*;
use codeswitch_storage::ordinary_archive::{
    ActiveTurnRecord, ArchiveActivationOwnerCoverage, ArchiveActivationOwnerQuery,
    ArchiveActivationReadiness, INDEXED_RECORD_FORMAT,
};
use codeswitch_storage::AuthenticatedAnchoredProjection;

type ConversationScope = (Uuid, Uuid);
struct RequiredCoverage {
    application: bool,
    held: BTreeMap<ConversationScope, BTreeSet<Uuid>>,
}

fn requirements(snapshot: &native_snapshot::NativeSnapshot) -> RequiredCoverage {
    let mut required = RequiredCoverage {
        application: !snapshot.global_unknown.is_empty() || !snapshot.unclassified_keys.is_empty(),
        held: BTreeMap::new(),
    };
    for run in &snapshot.candidates {
        let Some(known) = snapshot.known.get(run).filter(|known| known.consistent) else {
            required.application = true;
            continue;
        };
        let original = &known.native.original.run;
        // Exact original native type keeps these owners in their independent
        // physical-write domains; archive activation does not settle them.
        if original.human_workspace || original.native_file_operation {
            continue;
        }
        let association = known.association.as_ref().filter(|association| {
            association_matches(&known.native, association.value())
                && snapshot
                    .activity
                    .as_ref()
                    .and_then(|current| current.get(run))
                    == Some(association.value())
        });
        let Some(association) = association else {
            required.application = true;
            continue;
        };
        let Some(conversation) = conversation_id(&association.value().conversation_id) else {
            required.application = true;
            continue;
        };
        let current = &known.native.current.run;
        // No source phase, missing row, process exit, or previous resolution
        // substitutes for original authenticated native settlement evidence.
        if current.finished
            && !current.unknown
            && current
                .leases
                .iter()
                .all(|lease| lease.state == LeaseState::Released)
        {
            continue;
        }
        required
            .held
            .entry((original.project_id, conversation))
            .or_default()
            .insert(*run);
    }
    required
}

/// Selection metadata only. A caller-selected list cannot certify native owner
/// completeness: the final validator recomputes it from the supplied captures.
pub fn archive_activation_owner_queries(
    session: &CoreSession,
    writers: &DirectChatWriterKeyObservation,
    activity: Option<&AuthenticatedAnchoredProjection>,
) -> Result<Vec<ArchiveActivationOwnerQuery>> {
    let snapshot = native_snapshot::observe(writers, activity, session)?;
    Ok(requirements(&snapshot)
        .held
        .keys()
        .map(
            |&(project_id, conversation_id)| ArchiveActivationOwnerQuery {
                project_id,
                conversation_id,
            },
        )
        .collect())
}

/// Invoke only inside Store::activate_ordinary_archive's atomic callback, in
/// addition to consuming the broker's original private startup-quiescence owner.
/// This rechecks every native candidate, including a reservation whose first
/// conversation save never occurred and therefore has no source quarantine.
pub fn validate_archive_activation_owners(
    session: &CoreSession,
    readiness: &ArchiveActivationReadiness,
    writers: &DirectChatWriterKeyObservation,
    activity: Option<&AuthenticatedAnchoredProjection>,
    coverage: &ArchiveActivationOwnerCoverage,
) -> Result<()> {
    let snapshot = native_snapshot::observe(writers, activity, session)?;
    validate_coverage(
        &requirements(&snapshot),
        readiness.application_blocker_count() > 0,
        |project, conversation| {
            coverage
                .conversation(project, conversation)
                .map(|entry| (entry.is_blocked(), entry.active_record()))
        },
    )
}

// Private adapter keeps test observations distinct from Store's opaque coverage
// capability. No caller can use this helper to supply activation authority.
fn validate_coverage<'a>(
    required: &RequiredCoverage,
    application_blocked: bool,
    mut conversation: impl FnMut(Uuid, Uuid) -> Option<(bool, Option<&'a ActiveTurnRecord>)>,
) -> Result<()> {
    if application_blocked {
        return Ok(());
    }
    if required.application {
        return Err(invalid());
    }
    for (&(project, conversation_id), held) in &required.held {
        let Some((blocked, active)) = conversation(project, conversation_id) else {
            return Err(invalid());
        };
        if blocked {
            continue;
        }
        let active = active.ok_or_else(invalid)?;
        let identity = active.identity.as_ref().ok_or_else(invalid)?;
        if active.format != INDEXED_RECORD_FORMAT
            || active.project_id != project
            || active.conversation_id != conversation_id
            || identity.project_id != project
            || identity.conversation_id != conversation_id
            || identity.request_id.is_nil()
            || identity.descriptor_digest.len() != 64
            || !identity
                .descriptor_digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            || held.len() != 1
            || !held.contains(&identity.turn_id)
        {
            return Err(invalid());
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "direct_chat_history_activation_tests.rs"]
mod tests;
