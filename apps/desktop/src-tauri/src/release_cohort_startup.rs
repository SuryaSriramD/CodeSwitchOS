//! The actual startup worker's one enrollment attempt, before Store publication.
//! Only current-open creation plus its original locked base can write. These
//! outcomes retain an original identifier for recovery; they grant nothing.
use super::StartupControl;
use crate::application_lock::ApplicationLockLease;
use codeswitch_storage::{
    ordinary_archive::PendingFreshArchiveBootstrap, BlobStore, DispatchGuard,
    FreshProviderConnectionsBootstrap, ReleaseCohortEnrollment, ReleaseCohortObservation, Store,
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Stage {
    #[default]
    Uninspected,
    Inspecting,
    ExistingObserved,
    Recorded,
    RecoveredOriginal,
    Unavailable,
    RecoveryRequired,
}

/// Private historical status, never input to CurrentReleaseCohort or a planner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Observation {
    pub(super) stage: Stage,
    pub(super) request: Option<Uuid>,
    /// Historical identity of a prepared, unpersisted archive recipe only.
    pub(super) archive_original: Option<Uuid>,
}

impl StartupControl {
    /// Called synchronously by the original startup worker after its guarded
    /// opening boundary and before moving Store into CoordinatorService. The
    /// caller retains the same base/selected lease acquired before Store open.
    /// Unavailable enrollment does not prevent ordinary read-only app startup.
    #[cfg(test)]
    pub(crate) fn retain_release_cohort(&self, store: &Store, locks: &ApplicationLockLease) {
        drop(self.retain_release_cohort_original(store, locks, None));
    }
    /// Actual pre-publication caller. Preparation performs no archive write or
    /// cutover. The returned owner must not be persisted by an unqualified
    /// consumer binary: its freeze would block the legacy writer.
    #[cfg(test)]
    pub(crate) fn retain_release_cohort_and_prepare_archive(
        &self,
        store: &Store,
        locks: &ApplicationLockLease,
        blobs: &BlobStore,
    ) -> Option<PendingFreshArchiveBootstrap> {
        self.retain_release_cohort_original(store, locks, Some(blobs))
            .and_then(|value| value.0)
    }
    /// Preserve the archive preparation order while returning only the separate
    /// one-use provider metadata derivative to this same unpublished worker.
    pub(crate) fn retain_release_cohort_and_prepare_provider(
        &self,
        store: &Store,
        locks: &ApplicationLockLease,
        blobs: &BlobStore,
    ) -> Option<FreshProviderConnectionsBootstrap> {
        self.retain_release_cohort_original(store, locks, Some(blobs))
            .and_then(|value| value.1)
    }
    fn retain_release_cohort_original(
        &self,
        store: &Store,
        locks: &ApplicationLockLease,
        blobs: Option<&BlobStore>,
    ) -> Option<(
        Option<PendingFreshArchiveBootstrap>,
        Option<FreshProviderConnectionsBootstrap>,
    )> {
        let Ok(mut state) = self.release_cohort.lock() else {
            // A panic/lost outcome cannot reopen this original attempt.
            return None;
        };
        if state.stage != Stage::Uninspected {
            return None;
        }
        state.stage = Stage::Inspecting; // Before guard/selection/creation use.
        if self.stop_token().is_cancelled() {
            state.stage = Stage::Unavailable;
            return None;
        }
        let ApplicationLockLease::Retained {
            selected: None,
            base: base_lease,
        } = locks
        else {
            state.stage = Stage::Unavailable;
            return None;
        };
        let Ok(dispatch) = store.dispatch_guard() else {
            state.stage = Stage::RecoveryRequired;
            return None;
        };
        let Ok(base) = store.release_base_with_dispatch(&dispatch, base_lease) else {
            state.stage = Stage::Unavailable;
            return None;
        };
        let mut creation = match store.take_fresh_creation(&dispatch) {
            Ok(creation) => creation,
            Err(_) => {
                // This branch is read-only regardless of why creation refused.
                // Missing rows/legacy history never cause a write or reroll.
                state.stage = Stage::Unavailable;
                if let Ok(observed) =
                    store
                        .current_release_cohort(&dispatch, base)
                        .and_then(|current| {
                            current.revalidate_with_dispatch(store, &dispatch)?;
                            store.inspect_release_cohort(&dispatch)
                        })
                {
                    state.request = Some(observed.request_id);
                    state.stage = Stage::ExistingObserved;
                }
                return None;
            }
        };
        // The archive derivative comes from this exact live creation before
        // enrollment consumes it. Its refusal does not block cohort enrollment.
        let archive =
            blobs.and_then(|blobs| creation.take_archive_bootstrap(&dispatch, blobs).ok());
        let provider = blobs.and_then(|blobs| {
            creation
                .take_provider_connections_bootstrap(&dispatch, blobs)
                .ok()
        });
        let Ok(mut original) = store.prepare_release_cohort_enrollment(&dispatch, base, creation)
        else {
            state.stage = Stage::RecoveryRequired;
            return None;
        };
        // The original native UUID remains in the startup owner even if the
        // first persistence call panics, fails or loses its successful reply.
        state.request = Some(original.request_id());
        state.stage = Stage::RecoveryRequired;
        if self.stop_token().is_cancelled() {
            return None;
        }
        match persist_original(&mut original, &dispatch) {
            Ok(observed) if exact(&state, &observed) => state.stage = Stage::Recorded,
            Ok(_) => {}
            Err(_) => {
                // At most one exact readback. Never call persist again, even if
                // there are no rows, and never mint a second request UUID.
                if original
                    .inspect_original(&dispatch)
                    .is_ok_and(|observed| exact(&state, &observed))
                {
                    state.stage = Stage::RecoveredOriginal;
                }
            }
        }
        if !matches!(state.stage, Stage::Recorded | Stage::RecoveredOriginal)
            || self.stop_token().is_cancelled()
        {
            return None;
        }
        let prepared = archive.and_then(|archive| {
            let base = store
                .release_base_with_dispatch(&dispatch, base_lease)
                .ok()?;
            store
                .prepare_fresh_archive_bootstrap(&dispatch, &base, archive)
                .ok()
        });
        state.archive_original = prepared.as_ref().map(|value| value.original_request_id());
        Some((prepared, provider))
    }
}

fn exact(original: &Observation, observed: &ReleaseCohortObservation) -> bool {
    original.request == Some(observed.request_id)
        && observed.historical
        && !observed.installation_available
}

fn persist_original(
    original: &mut ReleaseCohortEnrollment<'_, '_>,
    dispatch: &DispatchGuard<'_>,
) -> codeswitch_storage::Result<ReleaseCohortObservation> {
    #[cfg(test)]
    if FAULT.get() == 1 {
        FAULT.set(0);
        return Err(codeswitch_storage::Error::IntegrityFailed);
    }
    let observed = original.persist(dispatch)?;
    #[cfg(test)]
    if FAULT.get() == 3 {
        FAULT.set(0);
        panic!("synthetic lost startup owner after committed enrollment");
    }
    #[cfg(test)]
    if FAULT.get() == 2 {
        FAULT.set(0);
        return Err(codeswitch_storage::Error::IntegrityFailed);
    }
    Ok(observed)
}

#[cfg(test)]
thread_local! { static FAULT: std::cell::Cell<u8> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
#[path = "release_cohort_startup_tests.rs"]
mod tests;
