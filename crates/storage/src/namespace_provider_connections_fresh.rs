//! Current-open, single-use exception to the recovery-backup requirement. Only
//! an actually empty creation and the exact cohort -> beginCore startup recipe
//! can reach this metadata initializer. No saved form recreates this owner.
use super::*;
use crate::commit_engine::execution_receipts::census_range::{fresh_archive, resume};
const COHORT: &str = "release.cohort.enrollment.v1";
const COHORT_ORIGINAL: &str = "release-cohort:enrollment:v1";
pub struct FreshProviderConnectionsBootstrap {
    instance: Uuid,
    anchor: String,
    creation_digest: String,
    original: Uuid,
    files: Option<crate::blobs::inventory::Inventory>,
    attempted: bool,
}
impl FreshProviderConnectionsBootstrap {
    /// Original metadata identity only; never a reissuance constructor.
    pub fn original_request_id(&self) -> Uuid {
        self.original
    }
}
pub(super) fn dormant(c: &Connection, b: &mut Budget) -> Result<()> {
    const EXPECTED: [(&str, i64); 8] = [
        ("canonical_chat_evidence", 1),
        ("compact_activity_receipts", 1),
        ("conversation_admission", 1),
        ("direct_chat_journal", 2),
        ("execution_continuity", 1),
        ("ordinary_archive_records", 2),
        ("project_lifecycle", 1),
        ("request_claim_archive", 1),
    ];
    if c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? != 9 {
        return Err(Error::IntegrityFailed);
    }
    let mut query =
        c.prepare("SELECT format,version FROM storage_format_versions ORDER BY format LIMIT 9")?;
    let mut rows = query.query([])?;
    for (name, version) in EXPECTED {
        b.charge(512)?;
        let row = rows.next()?.ok_or(Error::IntegrityFailed)?;
        if bounded_text(row, 0, 256)? != name || row.get::<_, i64>(1)? != version {
            return Err(Error::IntegrityFailed);
        }
    }
    if rows.next()?.is_some() {
        return Err(Error::IntegrityFailed);
    }
    for table in [
        "request_claim_nodes",
        "request_claim_roots",
        "ordinary_archive_catalog",
        "ordinary_archive_turns",
        "ordinary_archive_active",
    ] {
        b.charge(512)?;
        if c.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table})"), [], |r| {
            r.get::<_, bool>(0)
        })? {
            return Err(Error::IntegrityFailed);
        }
    }
    if c.query_row("SELECT count(*) FROM request_claim_head",[],|r|r.get::<_,u64>(0))?!=1
        || c.query_row("SELECT revision!=0 OR commit_digest IS NOT NULL FROM request_claim_head WHERE singleton=1",[],|r|r.get::<_,bool>(0))? { return Err(Error::IntegrityFailed); }
    Ok(())
}
pub(crate) fn from_creation(
    store: &Store,
    gate: &DispatchGuard<'_>,
    blobs: &BlobStore,
    anchor: &str,
) -> Result<FreshProviderConnectionsBootstrap> {
    store.validate_dispatch_guard(gate)?;
    blobs.validate_fresh_archive_location(store, gate)?;
    let mut b = Budget::new();
    let mut files = blobs.open_inventory(&store.key)?;
    if files.next(&store.key, &mut |n| b.charge(n))?.is_some() {
        return Err(Error::IntegrityFailed);
    }
    let c = store.lock()?;
    dormant(&c, &mut b)?;
    if execution_receipts::fresh_creation_anchor(&c, &store.key)? != anchor {
        return Err(Error::IntegrityFailed);
    }
    let creation_digest = fresh_archive::authenticate(&c, &store.key, &[], &mut |n| b.charge(n))?;
    files.binding()?;
    b.charge(0)?;
    store.validate_dispatch_guard(gate)?;
    Ok(FreshProviderConnectionsBootstrap {
        instance: store.archive_instance,
        anchor: anchor.into(),
        creation_digest,
        original: Uuid::new_v4(),
        files: Some(files),
        attempted: false,
    })
}
impl Store {
    /// No archive freeze or provider authorization is performed. The caller must
    /// still retain the actual native startup locks and keep runtime unpublished.
    /// A crash loses this fresh opportunity; historical recovery reads only the
    /// exact committed original, and an uncommitted retry needs a live backup.
    #[allow(clippy::too_many_arguments)]
    pub fn initialize_empty_provider_connections_from_creation_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        base: &CurrentReleaseBase<'_, '_>,
        creation: &mut FreshProviderConnectionsBootstrap,
        run: &mut NativeNamespaceCensus,
        native_core: (Uuid, u64),
        guards: &[ProjectionGuard],
    ) -> Result<NativeNamespaceReceipt> {
        self.initialize_empty_provider_connections_from_creation_observed(
            gate,
            base,
            creation,
            run,
            native_core,
            guards,
            &mut |_| Ok(()),
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn initialize_empty_provider_connections_from_creation_observed(
        &self,
        gate: &DispatchGuard<'_>,
        base: &CurrentReleaseBase<'_, '_>,
        creation: &mut FreshProviderConnectionsBootstrap,
        run: &mut NativeNamespaceCensus,
        native_core: (Uuid, u64),
        guards: &[ProjectionGuard],
        observer: &mut impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<NativeNamespaceReceipt> {
        if creation.attempted {
            return Err(Error::InvalidInput);
        }
        creation.attempted = true;
        base.revalidate_with_dispatch(self, gate)
            .map_err(|_| Error::IntegrityFailed)?;
        if creation.instance != self.archive_instance
            || run.instance != self.archive_instance
            || run.original != creation.original
            || run.selection != NativeNamespaceSelection::ProviderConnections
            || !run.progress()?.complete
            || run.scan.namespace_writes() != 0
        {
            return Err(Error::IntegrityFailed);
        }
        let files = creation.files.take().ok_or(Error::IntegrityFailed)?;
        let mut b = Budget::new();
        let c = self.lock()?;
        if stamp(&c)? != run.stamp {
            return Err(Error::IntegrityFailed);
        }
        dormant(&c, &mut b)?;
        if execution_receipts::fresh_creation_anchor(&c, &self.key)? != creation.anchor {
            return Err(Error::IntegrityFailed);
        }
        original_companion::charge_original(&c, COHORT, COHORT_ORIGINAL, &mut |n| b.charge(n))?;
        let (cohort_request, anchor) =
            crate::release_cohort::archive_bootstrap_original(&c, &self.key)?;
        if anchor != creation.anchor {
            return Err(Error::IntegrityFailed);
        }
        let checkpoint = resume::current(
            &c,
            &self.key,
            COHORT,
            COHORT_ORIGINAL,
            Some(native_core),
            &mut |n| b.charge(n),
        )?
        .ok_or(Error::IntegrityFailed)?;
        if guards != [checkpoint.guard()] {
            return Err(Error::IntegrityFailed);
        }
        let closed_source_digest = fresh_archive::authenticate(
            &c,
            &self.key,
            &[
                (COHORT, COHORT_ORIGINAL),
                (CORE, checkpoint.original_command()),
            ],
            &mut |n| b.charge(n),
        )?;
        let directory_binding = files.binding()?;
        let recovery = Recovery::Fresh {
            creation_instance: creation.instance,
            anchor_digest: creation.anchor.clone(),
            creation_digest: creation.creation_digest.clone(),
            original: creation.original,
            cohort_request,
            core_original: checkpoint.original_command().into(),
            directory_binding,
            closed_source_digest,
        };
        let authority = Authority {
            stamp: run.stamp,
            source_digest: run.scan.digest().into(),
            marker: 1,
            recovery,
            fresh_files: Some(files),
        };
        b.charge(0)?;
        drop(c);
        base.revalidate_with_dispatch(self, gate)
            .map_err(|_| Error::IntegrityFailed)?;
        let value = empty(run.original, run.scan.digest())?;
        self.initialize_native_namespace_with_provider(
            gate,
            run,
            &value,
            guards,
            Some(authority),
            observer,
        )
    }
}
#[cfg(test)]
#[path = "namespace_provider_connections_fresh_tests.rs"]
mod tests;
