//! Rebuildable discovery columns are always derived from authenticated typed
//! records. Their absence is never evidence that a request is unused.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::ordinary_archive) struct CatalogHead {
    pub format: u32,
    pub project_id: Uuid,
    pub generation: u64,
    pub conversation_count: u64,
}
pub(in crate::ordinary_archive) fn catalog_key(project: Uuid) -> String {
    format!("{NAMESPACE}catalog.{project}")
}
pub(super) fn catalog_head(
    c: &Connection,
    key_material: &[u8; 32],
    project: Uuid,
    publication: Uuid,
    changes: &[ArchiveRecordChange],
    ordinal: usize,
) -> Result<Option<Child>> {
    let mut changed = false;
    let mut added = 0u64;
    for change in changes {
        if let ArchiveRecordChange::Conversation { record, .. } = change {
            match bound_head_in(
                c,
                key_material,
                &record.key(),
                &InventoryOwnership::project(project.to_string()),
            )? {
                Some(proof) => {
                    let old: IndexedConversationRecord = serde_json::from_value(proof.projection)?;
                    old.validate()?;
                    if proof.ownership != InventoryOwnership::project(project.to_string())
                        || old.project_id != record.project_id
                        || old.conversation_id != record.conversation_id
                    {
                        return Err(Error::IntegrityFailed);
                    }
                    changed |= old.catalog != record.catalog;
                }
                None => {
                    changed = true;
                    added += 1;
                }
            }
        }
    }
    if !changed {
        return Ok(None);
    }
    let key = catalog_key(project);
    let (revision, count) =
        match bound_head_in(c, key_material, &key, &protected(project).ownership)? {
            Some(proof) => {
                let head: CatalogHead = serde_json::from_value(proof.projection)?;
                if proof.ownership != protected(project).ownership
                    || head.format != INDEXED_RECORD_FORMAT
                    || head.project_id != project
                    || head.generation != proof.result.revision
                {
                    return Err(Error::IntegrityFailed);
                }
                (proof.result.revision, head.conversation_count)
            }
            None => {
                let present: bool = c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM ordinary_archive_catalog WHERE project_id=?1)",
                    [project.to_string()],
                    |r| r.get(0),
                )?;
                if present {
                    return Err(Error::IntegrityFailed);
                }
                (0, 0)
            }
        };
    if revision >= i64::MAX as u64 {
        return Err(Error::InvalidInput);
    }
    let count = count
        .checked_add(added)
        .filter(|n| *n <= i64::MAX as u64)
        .ok_or(Error::InvalidInput)?;
    let attribution = protected(project);
    Ok(Some(Child {
        record: BoundRecord {
            key,
            command_id: format!("ordinary-record:{publication}:{ordinal}"),
            expected_revision: revision,
            projection: serde_json::to_value(CatalogHead {
                format: INDEXED_RECORD_FORMAT,
                project_id: project,
                generation: revision + 1,
                conversation_count: count,
            })?,
            attribution: attribution.clone(),
        },
        inventory: CommitInventory {
            primary: attribution.clone(),
            command: attribution,
            companions: BTreeMap::new(),
            events: vec![],
        },
    }))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::ordinary_archive) struct ActiveHead {
    pub format: u32,
    pub project_id: Uuid,
    pub generation: u64,
    pub active_count: u64,
}
pub(in crate::ordinary_archive) fn active_key(project: Uuid) -> String {
    format!("{NAMESPACE}active-index.{project}")
}
pub(super) fn active_head(
    c: &Connection,
    key_material: &[u8; 32],
    project: Uuid,
    publication: Uuid,
    changes: &[ArchiveRecordChange],
    ordinal: usize,
) -> Result<Option<Child>> {
    let mut delta = 0i64;
    let mut changed = false;
    for change in changes {
        if let ArchiveRecordChange::ActiveTurn { record, .. } = change {
            let previous = bound_head_in(
                c,
                key_material,
                &record.key(),
                &InventoryOwnership::project(project.to_string()),
            )?
            .map(|p| serde_json::from_value::<ActiveTurnRecord>(p.projection))
            .transpose()?;
            let old = previous.as_ref().and_then(|p| p.identity.as_ref());
            if old != record.identity.as_ref() {
                changed = true;
                delta += i64::from(record.identity.is_some()) - i64::from(old.is_some());
            }
        }
    }
    if !changed {
        return Ok(None);
    }
    let key = active_key(project);
    let (revision, count) =
        match bound_head_in(c, key_material, &key, &protected(project).ownership)? {
            Some(proof) => {
                let head: ActiveHead = serde_json::from_value(proof.projection)?;
                if head.format != INDEXED_RECORD_FORMAT
                    || head.project_id != project
                    || head.generation != proof.result.revision
                    || head.active_count > i64::MAX as u64
                {
                    return Err(Error::IntegrityFailed);
                }
                (head.generation, head.active_count as i64)
            }
            None => {
                let present: bool = c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM ordinary_archive_active WHERE project_id=?1)",
                    [project.to_string()],
                    |r| r.get(0),
                )?;
                if present {
                    return Err(Error::IntegrityFailed);
                }
                (0, 0)
            }
        };
    let count = count
        .checked_add(delta)
        .filter(|n| *n >= 0)
        .ok_or(Error::IntegrityFailed)?;
    if revision >= i64::MAX as u64 {
        return Err(Error::InvalidInput);
    }
    let attribution = protected(project);
    Ok(Some(Child {
        record: BoundRecord {
            key,
            command_id: format!("ordinary-record:{publication}:{ordinal}"),
            expected_revision: revision,
            projection: serde_json::to_value(ActiveHead {
                format: INDEXED_RECORD_FORMAT,
                project_id: project,
                generation: revision + 1,
                active_count: count as u64,
            })?,
            attribution: attribution.clone(),
        },
        inventory: CommitInventory {
            primary: attribution.clone(),
            command: attribution,
            companions: BTreeMap::new(),
            events: vec![],
        },
    }))
}

pub(super) fn validate_transitions(
    c: &Connection,
    key_material: &[u8; 32],
    changes: &[ArchiveRecordChange],
) -> Result<()> {
    for change in changes {
        match change {
            ArchiveRecordChange::Conversation { record, .. } => {
                if let Some(proof) = bound_head_in(
                    c,
                    key_material,
                    &record.key(),
                    &InventoryOwnership::project(record.project_id.to_string()),
                )? {
                    let old: IndexedConversationRecord = serde_json::from_value(proof.projection)?;
                    old.validate()?;
                    if record.last_turn_ordinal < old.last_turn_ordinal
                        || record.last_turn_ordinal > old.last_turn_ordinal.saturating_add(1)
                        || (old.first_turn.is_some() && record.first_turn != old.first_turn)
                        || record.closed_through_ordinal < old.closed_through_ordinal
                        || record.closed_through_ordinal
                            > old.closed_through_ordinal.saturating_add(1)
                        || record.redaction_generation != old.redaction_generation
                    {
                        return Err(Error::InvalidInput);
                    }
                    if record.closed_through_ordinal != old.closed_through_ordinal
                        && !changes.iter().any(|change| matches!(change, ArchiveRecordChange::Turn { record: turn, .. }
                            if turn.identity.project_id == record.project_id && turn.identity.conversation_id == record.conversation_id
                                && turn.closed && turn.ordinal == record.closed_through_ordinal)) {
                        return Err(Error::InvalidInput);
                    }
                    if record.last_turn_ordinal != old.last_turn_ordinal && !changes.iter().any(|change| matches!(change, ArchiveRecordChange::Turn { expected_revision:0, record:turn } if turn.identity.project_id == record.project_id && turn.identity.conversation_id == record.conversation_id && turn.ordinal == record.last_turn_ordinal)) {
                        return Err(Error::InvalidInput);
                    }
                } else if record.closed_through_ordinal != 0
                    || record.last_turn_ordinal > 1
                    || record.redaction_generation != 1
                {
                    return Err(Error::InvalidInput);
                }
            }
            ArchiveRecordChange::Turn { record, .. } => {
                if let Some(proof) = bound_head_in(c, key_material, &record.key(), &InventoryOwnership::project(record.identity.project_id.to_string()))? {
                    let old: IndexedTurnRecord = serde_json::from_value(proof.projection)?;
                    old.validate()?;
                    if old.identity != record.identity || old.ordinal != record.ordinal || (old.closed && old != *record) {
                        return Err(Error::InvalidInput);
                    }
                    if record.closed && !old.closed
                        && !changes.iter().any(|change| matches!(change, ArchiveRecordChange::Conversation { record: conversation, .. }
                            if conversation.project_id == record.identity.project_id && conversation.conversation_id == record.identity.conversation_id
                                && conversation.closed_through_ordinal == record.ordinal)) {
                        return Err(Error::InvalidInput);
                    }
                } else if !changes.iter().any(|change| matches!(change, ArchiveRecordChange::Conversation { record: conversation, .. }
                    if conversation.project_id == record.identity.project_id && conversation.conversation_id == record.identity.conversation_id
                        && conversation.last_turn_ordinal == record.ordinal && conversation.closed_through_ordinal.checked_add(1) == Some(record.ordinal) && (record.ordinal != 1 || conversation.first_turn.as_ref() == Some(&record.identity)))) {
                    return Err(Error::InvalidInput);
                }
            }
            ArchiveRecordChange::ActiveTurn { record, .. } => {
                let previous = bound_head_in(
                    c,
                    key_material,
                    &record.key(),
                    &InventoryOwnership::project(record.project_id.to_string()),
                )?
                .map(|proof| serde_json::from_value::<ActiveTurnRecord>(proof.projection))
                .transpose()?;
                if let Some(previous) = &previous {
                    previous.validate()?;
                    if previous.project_id != record.project_id
                        || previous.conversation_id != record.conversation_id
                    {
                        return Err(Error::IntegrityFailed);
                    }
                }
                if let Some(identity) = &record.identity {
                    if previous
                        .as_ref()
                        .and_then(|old| old.identity.as_ref())
                        .is_some_and(|old| old != identity)
                    {
                        return Err(Error::InvalidInput);
                    }
                    // Closing a visible turn does not settle its execution owner.
                    // A retained same-identity pointer needs no body rewrite.
                    if previous.as_ref().and_then(|old| old.identity.as_ref()) != Some(identity)
                        && !changes.iter().any(|change| matches!(change, ArchiveRecordChange::Turn { record:turn, .. } if &turn.identity == identity)) {
                        return Err(Error::InvalidInput);
                    }
                } else if previous.is_none() {
                    if !changes.iter().any(|change| matches!(change, ArchiveRecordChange::Conversation { record:conversation, .. } if conversation.project_id == record.project_id && conversation.conversation_id == record.conversation_id && conversation.last_turn_ordinal == 0)) {
                        return Err(Error::InvalidInput);
                    }
                }
                // Native execution authority decides whether a pointer can be
                // cleared. This history record never grants writer release.
            }
            ArchiveRecordChange::Domain { .. } => {}
        }
    }
    Ok(())
}

pub(super) fn publish(
    tx: &rusqlite::Transaction<'_>,
    changes: &[ArchiveRecordChange],
    binding: &PublicationBinding,
) -> Result<()> {
    for (index, change) in changes.iter().enumerate() {
        let command = &binding
            .records
            .get(index)
            .ok_or(Error::IntegrityFailed)?
            .command_id;
        match change {
            ArchiveRecordChange::Conversation {
                expected_revision,
                record,
            } => {
                let phase = record
                    .catalog
                    .phase
                    .map(|value| {
                        serde_json::to_value(value)
                            .map(|v| v.as_str().unwrap_or_default().to_owned())
                    })
                    .transpose()?;
                tx.execute("INSERT INTO ordinary_archive_catalog(project_id,conversation_id,record_command_id,record_revision,title,title_folded,provider,updated_at,phase,needs_attention) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) ON CONFLICT(project_id,conversation_id) DO UPDATE SET record_command_id=excluded.record_command_id,record_revision=excluded.record_revision,title=excluded.title,title_folded=excluded.title_folded,provider=excluded.provider,updated_at=excluded.updated_at,phase=excluded.phase,needs_attention=excluded.needs_attention", params![record.project_id.to_string(),record.conversation_id.to_string(),command,expected_revision+1,record.catalog.title,record.catalog.title.to_lowercase(),record.catalog.provider.key(),record.catalog.updated_at,phase,record.catalog.needs_attention])?;
            }
            ArchiveRecordChange::Turn {
                expected_revision,
                record,
            } => {
                tx.execute("INSERT INTO ordinary_archive_turns(project_id,conversation_id,ordinal,turn_id,request_id,record_command_id,record_revision,closed) VALUES(?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(project_id,turn_id) DO UPDATE SET record_command_id=excluded.record_command_id,record_revision=excluded.record_revision,closed=excluded.closed", params![record.identity.project_id.to_string(),record.identity.conversation_id.to_string(),record.ordinal,record.identity.turn_id.to_string(),record.identity.request_id.to_string(),command,expected_revision+1,record.closed])?;
            }
            ArchiveRecordChange::ActiveTurn {
                expected_revision,
                record,
            } => {
                if let Some(identity) = &record.identity {
                    tx.execute("INSERT INTO ordinary_archive_active(project_id,conversation_id,request_id,record_command_id,record_revision) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(project_id,conversation_id) DO UPDATE SET request_id=excluded.request_id,record_command_id=excluded.record_command_id,record_revision=excluded.record_revision",params![record.project_id.to_string(),record.conversation_id.to_string(),identity.request_id.to_string(),command,expected_revision+1])?;
                } else {
                    tx.execute("DELETE FROM ordinary_archive_active WHERE project_id=?1 AND conversation_id=?2",params![record.project_id.to_string(),record.conversation_id.to_string()])?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}
