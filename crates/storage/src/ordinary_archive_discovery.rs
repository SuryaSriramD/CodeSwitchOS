//! Discovery is rebuildable. Verified returned rows do not prove filtered range
//! completeness and must never be used to decide that a request UUID is unused.
use super::*;
use rusqlite::types::Value as SqlValue;

#[derive(Clone, Debug)]
pub struct ArchiveCatalogQuery {
    /// Native caller must resolve its authorized scope before constructing this.
    /// Every project's current lifecycle is then authenticated before ranking.
    pub project_ids: Vec<Uuid>,
    pub query: String,
    pub provider: Option<ArchiveProvider>,
    pub conversation_id: Option<Uuid>,
    pub limit: usize,
    pub cursor: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveDiscoveryHealth {
    /// Each returned row is exact authenticated history. Filtered range
    /// completeness against malicious index deletion is not asserted.
    ReturnedRecordsAuthenticated,
}
#[derive(Clone, Debug)]
pub struct ArchiveCatalogEntry {
    pub record: IndexedConversationRecord,
    pub revision: u64,
}
#[derive(Clone, Debug)]
pub struct ArchiveCatalogPage {
    pub entries: Vec<ArchiveCatalogEntry>,
    pub next_cursor: Option<String>,
    pub health: ArchiveDiscoveryHealth,
}
#[derive(Clone, Debug)]
pub struct ArchiveActivePageQuery {
    pub project_ids: Vec<Uuid>,
    pub limit: usize,
    pub cursor: Option<String>,
}
#[derive(Clone, Debug)]
pub struct ArchiveActivePage {
    pub entries: Vec<ArchiveActiveTurnView>,
    pub next_cursor: Option<String>,
    pub health: ArchiveDiscoveryHealth,
}
#[derive(Serialize)]
struct ProjectScope {
    project_id: Uuid,
    lifecycle_revision: u64,
    generation: u64,
    count: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscoveryCursor {
    scope_digest: String,
    updated_at: u64,
    conversation_id: Uuid,
    project_id: Uuid,
    seen: u64,
}
fn scopes(
    c: &Connection,
    key: &[u8; 32],
    projects: &[Uuid],
    active_index: bool,
) -> Result<(Uuid, Vec<ProjectScope>)> {
    if projects.is_empty() || projects.len() > 64 || projects.iter().any(Uuid::is_nil) {
        return Err(Error::InvalidInput);
    }
    let mut projects = projects.to_vec();
    projects.sort_unstable();
    projects.dedup();
    let mut scopes = Vec::new();
    let epoch = publication::activation(c)?.epoch;
    for project in projects {
        let (current, life) = scope(c, key, project)?;
        if current != epoch {
            return Err(Error::IntegrityFailed);
        }
        let head_key = if active_index {
            publication::index::active_key(project)
        } else {
            publication::index::catalog_key(project)
        };
        let proof = publication::bound_head_in(c, key, &head_key, &protected(project).ownership)?;
        let (generation, count) = match proof {
            Some(proof) if active_index => {
                let head: publication::index::ActiveHead =
                    serde_json::from_value(proof.projection)?;
                if head.format != INDEXED_RECORD_FORMAT
                    || head.project_id != project
                    || head.generation != proof.result.revision
                {
                    return Err(Error::IntegrityFailed);
                }
                (head.generation, head.active_count)
            }
            Some(proof) => {
                let head: publication::index::CatalogHead =
                    serde_json::from_value(proof.projection)?;
                if head.format != INDEXED_RECORD_FORMAT
                    || head.project_id != project
                    || head.generation != proof.result.revision
                {
                    return Err(Error::IntegrityFailed);
                }
                (head.generation, head.conversation_count)
            }
            None => (0, 0),
        };
        if count > i64::MAX as u64 {
            return Err(Error::IntegrityFailed);
        }
        scopes.push(ProjectScope {
            project_id: project,
            lifecycle_revision: life,
            generation,
            count,
        });
    }
    Ok((epoch, scopes))
}
fn scope_digest(value: &impl Serialize) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(value)?)))
}
fn parameter(values: &mut Vec<SqlValue>, value: SqlValue) -> String {
    values.push(value);
    format!("?{}", values.len())
}
fn project_parameters(scopes: &[ProjectScope], values: &mut Vec<SqlValue>) -> String {
    scopes
        .iter()
        .map(|scope| parameter(values, SqlValue::Text(scope.project_id.to_string())))
        .collect::<Vec<_>>()
        .join(",")
}
fn total(scopes: &[ProjectScope]) -> Result<u64> {
    scopes.iter().try_fold(0u64, |total, s| {
        total.checked_add(s.count).ok_or(Error::IntegrityFailed)
    })
}
fn discovery_result<T>(result: Result<T>) -> Result<ArchiveRecordRead<T>> {
    match classify(result)? {
        ArchiveRecordRead::RecoveryRequired {
            reason: RecoveryReason::AuthenticationUnavailable,
        } => Ok(ArchiveRecordRead::RecoveryRequired {
            reason: RecoveryReason::DiscoveryRepairRequired,
        }),
        value => Ok(value),
    }
}
impl Store {
    pub fn archive_catalog_page(
        &self,
        dispatch: &DispatchGuard<'_>,
        query: &ArchiveCatalogQuery,
    ) -> Result<ArchiveRecordRead<ArchiveCatalogPage>> {
        self.dispatch_gate.validate(dispatch)?;
        page_limit(query.limit)?;
        if query.query.len() > 256
            || query.query.chars().any(char::is_control)
            || query.conversation_id.is_some_and(|id| id.is_nil())
        {
            return Err(Error::InvalidInput);
        }
        discovery_result((|| {
            let mut c = self.lock()?;
            let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (epoch, scopes) = scopes(&tx, &self.key, &query.project_ids, false)?;
            let folded = query.query.trim().to_lowercase();
            let digest = scope_digest(&(
                epoch,
                &scopes,
                &folded,
                query.provider,
                query.conversation_id,
                query.limit,
            ))?;
            let cursor = query
                .cursor
                .as_ref()
                .map(|value| unseal::<DiscoveryCursor>(&self.key, "catalog", value))
                .transpose()?;
            if cursor
                .as_ref()
                .is_some_and(|cursor| cursor.scope_digest != digest)
            {
                return Err(Error::InvalidInput);
            }
            let mut values = Vec::new();
            let projects = project_parameters(&scopes, &mut values);
            let mut sql=format!("SELECT project_id,conversation_id,record_command_id,record_revision,title,title_folded,provider,updated_at,phase,needs_attention FROM ordinary_archive_catalog WHERE project_id IN ({projects})");
            if !folded.is_empty() {
                sql.push_str(&format!(
                    " AND instr(title_folded,{})>0",
                    parameter(&mut values, SqlValue::Text(folded.clone()))
                ));
            }
            if let Some(provider) = query.provider {
                sql.push_str(&format!(
                    " AND provider={}",
                    parameter(&mut values, SqlValue::Text(provider.key().to_owned()))
                ));
            }
            if let Some(id) = query.conversation_id {
                sql.push_str(&format!(
                    " AND conversation_id={}",
                    parameter(&mut values, SqlValue::Text(id.to_string()))
                ));
            }
            if let Some(cursor) = &cursor {
                let time = parameter(&mut values, SqlValue::Integer(cursor.updated_at as i64));
                let conversation = parameter(
                    &mut values,
                    SqlValue::Text(cursor.conversation_id.to_string()),
                );
                let project = parameter(&mut values, SqlValue::Text(cursor.project_id.to_string()));
                sql.push_str(&format!(" AND (updated_at<{time} OR (updated_at={time} AND (conversation_id>{conversation} OR (conversation_id={conversation} AND project_id>{project}))))"));
            }
            let limit = parameter(&mut values, SqlValue::Integer(query.limit as i64));
            sql.push_str(&format!(
                " ORDER BY updated_at DESC,conversation_id,project_id LIMIT {limit}"
            ));
            let rows = {
                let mut statement = tx.prepare(&sql)?;
                let rows = statement
                    .query_map(rusqlite::params_from_iter(values), |r| {
                        Ok((
                            text_at(r, 0, 36)?,
                            text_at(r, 1, 36)?,
                            text_at(r, 2, 256)?,
                            r.get::<_, u64>(3)?,
                            text_at(r, 4, 1024)?,
                            text_at(r, 5, 4096)?,
                            text_at(r, 6, 16)?,
                            r.get::<_, u64>(7)?,
                            if r.get_ref(8)?.data_type() == rusqlite::types::Type::Null {
                                None
                            } else {
                                Some(text_at(r, 8, 32)?)
                            },
                            r.get::<_, bool>(9)?,
                        ))
                    })?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                rows
            };
            let mut entries = Vec::new();
            for (
                project,
                id,
                command,
                revision,
                title,
                folded_title,
                provider,
                time,
                phase,
                attention,
            ) in rows
            {
                let project = Uuid::parse_str(&project).map_err(|_| Error::IntegrityFailed)?;
                let id = Uuid::parse_str(&id).map_err(|_| Error::IntegrityFailed)?;
                let (record, proof) = conversation(&tx, &self.key, project, id)?;
                let expected_phase = record
                    .catalog
                    .phase
                    .map(serde_json::to_value)
                    .transpose()?
                    .and_then(|v| v.as_str().map(str::to_owned));
                if proof.command_id != command
                    || proof.result.revision != revision
                    || record.catalog.title != title
                    || record.catalog.title.to_lowercase() != folded_title
                    || record.catalog.provider.key() != provider
                    || record.catalog.updated_at != time
                    || expected_phase != phase
                    || record.catalog.needs_attention != attention
                {
                    return Err(Error::IntegrityFailed);
                }
                entries.push(ArchiveCatalogEntry { record, revision });
            }
            let seen = cursor
                .as_ref()
                .map_or(0, |cursor| cursor.seen)
                .checked_add(entries.len() as u64)
                .ok_or(Error::IntegrityFailed)?;
            let unfiltered =
                folded.is_empty() && query.provider.is_none() && query.conversation_id.is_none();
            if unfiltered
                && (seen > total(&scopes)?
                    || (entries.len() < query.limit && seen != total(&scopes)?))
            {
                return Err(Error::IntegrityFailed);
            }
            let next_cursor =
                if entries.len() == query.limit && (!unfiltered || seen < total(&scopes)?) {
                    let last = &entries.last().ok_or(Error::IntegrityFailed)?.record;
                    Some(seal(
                        &self.key,
                        "catalog",
                        &DiscoveryCursor {
                            scope_digest: digest,
                            updated_at: last.catalog.updated_at,
                            conversation_id: last.conversation_id,
                            project_id: last.project_id,
                            seen,
                        },
                    )?)
                } else {
                    None
                };
            tx.commit()?;
            Ok(ArchiveCatalogPage {
                entries,
                next_cursor,
                health: ArchiveDiscoveryHealth::ReturnedRecordsAuthenticated,
            })
        })())
    }
    pub fn archive_active_page(
        &self,
        dispatch: &DispatchGuard<'_>,
        query: &ArchiveActivePageQuery,
    ) -> Result<ArchiveRecordRead<ArchiveActivePage>> {
        self.dispatch_gate.validate(dispatch)?;
        page_limit(query.limit)?;
        discovery_result((|| {
            let mut c = self.lock()?;
            let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (epoch, scopes) = scopes(&tx, &self.key, &query.project_ids, true)?;
            let digest = scope_digest(&(epoch, &scopes, query.limit))?;
            let cursor = query
                .cursor
                .as_ref()
                .map(|value| unseal::<DiscoveryCursor>(&self.key, "active", value))
                .transpose()?;
            if cursor
                .as_ref()
                .is_some_and(|cursor| cursor.scope_digest != digest)
            {
                return Err(Error::InvalidInput);
            }
            let mut values = Vec::new();
            let projects = project_parameters(&scopes, &mut values);
            let mut sql=format!("SELECT project_id,conversation_id,request_id,record_command_id,record_revision FROM ordinary_archive_active WHERE project_id IN ({projects})");
            if let Some(cursor) = &cursor {
                let conversation = parameter(
                    &mut values,
                    SqlValue::Text(cursor.conversation_id.to_string()),
                );
                let project = parameter(&mut values, SqlValue::Text(cursor.project_id.to_string()));
                sql.push_str(&format!(" AND (conversation_id>{conversation} OR (conversation_id={conversation} AND project_id>{project}))"));
            }
            let limit = parameter(&mut values, SqlValue::Integer(query.limit as i64));
            sql.push_str(&format!(
                " ORDER BY conversation_id,project_id LIMIT {limit}"
            ));
            let rows = {
                let mut statement = tx.prepare(&sql)?;
                let rows = statement
                    .query_map(rusqlite::params_from_iter(values), |r| {
                        Ok((
                            text_at(r, 0, 36)?,
                            text_at(r, 1, 36)?,
                            text_at(r, 2, 36)?,
                            text_at(r, 3, 256)?,
                            r.get::<_, u64>(4)?,
                        ))
                    })?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                rows
            };
            let mut entries = Vec::new();
            for (project, id, request, command, revision) in rows {
                let project = Uuid::parse_str(&project).map_err(|_| Error::IntegrityFailed)?;
                let id = Uuid::parse_str(&id).map_err(|_| Error::IntegrityFailed)?;
                let (record, proof) = active(&tx, &self.key, project, id)?;
                if record
                    .identity
                    .as_ref()
                    .is_none_or(|identity| identity.request_id.to_string() != request)
                    || proof.command_id != command
                    || proof.result.revision != revision
                {
                    return Err(Error::IntegrityFailed);
                }
                let lifecycle_revision = scopes
                    .iter()
                    .find(|scope| scope.project_id == project)
                    .ok_or(Error::IntegrityFailed)?
                    .lifecycle_revision;
                entries.push(ArchiveActiveTurnView {
                    record,
                    revision,
                    epoch,
                    lifecycle_revision,
                });
            }
            let seen = cursor
                .as_ref()
                .map_or(0, |cursor| cursor.seen)
                .checked_add(entries.len() as u64)
                .ok_or(Error::IntegrityFailed)?;
            let total = total(&scopes)?;
            if seen > total || (entries.len() < query.limit && seen != total) {
                return Err(Error::IntegrityFailed);
            }
            let next_cursor = if seen < total {
                let last = &entries.last().ok_or(Error::IntegrityFailed)?.record;
                Some(seal(
                    &self.key,
                    "active",
                    &DiscoveryCursor {
                        scope_digest: digest,
                        updated_at: 0,
                        conversation_id: last.conversation_id,
                        project_id: last.project_id,
                        seen,
                    },
                )?)
            } else {
                None
            };
            tx.commit()?;
            Ok(ArchiveActivePage {
                entries,
                next_cursor,
                health: ArchiveDiscoveryHealth::ReturnedRecordsAuthenticated,
            })
        })())
    }
}
