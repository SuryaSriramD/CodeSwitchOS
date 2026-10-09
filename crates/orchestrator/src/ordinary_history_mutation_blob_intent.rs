//! Actual existing native recipe's durable expected references, before puts.
use super::*;
pub(super) fn retain(
    service: &CoordinatorService,
    session: &CoreSession,
    dispatch: &DispatchGuard<'_>,
    prepared: &PreparedOrdinaryHistoryUpdate,
) -> Result<()> {
    service
        .store
        .retain_archive_mutation_blob_intent(
            dispatch,
            prepared.publication,
            &prepared.source.original,
            prepared.source.conversation.epoch,
            session.instance(),
            session.generation(),
            &prepared.content.changes,
            &prepared.guards,
            &ProjectionGuard {
                key: crate::project_lifecycle::project_lifecycle_key(
                    prepared.source.original.identity.project_id,
                ),
                expected_revision: prepared.source.conversation.lifecycle_revision,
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
    Committed,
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
            "synthetic lost original mutation persistence reply".into(),
        ));
    }
    Ok(())
}
