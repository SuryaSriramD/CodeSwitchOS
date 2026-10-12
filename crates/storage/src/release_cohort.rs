//! Stable per-profile/encryption-key rollout identity. These records contain no
//! install permission. Current use also needs the exact native base-selection
//! borrow; restoring history never reconstructs a creation witness or owner.
use crate::{
    commit_engine::{execution_receipts, PreparedCommit},
    inventory, CommitInventory, CommitResult, CurrentReleaseBase, DispatchGuard, Error,
    FreshStoreCreation, InventoryAttribution, InventoryOwnership, NewEvent, Result, Store,
};
use hmac::{Hmac, Mac};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use uuid::Uuid;

const KEY: &str = "release.cohort.enrollment.v1";
const COMMAND: &str = "release-cohort:enrollment:v1";
const DOMAIN: &[u8] = b"CodeSwitchOS/release-cohort/per-profile-encryption-key/v1\0";
const SEMANTICS: &str = "application-profile-encryption-key-v1";
const MAX_RECORD: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    format: u32,
    request_id: Uuid,
    cohort_id: Uuid,
    semantics: String,
    creation_anchor_digest: String,
}

/// Historical observation only. Neither these identifiers nor serialized bytes
/// can construct a CurrentReleaseCohort, enroll another profile or plan a release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseCohortObservation {
    pub request_id: Uuid,
    pub cohort_id: Uuid,
    pub historical: bool,
    pub installation_available: bool,
}
impl Record {
    fn observation(&self) -> ReleaseCohortObservation {
        ReleaseCohortObservation {
            request_id: self.request_id,
            cohort_id: self.cohort_id,
            historical: true,
            installation_available: false,
        }
    }
}

/// Original in-memory enrollment attempt. The request is fixed by native code
/// before the first write, and the one-use creation witness is consumed here.
/// A failed/ambiguous attempt may inspect only this original, never retry write.
pub struct ReleaseCohortEnrollment<'store, 'lease> {
    store: &'store Store,
    base: CurrentReleaseBase<'store, 'lease>,
    creation: FreshStoreCreation<'store>,
    original: Record,
    attempted: bool,
}

/// Current native base plus authenticated immutable enrollment. No Clone,
/// serializer, path/UUID constructor or execution/installation grant exists.
/// A coherent manual whole-database transplant into a clean base remains outside
/// this provenance: cohort identity is per key/profile, not global installation.
pub struct CurrentReleaseCohort<'store, 'lease> {
    store: &'store Store,
    base: CurrentReleaseBase<'store, 'lease>,
    original: Record,
}

impl Store {
    pub fn prepare_release_cohort_enrollment<'store, 'lease>(
        &'store self,
        dispatch: &DispatchGuard<'_>,
        base: CurrentReleaseBase<'store, 'lease>,
        creation: FreshStoreCreation<'store>,
    ) -> Result<ReleaseCohortEnrollment<'store, 'lease>> {
        // The passed witness is consumed even if one of these checks refuses.
        self.validate_dispatch_guard(dispatch)?;
        validate_base(&base, self, dispatch)?;
        creation.validate_for_store_with_dispatch(self, dispatch)?;
        if read(self, dispatch)?.is_some() {
            return Err(Error::InvalidInput);
        }
        let original = Record {
            format: 1,
            request_id: Uuid::new_v4(),
            cohort_id: cohort_id(&self.key)?,
            semantics: SEMANTICS.into(),
            creation_anchor_digest: creation.original_anchor_digest().into(),
        };
        validate(&original, &self.key)?;
        validate_base(&base, self, dispatch)?;
        Ok(ReleaseCohortEnrollment {
            store: self,
            base,
            creation,
            original,
            attempted: false,
        })
    }

    /// Read-only historical inspection. Missing/corrupt/orphan evidence is an
    /// error, never permission to create an enrollment on a reopened store.
    pub fn inspect_release_cohort(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<ReleaseCohortObservation> {
        Ok(read(self, dispatch)?
            .ok_or(Error::IntegrityFailed)?
            .observation())
    }

    /// Existing enrollment is usable only together with this live native base
    /// borrow. Observations returned by inspection are intentionally not input.
    pub fn current_release_cohort<'store, 'lease>(
        &'store self,
        dispatch: &DispatchGuard<'_>,
        base: CurrentReleaseBase<'store, 'lease>,
    ) -> Result<CurrentReleaseCohort<'store, 'lease>> {
        validate_base(&base, self, dispatch)?;
        let original = read(self, dispatch)?.ok_or(Error::IntegrityFailed)?;
        validate_base(&base, self, dispatch)?;
        Ok(CurrentReleaseCohort {
            store: self,
            base,
            original,
        })
    }
}

impl ReleaseCohortEnrollment<'_, '_> {
    pub fn request_id(&self) -> Uuid {
        self.original.request_id
    }

    pub fn persist(&mut self, dispatch: &DispatchGuard<'_>) -> Result<ReleaseCohortObservation> {
        if self.attempted {
            return Err(Error::InvalidInput);
        }
        self.attempted = true;
        self.store.validate_dispatch_guard(dispatch)?;
        validate_base(&self.base, self.store, dispatch)?;
        self.creation
            .validate_for_store_with_dispatch(self.store, dispatch)?;
        if read(self.store, dispatch)?.is_some() {
            return Err(Error::IntegrityFailed);
        }
        let value = serde_json::to_value(&self.original)?;
        let events = events(&self.original)?;
        let inventory = attribution();
        fault(1)?;
        let receipt = self.store.commit_with_inventory_with_dispatch(
            dispatch,
            KEY,
            0,
            COMMAND,
            &value,
            &events,
            &[],
            &[],
            &inventory,
        )?;
        fault(2)?;
        validate_result(&receipt)?;
        if receipt.duplicate {
            return Err(Error::IntegrityFailed);
        }
        self.inspect_original(dispatch)
    }

    /// No commit/retry is performed, even when the first attempted write left
    /// no rows. Exact readback never changes this attempt's spent state.
    pub fn inspect_original(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<ReleaseCohortObservation> {
        if !self.attempted {
            return Err(Error::InvalidInput);
        }
        validate_base(&self.base, self.store, dispatch)?;
        let current = read(self.store, dispatch)?.ok_or(Error::IntegrityFailed)?;
        if current != self.original {
            return Err(Error::IntegrityFailed);
        }
        validate_base(&self.base, self.store, dispatch)?;
        Ok(current.observation())
    }
}

impl CurrentReleaseCohort<'_, '_> {
    pub fn revalidate_with_dispatch(
        &self,
        store: &Store,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<()> {
        if !std::ptr::eq(self.store, store) {
            return Err(Error::DispatchGuardMismatch);
        }
        validate_base(&self.base, store, dispatch)?;
        if read(store, dispatch)?.as_ref() != Some(&self.original) {
            return Err(Error::IntegrityFailed);
        }
        validate_base(&self.base, store, dispatch)
    }

    /// An observed identifier only; the typed planner must retain this owner and
    /// revalidate it together with the actual installed-release verifier.
    pub fn cohort_id_with_dispatch(
        &self,
        store: &Store,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<Uuid> {
        self.revalidate_with_dispatch(store, dispatch)?;
        Ok(self.original.cohort_id)
    }
}

/// Narrow fixed native recipe read for the current-creation archive bootstrap.
/// The caller separately proves the complete closed original/survivor set.
pub(crate) fn archive_bootstrap_original(c: &Connection, key: &[u8; 32]) -> Result<(Uuid, String)> {
    let record = read_in(c, key)?.ok_or(Error::IntegrityFailed)?;
    Ok((record.request_id, record.creation_anchor_digest))
}

fn validate_base(
    base: &CurrentReleaseBase<'_, '_>,
    store: &Store,
    dispatch: &DispatchGuard<'_>,
) -> Result<()> {
    store.validate_dispatch_guard(dispatch)?;
    base.revalidate_with_dispatch(store, dispatch)
        .map_err(|_| Error::IntegrityFailed)
}

fn cohort_id(key: &[u8; 32]) -> Result<Uuid> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::IntegrityFailed)?;
    mac.update(DOMAIN);
    let digest = mac.finalize().into_bytes();
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    // RFC UUID variant with custom version8; no random assignment or UUID input.
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(Uuid::from_bytes(bytes))
}

fn validate(record: &Record, key: &[u8; 32]) -> Result<()> {
    if record.format != 1
        || record.request_id.is_nil()
        || record.request_id.get_version_num() != 4
        || record.cohort_id != cohort_id(key)?
        || record.semantics != SEMANTICS
        || record.creation_anchor_digest.len() != 64
        || !record
            .creation_anchor_digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || serde_json::to_vec(record)?.len() > MAX_RECORD
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
fn validate_result(result: &CommitResult) -> Result<()> {
    if result.revision != 1
        || result.first_sequence.is_none()
        || result.first_sequence != result.last_sequence
    {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}
fn attribution() -> CommitInventory {
    let application = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    CommitInventory {
        primary: application.clone(),
        command: application.clone(),
        companions: Default::default(),
        events: vec![application],
    }
}
fn events(record: &Record) -> Result<[NewEvent; 1]> {
    Ok([NewEvent::new(
        "application",
        "releaseCohortEnrolled",
        serde_json::to_value(record)?,
    )])
}

fn read(store: &Store, dispatch: &DispatchGuard<'_>) -> Result<Option<Record>> {
    store.validate_dispatch_guard(dispatch)?;
    let mut c = store.lock()?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
    let result = read_in(&tx, &store.key)?;
    tx.commit()?;
    store.validate_dispatch_guard(dispatch)?;
    Ok(result)
}
fn read_in(c: &Connection, key: &[u8; 32]) -> Result<Option<Record>> {
    // Always query the fixed original, even when the head disappeared. Exact
    // retained inventory/commit-only evidence is not an unused new UUID slot.
    let original = inventory::authenticated_command_projection_in(c, KEY, COMMAND)?;
    let current = inventory::authenticated_latest_projection_in(c, KEY)?;
    let (original, current) = match (original, current) {
        (None, None) => return Ok(None),
        (Some(original), Some(current)) => (original, current),
        _ => return Err(Error::IntegrityFailed),
    };
    let owner = attribution().primary.ownership;
    if current.command_id != COMMAND
        || original.ownership != owner
        || current.ownership != owner
        || original.projection != current.projection
        || original.result != current.result
        || serde_json::to_vec(&original.projection)?.len() > MAX_RECORD
    {
        return Err(Error::IntegrityFailed);
    }
    validate_result(&original.result)?;
    let record: Record = serde_json::from_value(original.projection.clone())?;
    validate(&record, key)?;
    if execution_receipts::fresh_creation_anchor(c, key)? != record.creation_anchor_digest {
        return Err(Error::IntegrityFailed);
    }
    let events = events(&record)?;
    let inventory = attribution();
    let prepared = PreparedCommit::new(
        KEY,
        0,
        COMMAND,
        &original.projection,
        &events,
        &[],
        &[],
        Some(&inventory),
        0,
    )?;
    // Read-only exact P/Q authentication. No commit call, Q rewrite, current
    // execution-head substitution or global-history census is needed here.
    execution_receipts::authenticate_duplicate(c, key, &prepared)?;
    Ok(Some(record))
}

#[cfg(not(test))]
fn fault(_: u8) -> Result<()> {
    Ok(())
}
#[cfg(test)]
thread_local! { static FAULT: std::cell::Cell<u8> = const { std::cell::Cell::new(0) }; }
#[cfg(test)]
fn fault(at: u8) -> Result<()> {
    if FAULT.get() == at {
        FAULT.set(0);
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}

#[cfg(test)]
#[path = "release_cohort_tests.rs"]
mod tests;
