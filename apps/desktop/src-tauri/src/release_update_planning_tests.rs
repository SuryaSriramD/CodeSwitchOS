//! Only negative/no-installed-authority joins. Do not synthesize a successfully
//! verified image or infer signatures from metadata in a planner fixture.
use super::*;
use crate::native_activity::{resources::tests::Fixture, State};
use std::time::Instant;

fn join_original(broker: &ReleaseUpdateBroker) {
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        if broker.inspect().unwrap().original_thread_joined {
            return;
        }
        assert!(
            Instant::now() < end,
            "original verification worker did not finish"
        );
        thread::yield_now();
    }
}
fn assert_inert(status: PlanningStatus) {
    assert!(status.plan.is_none());
    assert!(status.observation_is_historical);
    assert!(!status.download_available && !status.installation_available);
}

#[test]
fn readonly_plan_before_begin_does_not_register_or_start_an_owner() {
    let activity = NativeActivity::new();
    let broker = ReleaseUpdateBroker::new(Arc::clone(&activity));
    let status = broker.plan_original(broker.request).unwrap();
    assert_eq!(status.stage, PlanningStage::NotStarted);
    assert_inert(status);
    assert!(broker.plan_original(Uuid::new_v4()).is_err());
    assert!(!broker.state.lock().unwrap().attempted);
    assert!(activity
        .collect()
        .unwrap()
        .observe()
        .unwrap()
        .entries()
        .is_empty());
}

#[test]
fn actually_joined_unprovisioned_verification_still_cannot_plan_or_reenroll() {
    assert!(!InstalledIdentityVerifier::production_publisher_provisioned());
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let broker = ReleaseUpdateBroker::new(Arc::clone(&activity));
    broker.begin(&f.runtime()).unwrap();
    join_original(&broker);
    for _ in 0..2 {
        let status = broker.plan_original(broker.request).unwrap();
        assert_eq!(status.stage, PlanningStage::Unavailable);
        assert_inert(status);
    }
    let collection = activity.collect().unwrap();
    let observed = collection.observe().unwrap();
    assert_eq!(observed.entries().len(), 1);
    assert_eq!(observed.entries()[0].state, State::Held);
    assert_eq!(observed.entries()[0].original, broker.request);
}

#[test]
fn saved_verification_phase_cannot_replace_the_original_thread_or_verifier() {
    let f = Fixture::new();
    let slot = RetainedIdentity::new(
        Uuid::new_v4(),
        Arc::clone(&f.service),
        Arc::clone(&f.session),
        Arc::clone(&f.blobs),
        f.lease.try_clone().unwrap(),
        ArtifactStageStop::default(),
    );
    slot.status.lock().unwrap().stage = Stage::VerifiedAwaitingRollout;
    let status = slot.plan_current().unwrap();
    assert_eq!(status.stage, PlanningStage::Unavailable);
    assert_inert(status);
    assert!(!slot.thread.lock().unwrap().attempted);
    assert!(!slot.verification.lock().unwrap().attempted);
}

#[test]
fn stop_after_join_retains_original_and_never_mints_a_new_planning_owner() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let broker = ReleaseUpdateBroker::new(Arc::clone(&activity));
    broker.begin(&f.runtime()).unwrap();
    join_original(&broker);
    broker.cancel(broker.request).unwrap();
    assert_inert(broker.plan_original(broker.request).unwrap());
    assert!(broker.stop.is_cancelled());
    let collection = activity.collect().unwrap();
    assert_eq!(collection.observe().unwrap().entries().len(), 1);
}
