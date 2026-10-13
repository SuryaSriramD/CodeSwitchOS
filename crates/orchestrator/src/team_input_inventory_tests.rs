//! Assertions over actual production writes; these facts do not qualify a cold
//! Store, grant execution authority or make a deletion inventory complete.
use codeswitch_storage::{InventoryOwnership, Store};
use uuid::Uuid;

pub(crate) fn assert_original(
    store: &Store,
    project: Uuid,
    key: &str,
    command: &str,
    events: usize,
    companions: &[String],
) {
    let owner = InventoryOwnership::project(project.to_string());
    let original = store.load_command_evidence(key, command).unwrap().unwrap();
    let attributed = store
        .authenticated_command_projection(key, command)
        .unwrap()
        .unwrap();
    assert_eq!(attributed.projection, original.projection);
    assert_eq!(attributed.result, original.result);
    assert_eq!(attributed.ownership, owner);
    assert_eq!(original.events.len(), events);
    for event in &original.events {
        assert_eq!(event.project_id, project.to_string());
        assert_eq!(
            store.event_ownership(event.sequence).unwrap(),
            Some(owner.clone())
        );
    }
    let primary = store
        .projection_revision_with_ownership(key)
        .unwrap()
        .unwrap();
    assert_eq!(primary, (original.result.revision, owner.clone()));
    for companion in companions {
        let actual = store.load_projection(companion).unwrap().unwrap();
        let gate = store.dispatch_guard().unwrap();
        let exact = store
            .authenticated_projection_from_original_primary(&gate, key, command, companion)
            .unwrap();
        assert_eq!(exact.original().projection, original.projection);
        assert_eq!(exact.projection().revision, actual.revision);
        assert_eq!(exact.projection().value, actual.value);
        assert_eq!(exact.ownership(), &owner);
        assert_eq!(
            store.projection_revision_with_ownership(companion).unwrap(),
            Some((actual.revision, owner.clone()))
        );
    }
}
