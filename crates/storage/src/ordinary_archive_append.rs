//! Native append observations. Only the sealed native-new origin can observe
//! New; missing history for a selected conversation is always recovery-only.
use super::*;

#[derive(Debug)]
pub enum ArchiveAppendBaseline {
    New {
        epoch: Uuid,
        lifecycle_revision: u64,
        claim_root_revision: u64,
    },
    Existing {
        header: Box<ArchiveConversationView>,
        latest: Box<ArchiveLatestTurnView>,
        active: Box<ArchiveActiveTurnView>,
        claim_root_revision: u64,
    },
}
struct Existing {
    header: IndexedConversationRecord,
    header_proof: AuthenticatedLatestProjection,
    latest: Option<(IndexedTurnRecord, AuthenticatedLatestProjection)>,
    active: ActiveTurnRecord,
    active_proof: AuthenticatedLatestProjection,
}
struct Capture {
    epoch: Uuid,
    lifecycle_revision: u64,
    claim_root_revision: u64,
    existing: Option<Existing>,
}
fn capture(store: &Store, c: &Connection, intent: &ArchiveNewRequestIntent) -> Result<Capture> {
    store.validate_archive_intent_in(c, intent)?;
    let project = intent.project_id();
    let conversation_id = intent.conversation_id();
    let (epoch, lifecycle_revision) = scope(c, &store.key, project)?;
    if epoch != intent.epoch() || store.archive_scope_blocked_in(c, project, conversation_id)? {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    let claim_root_revision = match request_claims::inspect_request_claim_in(
        c,
        &store.key,
        project,
        intent.request_id(),
    )? {
        RequestClaimInspection::UnusedAtRoot {
            epoch: root_epoch,
            revision,
        } if root_epoch == epoch => revision,
        RequestClaimInspection::Occupied { .. } => return Err(Error::IdempotencyConflict),
        _ => return Err(Error::IntegrityFailed),
    };
    // Check all exact original namespaces, including retained inventory after
    // body loss. A missing renderer locator is never a non-use proof.
    let request_key = request_key(intent.request_id());
    if inventory::authenticated_command_projection_in(
        c,
        &request_key,
        &intent.request_id().to_string(),
    )?
    .is_some()
        || inventory::authenticated_latest_projection_in(c, &request_key)?.is_some()
        || inventory::authenticated_latest_projection_in(c, &redaction_key(intent.request_id()))?
            .is_some()
        || inventory::authenticated_latest_projection_in(c, &turn_key(project, intent.turn_id()))?
            .is_some()
    {
        return Err(Error::IntegrityFailed);
    }
    let project_text = project.to_string();
    let conversation_text = conversation_id.to_string();
    let new_turn_exists: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM ordinary_archive_turns WHERE project_id=?1 AND turn_id=?2)",
        params![project_text, intent.turn_id().to_string()],
        |r| r.get(0),
    )?;
    if new_turn_exists {
        return Err(Error::IntegrityFailed);
    }
    let owner = InventoryOwnership::project(project_text.clone());
    let header = publication::bound_head_in(
        c,
        &store.key,
        &conversation_key(project, conversation_id),
        &owner,
    )?;
    let active_key = format!("{NAMESPACE}active.{project}.{conversation_id}");
    let active = publication::bound_head_in(c, &store.key, &active_key, &owner)?;
    let existing = if intent.is_native_new_conversation() {
        let discovered: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM ordinary_archive_catalog WHERE project_id=?1 AND conversation_id=?2) OR EXISTS(SELECT 1 FROM ordinary_archive_turns WHERE project_id=?1 AND conversation_id=?2) OR EXISTS(SELECT 1 FROM ordinary_archive_active WHERE project_id=?1 AND conversation_id=?2)",
            params![project_text, conversation_text], |r| r.get(0),
        )?;
        if header.is_some() || active.is_some() || discovered {
            return Err(Error::IntegrityFailed);
        }
        None
    } else {
        let header_proof = header.ok_or(Error::IntegrityFailed)?;
        let active_proof = active.ok_or(Error::IntegrityFailed)?;
        let header: IndexedConversationRecord =
            serde_json::from_value(header_proof.projection.clone())?;
        let active: ActiveTurnRecord = serde_json::from_value(active_proof.projection.clone())?;
        header.validate().map_err(|_| Error::IntegrityFailed)?;
        active.validate().map_err(|_| Error::IntegrityFailed)?;
        if header.project_id != project
            || header.conversation_id != conversation_id
            || active.project_id != project
            || active.conversation_id != conversation_id
        {
            return Err(Error::IntegrityFailed);
        }
        if active.identity.is_some() || header.closed_through_ordinal != header.last_turn_ordinal {
            return Err(Error::RequestClaimArchiveUnavailable);
        }
        let phase = header
            .catalog
            .phase
            .map(serde_json::to_value)
            .transpose()?
            .map(|v| v.as_str().unwrap_or_default().to_owned());
        let catalog_matches: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM ordinary_archive_catalog WHERE project_id=?1 AND conversation_id=?2 AND record_command_id=?3 AND record_revision=?4 AND title=?5 AND title_folded=?6 AND provider=?7 AND updated_at=?8 AND phase IS ?9 AND needs_attention=?10)",
            params![project_text, conversation_text, header_proof.command_id, header_proof.result.revision, header.catalog.title, header.catalog.title.to_lowercase(), header.catalog.provider.key(), header.catalog.updated_at, phase, header.catalog.needs_attention],
            |r| r.get(0),
        )?;
        let rogue: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM ordinary_archive_active WHERE project_id=?1 AND conversation_id=?2) OR EXISTS(SELECT 1 FROM ordinary_archive_turns WHERE project_id=?1 AND conversation_id=?2 AND ordinal>?3)",
            params![project_text, conversation_text, header.last_turn_ordinal], |r| r.get(0),
        )?;
        if !catalog_matches || rogue {
            return Err(Error::IntegrityFailed);
        }
        let latest = pages::latest_record_in(c, &store.key, project, conversation_id, &header)?;
        if latest.as_ref().is_some_and(|(turn, _)| !turn.closed) {
            return Err(Error::IntegrityFailed);
        }
        Some(Existing {
            header,
            header_proof,
            latest,
            active,
            active_proof,
        })
    };
    Ok(Capture {
        epoch,
        lifecycle_revision,
        claim_root_revision,
        existing,
    })
}

pub(in crate::ordinary_archive) fn validate_append_origin_in(
    store: &Store,
    c: &Connection,
    intent: &ArchiveNewRequestIntent,
) -> Result<()> {
    capture(store, c, intent).map(|_| ())
}
impl Store {
    /// A bounded same-snapshot observation for the native first-publication
    /// builder. This carries no Fresh or execution capability. Catalog emptiness
    /// alone cannot produce New; the sealed native-created conversation origin
    /// is essential because the request tree has no reverse conversation index.
    pub fn read_archive_append_baseline(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        intent: &ArchiveNewRequestIntent,
    ) -> Result<ArchiveRecordRead<ArchiveAppendBaseline>> {
        self.dispatch_gate.validate(dispatch)?;
        blobs.validate_application_key(&self.key)?;
        classify((|| {
            let mut c = self.lock()?;
            let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let saved = capture(self, &tx, intent)?;
            let baseline = match saved.existing {
                None => ArchiveAppendBaseline::New {
                    epoch: saved.epoch,
                    lifecycle_revision: saved.lifecycle_revision,
                    claim_root_revision: saved.claim_root_revision,
                },
                Some(existing) => {
                    let body = authenticated_body(blobs, &existing.header.body)?;
                    let turn = existing
                        .latest
                        .map(|(record, proof)| {
                            let body = authenticated_body(blobs, &record.body)?;
                            Ok::<_, Error>(ArchiveTurnView {
                                record,
                                body,
                                revision: proof.result.revision,
                            })
                        })
                        .transpose()?;
                    let latest = ArchiveLatestTurnView {
                        turn,
                        epoch: saved.epoch,
                        lifecycle_revision: saved.lifecycle_revision,
                        conversation_revision: existing.header_proof.result.revision,
                    };
                    let header = ArchiveConversationView {
                        record: existing.header,
                        body,
                        revision: existing.header_proof.result.revision,
                        epoch: saved.epoch,
                        lifecycle_revision: saved.lifecycle_revision,
                    };
                    let active = ArchiveActiveTurnView {
                        record: existing.active,
                        revision: existing.active_proof.result.revision,
                        epoch: saved.epoch,
                        lifecycle_revision: saved.lifecycle_revision,
                    };
                    ArchiveAppendBaseline::Existing {
                        header: Box::new(header),
                        latest: Box::new(latest),
                        active: Box::new(active),
                        claim_root_revision: saved.claim_root_revision,
                    }
                }
            };
            tx.commit()?;
            Ok(baseline)
        })())
    }
}
