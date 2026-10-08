use super::*;

#[path = "ordinary_archive_discovery.rs"]
mod discovery;
pub use discovery::*;

#[derive(Clone, Debug)]
pub struct ArchiveTurnPageRequest {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub limit: usize,
    pub cursor: Option<String>,
}
#[derive(Clone, Debug)]
pub struct ArchiveTurnView {
    pub record: IndexedTurnRecord,
    pub body: Vec<u8>,
    pub revision: u64,
}
/// Exact current turn state, independent of frozen closed-history pages. Empty
/// still carries authenticated scope and conversation revision evidence.
#[derive(Clone, Debug)]
pub struct ArchiveLatestTurnView {
    pub turn: Option<ArchiveTurnView>,
    pub epoch: Uuid,
    pub lifecycle_revision: u64,
    pub conversation_revision: u64,
}

#[derive(Clone, Debug)]
pub struct ArchiveTurnPage {
    /// Newest first; active controls are loaded independently.
    pub turns: Vec<ArchiveTurnView>,
    pub through_ordinal: u64,
    pub next_cursor: Option<String>,
}
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TurnCursor {
    epoch: Uuid,
    project_id: Uuid,
    conversation_id: Uuid,
    lifecycle_revision: u64,
    redaction_generation: u64,
    through: u64,
    before: u64,
    limit: usize,
}
pub(super) fn latest_record_in(
    c: &Connection,
    key_material: &[u8; 32],
    project: Uuid,
    conversation_id: Uuid,
    header: &IndexedConversationRecord,
) -> Result<Option<(IndexedTurnRecord, AuthenticatedLatestProjection)>> {
    Ok(if header.last_turn_ordinal == 0 {
        let any:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM ordinary_archive_turns WHERE project_id=?1 AND conversation_id=?2)",params![project.to_string(),conversation_id.to_string()],|r|r.get(0))?;
        if any {
            return Err(Error::IntegrityFailed);
        }
        None
    } else {
        let (id, request_id, command, revision, closed)=c.query_row("SELECT turn_id,request_id,record_command_id,record_revision,closed FROM ordinary_archive_turns WHERE project_id=?1 AND conversation_id=?2 AND ordinal=?3",params![project.to_string(),conversation_id.to_string(),header.last_turn_ordinal],|r|Ok((text_at(r,0,36)?,text_at(r,1,36)?,text_at(r,2,256)?,r.get::<_,u64>(3)?,r.get::<_,bool>(4)?))).optional()?.ok_or(Error::IntegrityFailed)?;
        let turn_id = Uuid::parse_str(&id).map_err(|_| Error::IntegrityFailed)?;
        let (record, proof) =
            record::<IndexedTurnRecord>(c, key_material, project, &turn_key(project, turn_id))?;
        record.validate().map_err(|_| Error::IntegrityFailed)?;
        if record.identity.project_id != project
            || record.identity.conversation_id != conversation_id
            || record.identity.turn_id != turn_id
            || record.identity.request_id.to_string() != request_id
            || record.ordinal != header.last_turn_ordinal
            || record.closed != closed
            || record.closed != (record.ordinal <= header.closed_through_ordinal)
            || proof.command_id != command
            || proof.result.revision != revision
        {
            return Err(Error::IntegrityFailed);
        }
        let original = metadata_in(c, key_material, project, record.identity.request_id)?
            .ok_or(Error::IntegrityFailed)?;
        if original.identity != record.identity {
            return Err(Error::IntegrityFailed);
        }
        Some((record, proof))
    })
}
impl Store {
    pub fn read_archive_latest_turn(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        project: Uuid,
        conversation_id: Uuid,
    ) -> Result<ArchiveRecordRead<ArchiveLatestTurnView>> {
        self.dispatch_gate.validate(dispatch)?;
        if project.is_nil() || conversation_id.is_nil() {
            return Err(Error::InvalidInput);
        }
        classify((|| {
            blobs.validate_application_key(&self.key)?;
            let mut c = self.lock()?;
            let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (epoch, lifecycle_revision) = scope(&tx, &self.key, project)?;
            let (header, header_proof) = conversation(&tx, &self.key, project, conversation_id)?;
            let turn = latest_record_in(&tx, &self.key, project, conversation_id, &header)?
                .map(|(record, proof)| {
                    let body = authenticated_body(blobs, &record.body)?;
                    Ok::<_, Error>(ArchiveTurnView {
                        record,
                        body,
                        revision: proof.result.revision,
                    })
                })
                .transpose()?;
            let conversation_revision = header_proof.result.revision;
            tx.commit()?;
            Ok(ArchiveLatestTurnView {
                turn,
                epoch,
                lifecycle_revision,
                conversation_revision,
            })
        })())
    }

    pub fn archive_turn_page(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        request: &ArchiveTurnPageRequest,
    ) -> Result<ArchiveRecordRead<ArchiveTurnPage>> {
        self.dispatch_gate.validate(dispatch)?;
        page_limit(request.limit)?;
        if request.project_id.is_nil() || request.conversation_id.is_nil() {
            return Err(Error::InvalidInput);
        }
        classify((|| {
            blobs.validate_application_key(&self.key)?;
            let mut c = self.lock()?;
            let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (epoch, lifecycle_revision) = scope(&tx, &self.key, request.project_id)?;
            let (header, _) =
                conversation(&tx, &self.key, request.project_id, request.conversation_id)?;
            let cursor = match &request.cursor {
                Some(value) => {
                    let cursor: TurnCursor = unseal(&self.key, "turns", value)?;
                    if cursor.epoch != epoch
                        || cursor.project_id != request.project_id
                        || cursor.conversation_id != request.conversation_id
                        || cursor.lifecycle_revision != lifecycle_revision
                        || cursor.redaction_generation != header.redaction_generation
                        || cursor.limit != request.limit
                        || cursor.through > header.closed_through_ordinal
                        || cursor.before == 0
                        || cursor.before > cursor.through.saturating_add(1)
                    {
                        return Err(Error::InvalidInput);
                    }
                    cursor
                }
                None => TurnCursor {
                    epoch,
                    project_id: request.project_id,
                    conversation_id: request.conversation_id,
                    lifecycle_revision,
                    redaction_generation: header.redaction_generation,
                    through: header.closed_through_ordinal,
                    before: header.closed_through_ordinal + 1,
                    limit: request.limit,
                },
            };
            let rows = {
                let mut statement=tx.prepare("SELECT ordinal,turn_id,request_id,record_command_id,record_revision FROM ordinary_archive_turns WHERE project_id=?1 AND conversation_id=?2 AND closed=1 AND ordinal<?3 AND ordinal<=?4 ORDER BY ordinal DESC LIMIT ?5")?;
                let rows = statement
                    .query_map(
                        params![
                            request.project_id.to_string(),
                            request.conversation_id.to_string(),
                            cursor.before,
                            cursor.through,
                            request.limit
                        ],
                        |r| {
                            Ok((
                                r.get::<_, u64>(0)?,
                                text_at(r, 1, 36)?,
                                text_at(r, 2, 36)?,
                                text_at(r, 3, 256)?,
                                r.get::<_, u64>(4)?,
                            ))
                        },
                    )?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                rows
            };
            let mut expected = cursor.before - 1;
            let mut bytes = 0u64;
            let mut turns = Vec::new();
            for (ordinal, turn_id, request_id, command, revision) in rows {
                if ordinal != expected {
                    return Err(Error::IntegrityFailed);
                }
                let id = Uuid::parse_str(&turn_id).map_err(|_| Error::IntegrityFailed)?;
                let (record, proof) = record::<IndexedTurnRecord>(
                    &tx,
                    &self.key,
                    request.project_id,
                    &turn_key(request.project_id, id),
                )?;
                record.validate().map_err(|_| Error::IntegrityFailed)?;
                if record.identity.project_id != request.project_id
                    || record.identity.conversation_id != request.conversation_id
                    || record.identity.turn_id != id
                    || record.identity.request_id.to_string() != request_id
                    || record.ordinal != ordinal
                    || !record.closed
                    || proof.command_id != command
                    || proof.result.revision != revision
                {
                    return Err(Error::IntegrityFailed);
                }
                let original = metadata_in(
                    &tx,
                    &self.key,
                    request.project_id,
                    record.identity.request_id,
                )?
                .ok_or(Error::IntegrityFailed)?;
                if original.identity != record.identity {
                    return Err(Error::IntegrityFailed);
                }
                if bytes
                    .checked_add(record.body.size)
                    .is_none_or(|n| n > MAX_BODY_BYTES)
                {
                    break;
                }
                let body = authenticated_body(blobs, &record.body)?;
                bytes += record.body.size;
                turns.push(ArchiveTurnView {
                    record,
                    body,
                    revision,
                });
                expected -= 1;
            }
            // A short index page cannot silently skip a missing retained turn.
            if expected > 0 && turns.len() < request.limit && turns.is_empty() {
                return Err(Error::IntegrityFailed);
            }
            if expected > 0 && turns.len() < request.limit {
                let next:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM ordinary_archive_turns WHERE project_id=?1 AND conversation_id=?2 AND ordinal=?3 AND closed=1)",params![request.project_id.to_string(),request.conversation_id.to_string(),expected],|r|r.get(0))?;
                if !next {
                    return Err(Error::IntegrityFailed);
                }
            }
            let next_cursor = if expected > 0 {
                Some(seal(
                    &self.key,
                    "turns",
                    &TurnCursor {
                        before: expected + 1,
                        ..cursor
                    },
                )?)
            } else {
                None
            };
            let through_ordinal = cursor.through;
            tx.commit()?;
            Ok(ArchiveTurnPage {
                turns,
                through_ordinal,
                next_cursor,
            })
        })())
    }
}
fn text_at(row: &rusqlite::Row<'_>, column: usize, limit: usize) -> rusqlite::Result<String> {
    let value = row.get_ref(column)?;
    let text = value.as_str().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(column, value.data_type(), Box::new(error))
    })?;
    if text.len() > limit {
        return Err(rusqlite::Error::FromSqlConversionFailure(
            column,
            value.data_type(),
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "archive index metadata exceeds bound",
            )),
        ));
    }
    Ok(text.to_owned())
}
