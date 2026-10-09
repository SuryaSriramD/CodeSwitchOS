//! Body-independent original-request observations. Occupancy is historical
//! identity only: no unused/Fresh result, writer state or dispatch capability.
use super::*;
use codeswitch_storage::{ordinary_archive::RequestIdentity, RequestClaimInspection};

impl CoordinatorService {
    pub fn ordinary_history_request_identity(
        &self,
        session: &CoreSession,
        project: Uuid,
        request: Uuid,
    ) -> Result<ArchiveRecordRead<RequestIdentity>> {
        if request.is_nil() {
            return Err(invalid("Choose an exact original request."));
        }
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        self.ordinary_history_scope(session, &[project])?;
        let read = self
            .store
            .inspect_request_claim(project, request)
            .map_err(persist)?;
        let observed = identity(project, request, read);
        self.ordinary_history_scope(session, &[project])?;
        observed
    }
}
pub(super) fn identity(
    project: Uuid,
    selected: Uuid,
    read: RequestClaimInspection,
) -> Result<ArchiveRecordRead<RequestIdentity>> {
    if matches!(read, RequestClaimInspection::Unavailable) {
        return Ok(unavailable());
    }
    let RequestClaimInspection::Occupied {
        request_id,
        conversation_id,
        turn_id,
        descriptor_digest,
        ..
    } = read
    else {
        return Ok(ArchiveRecordRead::RecoveryRequired {
            reason: RecoveryReason::RequestNotOccupied,
        });
    };
    let value = RequestIdentity {
        project_id: project,
        request_id,
        conversation_id,
        turn_id,
        descriptor_digest,
    };
    if request_id != selected || value.validate().is_err() {
        return Ok(unavailable());
    }
    Ok(ArchiveRecordRead::Present(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ordinary_history::reads::tests::Fixture;

    #[test]
    fn historical_lookup_never_returns_unused_or_a_fresh_capability() {
        for read in [
            RequestClaimInspection::Unavailable,
            RequestClaimInspection::UnusedAtRoot {
                epoch: Uuid::new_v4(),
                revision: 7,
            },
        ] {
            assert!(matches!(
                identity(Uuid::new_v4(), Uuid::new_v4(), read).unwrap(),
                ArchiveRecordRead::RecoveryRequired { .. }
            ));
        }
    }
    #[test]
    fn metadata_lookup_checks_current_core_project_and_exact_request() {
        let f = Fixture::new();
        f.activate_empty();
        assert!(matches!(
            f.service
                .ordinary_history_request_identity(&f.session, f.project, Uuid::new_v4())
                .unwrap(),
            ArchiveRecordRead::RecoveryRequired { .. }
        ));
        assert!(f
            .service
            .ordinary_history_request_identity(&f.session, f.project, Uuid::nil())
            .is_err());
        assert!(f
            .service
            .ordinary_history_request_identity(&f.session, Uuid::new_v4(), Uuid::new_v4())
            .is_err());
        let _new_core = f.service.begin_execution_lifecycle().unwrap();
        assert!(f
            .service
            .ordinary_history_request_identity(&f.session, f.project, Uuid::new_v4())
            .is_err());
    }
}
