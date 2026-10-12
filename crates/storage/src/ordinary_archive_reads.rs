//! Bounded history views. No read result or cursor grants admission or proves
//! that an execution owner has released its external effects.
use super::*;
use hmac::{Hmac, Mac};
use serde::de::DeserializeOwned;

#[path = "ordinary_archive_pages.rs"]
mod pages;
pub use pages::*;
#[path = "ordinary_archive_append.rs"]
pub(super) mod append;
pub use append::ArchiveAppendBaseline;

#[path = "ordinary_archive_turn_identity.rs"]
mod turn_identity;
pub use turn_identity::ArchiveTurnIdentity;

#[derive(Debug)]
pub enum ArchiveRecordRead<T> {
    Present(T),
    RecoveryRequired { reason: RecoveryReason },
}
#[derive(Clone, Debug)]
pub struct ArchiveBodyView<T> {
    pub record: T,
    pub body: Vec<u8>,
    pub revision: u64,
    pub epoch: Uuid,
    pub lifecycle_revision: u64,
}
pub type ArchiveConversationView = ArchiveBodyView<IndexedConversationRecord>;
pub type ArchiveDomainView = ArchiveBodyView<ArchiveDomainRecord>;
#[derive(Clone, Debug)]
pub struct ArchiveActiveTurnView {
    pub record: ActiveTurnRecord,
    pub revision: u64,
    pub epoch: Uuid,
    pub lifecycle_revision: u64,
}

fn classify<T>(result: Result<T>) -> Result<ArchiveRecordRead<T>> {
    match result {
        Ok(value) => Ok(ArchiveRecordRead::Present(value)),
        Err(Error::RequestClaimArchiveUnavailable) => Ok(ArchiveRecordRead::RecoveryRequired {
            reason: RecoveryReason::ArchiveUnavailable,
        }),
        Err(
            Error::IntegrityFailed
            | Error::Json(_)
            | Error::BlobAuthenticationFailed
            | Error::Database(rusqlite::Error::FromSqlConversionFailure(..)),
        ) => Ok(ArchiveRecordRead::RecoveryRequired {
            reason: RecoveryReason::AuthenticationUnavailable,
        }),
        Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(ArchiveRecordRead::RecoveryRequired {
                reason: RecoveryReason::ContentUnavailable,
            })
        }
        Err(error) => Err(error),
    }
}
fn scope(c: &Connection, key_material: &[u8; 32], project: Uuid) -> Result<(Uuid, u64)> {
    if project.is_nil() {
        return Err(Error::InvalidInput);
    }
    let epoch = publication::activation(c)?.epoch;
    if request_claims::historical_root_epoch(c, key_material)? != Some(epoch) {
        return Err(Error::IntegrityFailed);
    }
    let key = format!("project.lifecycle.v1.{project}");
    let revision =
        inventory::authenticated_latest_projection_in(c, &key)?.map_or(0, |p| p.result.revision);
    request_claims::active_lifecycle(
        c,
        &ProjectionGuard {
            key,
            expected_revision: revision,
        },
    )?;
    Ok((epoch, revision))
}
fn record<T: DeserializeOwned>(
    c: &Connection,
    key_material: &[u8; 32],
    project: Uuid,
    key: &str,
) -> Result<(T, AuthenticatedLatestProjection)> {
    let proof = publication::bound_head_in(
        c,
        key_material,
        key,
        &InventoryOwnership::project(project.to_string()),
    )?
    .ok_or(Error::IntegrityFailed)?;
    let value = serde_json::from_value(proof.projection.clone())?;
    Ok((value, proof))
}
fn conversation(
    c: &Connection,
    key_material: &[u8; 32],
    project: Uuid,
    id: Uuid,
) -> Result<(IndexedConversationRecord, AuthenticatedLatestProjection)> {
    let (record, proof) = record::<IndexedConversationRecord>(
        c,
        key_material,
        project,
        &conversation_key(project, id),
    )?;
    record.validate().map_err(|_| Error::IntegrityFailed)?;
    if record.project_id != project || record.conversation_id != id {
        return Err(Error::IntegrityFailed);
    }
    Ok((record, proof))
}
fn active(
    c: &Connection,
    key_material: &[u8; 32],
    project: Uuid,
    id: Uuid,
) -> Result<(ActiveTurnRecord, AuthenticatedLatestProjection)> {
    let key = format!("{NAMESPACE}active.{project}.{id}");
    let (record, proof) = record::<ActiveTurnRecord>(c, key_material, project, &key)?;
    record.validate().map_err(|_| Error::IntegrityFailed)?;
    if record.project_id != project || record.conversation_id != id {
        return Err(Error::IntegrityFailed);
    }
    if let Some(identity) = &record.identity {
        let metadata = metadata_in(c, key_material, project, identity.request_id)?
            .ok_or(Error::IntegrityFailed)?;
        if metadata.identity != *identity {
            return Err(Error::IntegrityFailed);
        }
    }
    Ok((record, proof))
}

impl Store {
    pub fn read_archive_conversation(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        project: Uuid,
        id: Uuid,
    ) -> Result<ArchiveRecordRead<ArchiveConversationView>> {
        self.read_archive_conversation_bounded(dispatch, blobs, project, id, MAX_BODY_BYTES)
    }
    /// A lower caller byte ceiling is checked against the authenticated BlobRef
    /// before opening or allocating any body. This never enlarges archive limits.
    pub fn read_archive_conversation_bounded(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        project: Uuid,
        id: Uuid,
        max_body_bytes: u64,
    ) -> Result<ArchiveRecordRead<ArchiveConversationView>> {
        self.dispatch_gate.validate(dispatch)?;
        if id.is_nil() {
            return Err(Error::InvalidInput);
        }
        classify((|| {
            blobs.validate_application_key(&self.key)?;
            let mut c = self.lock()?;
            let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (epoch, lifecycle_revision) = scope(&tx, &self.key, project)?;
            let (record, proof) = conversation(&tx, &self.key, project, id)?;
            let body = authenticated_body_bounded(blobs, &record.body, max_body_bytes)?;
            tx.commit()?;
            Ok(ArchiveBodyView {
                record,
                body,
                revision: proof.result.revision,
                epoch,
                lifecycle_revision,
            })
        })())
    }
    pub fn read_archive_active_turn(
        &self,
        dispatch: &DispatchGuard<'_>,
        project: Uuid,
        id: Uuid,
    ) -> Result<ArchiveRecordRead<ArchiveActiveTurnView>> {
        self.dispatch_gate.validate(dispatch)?;
        if id.is_nil() {
            return Err(Error::InvalidInput);
        }
        classify((|| {
            let mut c = self.lock()?;
            let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (epoch, lifecycle_revision) = scope(&tx, &self.key, project)?;
            let (record, proof) = active(&tx, &self.key, project, id)?;
            tx.commit()?;
            Ok(ArchiveActiveTurnView {
                record,
                revision: proof.result.revision,
                epoch,
                lifecycle_revision,
            })
        })())
    }
    pub fn read_archive_domain(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        kind: ArchiveDomainKind,
        project: Uuid,
        id: Uuid,
    ) -> Result<ArchiveRecordRead<ArchiveDomainView>> {
        self.read_archive_domain_bounded(dispatch, blobs, kind, project, id, MAX_BODY_BYTES)
    }
    pub fn read_archive_domain_bounded(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        kind: ArchiveDomainKind,
        project: Uuid,
        id: Uuid,
        max_body_bytes: u64,
    ) -> Result<ArchiveRecordRead<ArchiveDomainView>> {
        self.dispatch_gate.validate(dispatch)?;
        if id.is_nil() {
            return Err(Error::InvalidInput);
        }
        classify((|| {
            blobs.validate_application_key(&self.key)?;
            let mut c = self.lock()?;
            let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let (epoch, lifecycle_revision) = scope(&tx, &self.key, project)?;
            let key = format!("{NAMESPACE}{}.{project}.{id}", kind.key());
            let (record, proof) = record::<ArchiveDomainRecord>(&tx, &self.key, project, &key)?;
            record.validate().map_err(|_| Error::IntegrityFailed)?;
            if record.kind != kind || record.project_id != project || record.id != id {
                return Err(Error::IntegrityFailed);
            }
            let body = authenticated_body_bounded(blobs, &record.body, max_body_bytes)?;
            tx.commit()?;
            Ok(ArchiveBodyView {
                record,
                body,
                revision: proof.result.revision,
                epoch,
                lifecycle_revision,
            })
        })())
    }
}

const MAX_CURSOR_BYTES: usize = 16 * 1024;
fn seal<T: Serialize>(key: &[u8; 32], kind: &str, value: &T) -> Result<String> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > MAX_CURSOR_BYTES {
        return Err(Error::InvalidInput);
    }
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
    mac.update(b"CodeSwitchOS/ordinary-archive/cursor/v1\0");
    mac.update(kind.as_bytes());
    mac.update(&[0]);
    mac.update(&bytes);
    Ok(format!(
        "{}.{}",
        hex::encode(&bytes),
        hex::encode(mac.finalize().into_bytes())
    ))
}
fn unseal<T: DeserializeOwned>(key: &[u8; 32], kind: &str, cursor: &str) -> Result<T> {
    if cursor.len() > MAX_CURSOR_BYTES * 2 + 65 {
        return Err(Error::InvalidInput);
    }
    let (data, tag) = cursor.split_once('.').ok_or(Error::InvalidInput)?;
    let bytes = hex::decode(data).map_err(|_| Error::InvalidInput)?;
    let tag = hex::decode(tag).map_err(|_| Error::InvalidInput)?;
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
    mac.update(b"CodeSwitchOS/ordinary-archive/cursor/v1\0");
    mac.update(kind.as_bytes());
    mac.update(&[0]);
    mac.update(&bytes);
    mac.verify_slice(&tag).map_err(|_| Error::InvalidInput)?;
    serde_json::from_slice(&bytes).map_err(|_| Error::InvalidInput)
}
fn page_limit(limit: usize) -> Result<()> {
    if limit == 0 || limit > 100 {
        Err(Error::InvalidInput)
    } else {
        Ok(())
    }
}

fn authenticated_body_bounded(
    blobs: &BlobStore,
    reference: &BlobRef,
    max_body_bytes: u64,
) -> Result<Vec<u8>> {
    if max_body_bytes == 0 || max_body_bytes > MAX_BODY_BYTES || reference.size > max_body_bytes {
        return Err(Error::InvalidInput);
    }
    authenticated_body(blobs, reference)
}
fn authenticated_body(blobs: &BlobStore, reference: &BlobRef) -> Result<Vec<u8>> {
    crate::evidence_read_budget::archive_body(reference)?;
    blobs.get(reference).map_err(|error| match error {
        Error::InvalidInput => Error::IntegrityFailed,
        other => other,
    })
}

#[cfg(test)]
#[path = "ordinary_archive_read_budget_tests.rs"]
mod budget_tests;
