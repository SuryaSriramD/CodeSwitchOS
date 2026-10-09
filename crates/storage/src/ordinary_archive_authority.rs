//! A discovery or mutable head points only at a retained original record. The
//! full parent binding must independently match protected publication metadata.
use super::*;

pub(in crate::ordinary_archive) fn bound_head_in(
    c: &Connection,
    key_material: &[u8; 32],
    key: &str,
    owner: &InventoryOwnership,
) -> Result<Option<AuthenticatedLatestProjection>> {
    let Some(proof) = inventory::authenticated_latest_projection_in(c, key)? else {
        return Ok(None);
    };
    if proof.ownership != *owner || owner.projects.len() != 1 {
        return Err(Error::IntegrityFailed);
    }
    let project = Uuid::parse_str(&owner.projects[0]).map_err(|_| Error::IntegrityFailed)?;
    let mut parts = proof.command_id.split(':');
    if parts.next() != Some("ordinary-record") {
        return Err(Error::IntegrityFailed);
    }
    let publication = parts
        .next()
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or(Error::IntegrityFailed)?;
    let ordinal = parts
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .ok_or(Error::IntegrityFailed)?;
    if publication.is_nil()
        || ordinal >= MAX_PUBLICATION_RECORDS
        || parts.next().is_some()
        || proof.command_id != format!("ordinary-record:{publication}:{ordinal}")
    {
        return Err(Error::IntegrityFailed);
    }
    let fresh_key = request_key(publication);
    let update_key = publication_key(publication);
    let metadata_key = project_metadata::key(publication);
    let raw_key: Option<String> = c
        .query_row(
            "SELECT projection_key FROM commands WHERE command_id=?1",
            [publication.to_string()],
            |r| bounded_text(r, 0, 256),
        )
        .optional()?;
    let fresh = if raw_key.as_deref() == Some(&fresh_key) {
        inventory::authenticated_command_projection_in(c, &fresh_key, &publication.to_string())?
    } else {
        None
    };
    let update = inventory::authenticated_command_projection_in(c, &update_key, &update_key)?;
    let metadata = inventory::authenticated_command_projection_in(c, &metadata_key, &metadata_key)?;
    let historical = if raw_key.as_deref() == Some(migration::bodies::KEY) {
        migration::bodies::original_binding(c, key_material, publication, project)?
    } else {
        None
    };
    let is_historical = historical.is_some();
    let (parent, originating_request, digest) = match (fresh, update, metadata, historical) {
        (Some(parent), None, None, None) => {
            let request = metadata_in(c, key_material, project, publication)?
                .ok_or(Error::IntegrityFailed)?;
            let digest = request.publication_digest.ok_or(Error::IntegrityFailed)?;
            (parent, Some(publication), digest)
        }
        (None, Some(parent), None, None) => {
            let update: UpdateRecord = serde_json::from_value(parent.projection.clone())?;
            if update.format != INDEXED_RECORD_FORMAT
                || update.publication_id != publication
                || update.project_id != project
                || !hash(&update.binding_digest)
                || !hash(&update.inputs_digest)
            {
                return Err(Error::IntegrityFailed);
            }
            if let Some(native) = &update.native_settlement {
                native.validate(&update)?;
            }
            let original = metadata_in(c, key_material, project, update.originating_request_id)?
                .ok_or(Error::IntegrityFailed)?;
            validate_update_origin(c, key_material, &original)?;
            (
                parent,
                Some(update.originating_request_id),
                update.binding_digest,
            )
        }
        (None, None, Some(parent), None) => {
            let metadata: project_metadata::ProjectMetadataRecord =
                serde_json::from_value(parent.projection.clone())?;
            if metadata.format != INDEXED_RECORD_FORMAT
                || metadata.publication_id != publication
                || metadata.project_id != project
                || !hash(&metadata.binding_digest)
                || !hash(&metadata.inputs_digest)
            {
                return Err(Error::IntegrityFailed);
            }
            (parent, None, metadata.binding_digest)
        }
        (None, None, None, Some(value)) => value,
        _ => return Err(Error::IntegrityFailed),
    };
    let parent_owner = if is_historical {
        InventoryOwnership {
            application: true,
            projects: vec![],
        }
    } else {
        protected(project).ownership
    };
    if parent.ownership != parent_owner {
        return Err(Error::IntegrityFailed);
    }
    let sequence = parent.result.first_sequence.ok_or(Error::IntegrityFailed)?;
    if sequence == 0
        || parent
            .result
            .last_sequence
            .is_none_or(|last| last < sequence || last > sequence.saturating_add(1))
    {
        return Err(Error::IntegrityFailed);
    }
    let (event_project, kind, payload) = c
        .query_row(
            "SELECT project_id,kind,payload_json FROM events WHERE sequence=?1",
            [sequence],
            |r| {
                Ok((
                    bounded_text(r, 0, 256)?,
                    bounded_text(r, 1, 256)?,
                    bounded_text(r, 2, METADATA_BYTES)?,
                ))
            },
        )
        .optional()?
        .ok_or(Error::IntegrityFailed)?;
    let binding: PublicationBinding = serde_json::from_str(&payload)?;
    if event_project != project.to_string()
        || kind != BINDING_EVENT
        || binding.format != INDEXED_RECORD_FORMAT
        || binding.publication_id != publication
        || binding.originating_request_id != originating_request
        || binding.project_id != project
        || binding.records.is_empty()
        || binding.records.len() > MAX_PUBLICATION_RECORDS
        || binding_digest(&binding)? != digest
    {
        return Err(Error::IntegrityFailed);
    }
    let record = binding.records.get(ordinal).ok_or(Error::IntegrityFailed)?;
    if record.key != key
        || record.command_id != proof.command_id
        || record.expected_revision.checked_add(1) != Some(proof.result.revision)
        || record.projection != proof.projection
        || record.attribution.ownership != *owner
        || inventory::retained_attribution_in(c, InventoryRecordKind::Command, &proof.command_id)?
            != record.attribution
        || inventory::retained_attribution_in(c, InventoryRecordKind::Projection, key)?
            != record.attribution
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(Some(proof))
}

fn bounded_text(row: &rusqlite::Row<'_>, column: usize, limit: usize) -> rusqlite::Result<String> {
    let text = row
        .get_ref(column)?
        .as_str()
        .map_err(|_| rusqlite::Error::InvalidQuery)?;
    if text.len() > limit {
        return Err(rusqlite::Error::InvalidQuery);
    }
    crate::evidence_read_budget::charge(text.len())?;
    Ok(text.to_owned())
}
