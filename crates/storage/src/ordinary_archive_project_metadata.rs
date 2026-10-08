//! Live empty conversation metadata has project authority, not request admission.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ProjectMetadataRecord {
    pub format: u32,
    pub publication_id: Uuid,
    pub project_id: Uuid,
    pub binding_digest: String,
    pub inputs_digest: String,
}
pub(super) fn key(id: Uuid) -> String {
    format!("{NAMESPACE}metadata.{id}")
}
fn validate_changes(
    c: &Connection,
    key_material: &[u8; 32],
    project: Uuid,
    changes: &[ArchiveRecordChange],
) -> Result<()> {
    for change in changes {
        match change {
            ArchiveRecordChange::Conversation { record, .. } => {
                if record.last_turn_ordinal != 0
                    || record.closed_through_ordinal != 0
                    || record.first_turn.is_some()
                {
                    return Err(Error::InvalidInput);
                }
                if let Some(proof) = bound_head_in(
                    c,
                    key_material,
                    &record.key(),
                    &InventoryOwnership::project(project.to_string()),
                )? {
                    let old: IndexedConversationRecord = serde_json::from_value(proof.projection)?;
                    if old.last_turn_ordinal != 0 {
                        return Err(Error::InvalidInput);
                    }
                }
                if !changes.iter().any(|change|matches!(change,ArchiveRecordChange::ActiveTurn {record:active,..} if active.project_id==project && active.conversation_id==record.conversation_id && active.identity.is_none())) {
                    // Existing known-empty active state may be retained.
                    let active_key=format!("{NAMESPACE}active.{project}.{}",record.conversation_id);
                    let proof=bound_head_in(c,key_material,&active_key,&InventoryOwnership::project(project.to_string()))?.ok_or(Error::InvalidInput)?;
                    let active:ActiveTurnRecord=serde_json::from_value(proof.projection)?;
                    active.validate()?;
                    if active.identity.is_some() {return Err(Error::InvalidInput);}
                }
            }
            ArchiveRecordChange::ActiveTurn { record, .. } => {
                if record.identity.is_some() {
                    return Err(Error::InvalidInput);
                }
                if let Some(proof) = bound_head_in(
                    c,
                    key_material,
                    &record.key(),
                    &InventoryOwnership::project(project.to_string()),
                )? {
                    let old: ActiveTurnRecord = serde_json::from_value(proof.projection)?;
                    if old.identity.is_some() {
                        return Err(Error::InvalidInput);
                    }
                }
                let header = changes.iter().find_map(|change| match change {
                    ArchiveRecordChange::Conversation { record: header, .. }
                        if header.project_id == project
                            && header.conversation_id == record.conversation_id =>
                    {
                        Some(header.clone())
                    }
                    _ => None,
                });
                let header = match header {
                    Some(header) => header,
                    None => {
                        let proof = bound_head_in(
                            c,
                            key_material,
                            &conversation_key(project, record.conversation_id),
                            &InventoryOwnership::project(project.to_string()),
                        )?
                        .ok_or(Error::InvalidInput)?;
                        serde_json::from_value::<IndexedConversationRecord>(proof.projection)?
                    }
                };
                if header.last_turn_ordinal != 0 {
                    return Err(Error::InvalidInput);
                }
            }
            ArchiveRecordChange::Domain { .. } => {}
            ArchiveRecordChange::Turn { .. } => return Err(Error::InvalidInput),
        }
    }
    Ok(())
}
impl Store {
    /// Native access/selection checks precede this method. The authenticated
    /// project lifecycle and record guards are rechecked inside publication.
    /// This method cannot create a turn, reserve a request or return Fresh.
    #[allow(clippy::too_many_arguments)]
    pub fn publish_archive_project_metadata(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        publication_id: Uuid,
        project_id: Uuid,
        changes: &[ArchiveRecordChange],
        guards: &[ProjectionGuard],
    ) -> Result<ArchivePublicationReceipt> {
        self.dispatch_gate.validate(dispatch)?;
        blobs.validate_application_key(&self.key)?;
        validate_live_domain_sources(changes)?;
        let inputs_digest =
            inputs_digest(project_id, publication_id, publication_id, changes, guards)?;
        let key = key(publication_id);
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        activation(&tx)?;
        if let Some(proof) = inventory::authenticated_command_projection_in(&tx, &key, &key)? {
            let prior: ProjectMetadataRecord = serde_json::from_value(proof.projection)?;
            if proof.ownership != protected(project_id).ownership
                || prior.format != INDEXED_RECORD_FORMAT
                || prior.publication_id != publication_id
                || prior.project_id != project_id
                || prior.inputs_digest != inputs_digest
                || !hash(&prior.binding_digest)
            {
                return Err(Error::IdempotencyConflict);
            }
            return Ok(ArchivePublicationReceipt {
                publication_id,
                receipt: CommitResult {
                    duplicate: true,
                    ..proof.result
                },
            });
        }
        if activation(&tx)?.migration.is_some() {
            for change in changes {
                let blocked = match change {
                    ArchiveRecordChange::Conversation { record, .. } => {
                        self.archive_scope_blocked_in(&tx, project_id, record.conversation_id)?
                    }
                    _ => self.archive_cleanup_blocked_in(&tx, project_id)?,
                };
                if blocked {
                    return Err(Error::RequestClaimArchiveUnavailable);
                }
            }
        }
        let lifecycle_key = format!("project.lifecycle.v1.{project_id}");
        let lifecycle_revision =
            inventory::authenticated_latest_projection_in(&tx, &lifecycle_key)?
                .map_or(0, |proof| proof.result.revision);
        let lifecycle = ProjectionGuard {
            key: lifecycle_key,
            expected_revision: lifecycle_revision,
        };
        request_claims::active_lifecycle(&tx, &lifecycle)?;
        let batch = Batch::new(&tx, &self.key, project_id, publication_id, None, changes)?;
        batch.authenticate_bodies(blobs)?;
        batch.validate_heads(&tx, &self.key)?;
        validate_changes(&tx, &self.key, project_id, changes)?;
        index::validate_transitions(&tx, &self.key, changes)?;
        let value = serde_json::to_value(ProjectMetadataRecord {
            format: INDEXED_RECORD_FORMAT,
            publication_id,
            project_id,
            binding_digest: batch.digest()?,
            inputs_digest,
        })?;
        let events = [batch.event.clone()];
        let attribution = protected(project_id);
        let inventory = CommitInventory {
            primary: attribution.clone(),
            command: attribution,
            companions: BTreeMap::new(),
            events: vec![batch.event_attribution.clone()],
        };
        let mut guards = guards.to_vec();
        guards.push(lifecycle);
        let parent = commit_engine::PreparedCommit::new(
            &key,
            0,
            &key,
            &value,
            &events,
            &[],
            &guards,
            Some(&inventory),
            0,
        )?;
        let children = batch.prepared()?;
        batch.check_budget(&parent, &children, 0)?;
        let mut observer = |_| Ok(());
        let receipt = parent.apply(&tx, &self.key, &mut observer)?;
        if receipt.duplicate {
            return Err(Error::IntegrityFailed);
        }
        for child in children {
            if child.apply(&tx, &self.key, &mut observer)?.duplicate {
                return Err(Error::IntegrityFailed);
            }
        }
        index::publish(&tx, changes, &batch.binding)?;
        tx.commit()?;
        Ok(ArchivePublicationReceipt {
            publication_id,
            receipt,
        })
    }
}
