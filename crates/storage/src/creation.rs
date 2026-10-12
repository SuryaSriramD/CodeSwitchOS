//! Current-open creation provenance, separate from historical FreshStore data.
//! This supplies no enrollment, inference, backup, update or installation grant.
use crate::{commit_engine::execution_receipts, Connection, DispatchGuard, Error, Result, Store};

pub(crate) struct CreationBinding {
    anchor_digest: String,
}
impl CreationBinding {
    /// Called only after this open both exclusively created the original leaf
    /// and committed the schema-zero bootstrap under the retained dispatch gate.
    pub(crate) fn from_bootstrap(connection: &Connection, key: &[u8; 32]) -> Result<Self> {
        Ok(Self {
            anchor_digest: execution_receipts::fresh_creation_anchor(connection, key)?,
        })
    }
}

/// One original in-memory creation observation. The borrow retains its actual
/// Store; JSON, a copied database or a saved FreshStore anchor cannot make one.
/// There is no Clone, serialized form or constructor accepting a path/Boolean.
/// A future consumer must independently retain and verify native app selection
/// and original application locks before using this provenance for enrollment.
pub struct FreshStoreCreation<'a> {
    store: &'a Store,
    binding: CreationBinding,
    archive_taken: bool,
    provider_taken: bool,
}
impl Store {
    /// Takes the only creation witness from this actual successful open. An
    /// existing empty leaf, reopen, migration and restored copy are unavailable.
    /// Losing the returned owner or failing authentication never remints it.
    pub fn take_fresh_creation(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<FreshStoreCreation<'_>> {
        self.validate_dispatch_guard(dispatch)?;
        let binding = self
            .creation
            .lock()
            .map_err(|_| Error::IntegrityFailed)?
            .take()
            .ok_or(Error::InvalidInput)?;
        let original = FreshStoreCreation {
            store: self,
            binding,
            archive_taken: false,
            provider_taken: false,
        };
        original.validate_for_store_with_dispatch(self, dispatch)?;
        Ok(original)
    }
}
impl FreshStoreCreation<'_> {
    /// Rechecks the original physical Store/guard and exact authenticated anchor.
    /// This proves current-open provenance only, not whole-installation novelty.
    pub fn validate_for_store_with_dispatch(
        &self,
        store: &Store,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<()> {
        if !std::ptr::eq(self.store, store) {
            return Err(Error::InvalidInput);
        }
        store.validate_dispatch_guard(dispatch)?;
        let connection = store.lock()?;
        if execution_receipts::fresh_creation_anchor(&connection, &store.key)?
            != self.binding.anchor_digest
        {
            return Err(Error::IntegrityFailed);
        }
        store.validate_dispatch_guard(dispatch)
    }
    /// Derive the single archive-bootstrap owner before consuming this same
    /// creation witness for enrollment. Failure spends this opportunity too.
    #[cfg(unix)]
    pub fn take_archive_bootstrap(
        &mut self,
        dispatch: &DispatchGuard<'_>,
        blobs: &crate::BlobStore,
    ) -> Result<crate::ordinary_archive::FreshArchiveBootstrap> {
        if self.archive_taken {
            return Err(Error::InvalidInput);
        }
        self.archive_taken = true;
        self.validate_for_store_with_dispatch(self.store, dispatch)?;
        crate::ordinary_archive::fresh_bootstrap_from_creation(
            self.store,
            dispatch,
            blobs,
            &self.binding.anchor_digest,
        )
    }
    /// One additional closed metadata derivative from this same creation. It
    /// neither consumes nor changes the archive derivative or enrollment order.
    #[cfg(unix)]
    pub fn take_provider_connections_bootstrap(
        &mut self,
        dispatch: &DispatchGuard<'_>,
        blobs: &crate::BlobStore,
    ) -> Result<crate::FreshProviderConnectionsBootstrap> {
        if self.provider_taken {
            return Err(Error::InvalidInput);
        }
        self.provider_taken = true;
        self.validate_for_store_with_dispatch(self.store, dispatch)?;
        crate::namespace_initialization::provider_connections::fresh::from_creation(
            self.store,
            dispatch,
            blobs,
            &self.binding.anchor_digest,
        )
    }
    /// Historical binding metadata only; these bytes cannot recreate this owner.
    pub fn original_anchor_digest(&self) -> &str {
        &self.binding.anchor_digest
    }
}

#[cfg(test)]
#[path = "creation_tests.rs"]
mod tests;
