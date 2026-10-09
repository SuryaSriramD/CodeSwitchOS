use super::*;
use crate::native_activity::resources::tests::Fixture;

#[test]
fn release_begin_requires_the_same_retained_slot_uuid_and_all_original_sources() {
    for changed in 0..4 {
        let first = Fixture::new();
        let other = Fixture::new();
        let activity = NativeActivity::new();
        let id = Uuid::new_v4();
        let mut ticket = activity.admit(Family::ReleaseIdentity, id).unwrap();
        let resources = ticket
            .bind_runtime(&first.runtime(), Scope::ReleaseIdentity)
            .unwrap();
        let slot = RetainedIdentity::new(
            if changed == 0 { Uuid::new_v4() } else { id },
            Arc::clone(if changed == 1 {
                &other.service
            } else {
                &first.service
            }),
            Arc::clone(if changed == 2 {
                &other.session
            } else {
                &first.session
            }),
            Arc::clone(if changed == 3 {
                &other.blobs
            } else {
                &first.blobs
            }),
            first.lease.try_clone().unwrap(),
            ArtifactStageStop::default(),
        );
        assert!(resources.release_identity.set(slot).is_ok());
        assert!(ticket.begin().is_err());
        assert!(!activity.collect().unwrap().observe().unwrap().entries()[0].attempted);
    }
}
#[test]
fn missing_slot_refuses_begin_and_equal_core_value_cannot_replace_original_arc() {
    let first = Fixture::new();
    let activity = NativeActivity::new();
    let id = Uuid::new_v4();
    let mut ticket = activity.admit(Family::ReleaseIdentity, id).unwrap();
    let resources = ticket
        .bind_runtime(&first.runtime(), Scope::ReleaseIdentity)
        .unwrap();
    assert!(ticket.begin().is_err());
    let slot = RetainedIdentity::new(
        id,
        Arc::clone(&first.service),
        Arc::new((*first.session).clone()),
        Arc::clone(&first.blobs),
        first.lease.try_clone().unwrap(),
        ArtifactStageStop::default(),
    );
    assert!(resources.release_identity.set(slot).is_ok());
    assert!(ticket.begin().is_err());
}
