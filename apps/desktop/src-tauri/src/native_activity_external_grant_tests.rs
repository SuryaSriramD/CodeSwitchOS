use super::*;
use crate::native_activity::resources::tests::Fixture;
use codeswitch_orchestrator::external_connections::{
    github::GithubReadConfiguration, grant::ReadRight,
};
fn selection(original: Uuid) -> GrantSelection {
    GrantSelection {
        setup_original: original,
        project: Uuid::new_v4(),
        project_revision: 0,
        working_copy_id: "original".into(),
        rights: vec![ReadRight::Files],
    }
}
#[test]
fn unregistered_setup_refuses_consent_but_retains_original_for_status_and_stop() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let setup = external_credential::prepare(
        &activity,
        GithubReadConfiguration::for_repository("org", "repo").unwrap(),
        || Ok(Arc::clone(&runtime)),
    )
    .unwrap();
    assert!(
        prepare(&activity, selection(setup.original), || Ok(Arc::clone(
            &runtime
        )))
        .is_err()
    );
    let views = list(&activity).unwrap();
    assert_eq!(views.len(), 1);
    let view = &views[0];
    assert_eq!(view.phase, Phase::RecoveryRequired);
    assert!(view.preview.is_none());
    assert_eq!(view.setup_original, setup.original);
    stop(&activity, view.original).unwrap();
    assert!(status(&activity, view.original).unwrap().stopped);
    let repeated = approve(&activity, view.original, &"a".repeat(64)).unwrap();
    assert_eq!(repeated.phase, Phase::RecoveryRequired);
}
#[test]
fn consent_stop_is_independent_of_original_owner_runtime_and_ledger() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let setup = external_credential::prepare(
        &activity,
        GithubReadConfiguration::for_repository("org", "repo").unwrap(),
        || Ok(Arc::clone(&runtime)),
    )
    .unwrap();
    assert!(
        prepare(&activity, selection(setup.original), || Ok(Arc::clone(
            &runtime
        )))
        .is_err()
    );
    let original = list(&activity).unwrap()[0].original;
    let task = task(&activity, original).unwrap();
    let held_runtime = runtime.lock().unwrap();
    let held_owner = task.owner.lock().unwrap();
    let held_ledger = activity.lock().unwrap();
    let controller = Arc::clone(&activity);
    let (send, receive) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || send.send(stop(&controller, original)).unwrap());
    let result = receive.recv_timeout(std::time::Duration::from_secs(5));
    drop(held_ledger);
    drop(held_owner);
    drop(held_runtime);
    worker.join().unwrap();
    assert!(result.unwrap().is_ok());
    assert!(task.view().stopped);
}
#[test]
fn unknown_setup_and_closed_admission_refuse_before_runtime_extraction() {
    let activity = NativeActivity::new();
    assert!(prepare(&activity, selection(Uuid::new_v4()), || panic!(
        "unknown setup must refuse first"
    ))
    .is_err());
    assert!(list(&activity).unwrap().is_empty());
    let f = Fixture::new();
    let runtime = f.runtime();
    let setup = external_credential::prepare(
        &activity,
        GithubReadConfiguration::for_repository("org", "repo").unwrap(),
        || Ok(Arc::clone(&runtime)),
    )
    .unwrap();
    let collection = activity.collect().unwrap();
    assert!(prepare(&activity, selection(setup.original), || panic!(
        "closed admission must refuse first"
    ))
    .is_err());
    drop(collection);
    assert!(list(&activity).unwrap().is_empty());
}
