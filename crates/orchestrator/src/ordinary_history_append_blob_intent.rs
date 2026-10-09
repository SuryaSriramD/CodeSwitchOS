//! Actual prepared append's expected ownership, under its original native gate.
use super::*;
use codeswitch_storage::DispatchGuard;
pub(super) fn retain(
    service: &CoordinatorService,
    session: &CoreSession,
    dispatch: &DispatchGuard<'_>,
    prepared: &PreparedOrdinaryHistoryAppend,
    intent: &ArchiveNewRequestIntent,
    lifecycle_revision: u64,
) -> Result<()> {
    service
        .store
        .retain_archive_append_blob_intent(
            dispatch,
            intent,
            session.instance(),
            session.generation(),
            &prepared.original,
            &prepared.content.changes,
            &prepared.guards,
            &ProjectionGuard {
                key: crate::project_lifecycle::project_lifecycle_key(
                    prepared.original.identity.project_id,
                ),
                expected_revision: lifecycle_revision,
            },
        )
        .map_err(persist)?;
    #[cfg(test)]
    at(Point::IntentRetained)?;
    Ok(())
}
#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ordinary_history) enum Point {
    IntentRetained,
    HeaderStored,
    BodiesStored,
    ClaimCommitted,
}
#[cfg(test)]
thread_local! { static FAIL: std::cell::Cell<Option<Point>> = const { std::cell::Cell::new(None) }; }
#[cfg(test)]
pub(in crate::ordinary_history) fn fail(point: Point) {
    FAIL.set(Some(point));
}
#[cfg(test)]
pub(super) fn at(point: Point) -> Result<()> {
    if FAIL.get() == Some(point) {
        FAIL.set(None);
        return Err(crate::Error::Persistence(
            "synthetic lost original append persistence reply".into(),
        ));
    }
    Ok(())
}
