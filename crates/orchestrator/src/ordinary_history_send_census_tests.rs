//! Actual encrypted Store/native current-Core reads over synthetic start rows.
//! These never issue a native send, claim, writer or qualification token.
use super::*;
use codeswitch_storage::{CommitInventory, NewEvent};
type Fixture = crate::ordinary_history::reads::tests::Fixture;
fn original(f: &Fixture) -> Original {
    Original {
        format: 1,
        identity: RequestIdentity {
            request_id: Uuid::new_v4(),
            project_id: f.project,
            conversation_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            descriptor_digest: "a".repeat(64),
        },
        core_instance: f.session.instance(),
        core_generation: f.session.generation(),
        epoch: Uuid::new_v4(),
        activation_id: Uuid::new_v4(),
        lifecycle_revision: 0,
        working_copy: WorkingCopyBinding {
            project_id: f.project,
            working_copy_id: "original".into(),
            root_generation: "b".repeat(64),
        },
        root: f.dir.path().join("project"),
        provider: ArchiveProvider::Codex,
        header_body: BlobRef {
            hash: "c".repeat(64),
            size: 2,
        },
        turn_body: BlobRef {
            hash: "d".repeat(64),
            size: 2,
        },
    }
}
fn save(f: &Fixture, value: &Original, n: u64) {
    let record = record(value, stage(n).unwrap());
    let body = serde_json::to_value(&record).unwrap();
    let mut inventory = CommitInventory::project(&value.identity.project_id.to_string(), 1);
    inventory.primary.ownership = ownership(value.identity.project_id);
    inventory.command.ownership = ownership(value.identity.project_id);
    inventory.events[0].ownership = ownership(value.identity.project_id);
    f.service
        .store
        .commit_with_inventory(
            &key(value.identity.request_id),
            n - 1,
            &command(value.identity.request_id, n),
            &body,
            &[NewEvent::new(
                format!("{COMMAND}{}", value.identity.request_id),
                record.stage.event(),
                body.clone(),
            )],
            &[],
            &[],
            &inventory,
        )
        .unwrap();
}
fn observe(f: &Fixture) -> NativeOrdinarySendStarts {
    f.service.ordinary_history_send_starts(&f.session).unwrap()
}
fn recovery(value: &NativeOrdinarySendStarts) -> bool {
    value
        .entries()
        .iter()
        .any(|e| matches!(e, OrdinarySendStartEntry::RecoveryRequired { .. }))
}
#[test]
fn four_exact_stages_are_retained_observations_never_settlement_or_fresh() {
    let f = Fixture::new();
    let value = original(&f);
    for (n, expected) in [
        OrdinarySendStartStage::OriginRetained,
        OrdinarySendStartStage::WriterAttempted,
        OrdinarySendStartStage::RegistrationAttempted,
        OrdinarySendStartStage::PublicationAttempted,
    ]
    .into_iter()
    .enumerate()
    {
        save(&f, &value, n as u64 + 1);
        let view = observe(&f);
        assert_eq!(
            view.entries(),
            [OrdinarySendStartEntry::RetainedOriginal {
                identity: value.identity.clone(),
                original_core: (value.core_instance, value.core_generation),
                stage: expected
            }]
        );
        f.service
            .revalidate_ordinary_history_send_starts(&f.session, &view)
            .unwrap();
    }
    // Body references are original commitments only; no body loading, protected
    // request inspection or implicit Fresh claim was needed for this census.
}
#[test]
fn scoped_identity_working_copy_and_inventory_mismatches_remain_unknown() {
    for case in 0..4 {
        let f = Fixture::new();
        let mut value = original(&f);
        match case {
            0 => value.working_copy.project_id = Uuid::new_v4(),
            1 => value.identity.turn_id = Uuid::nil(),
            2 => value.root = "relative".into(),
            _ => value.working_copy.root_generation = "unknown".into(),
        }
        save(&f, &value, 1);
        assert!(recovery(&observe(&f)));
    }
    let f = Fixture::new();
    let value = original(&f);
    let body = serde_json::to_value(record(&value, Stage::OriginRetained)).unwrap();
    f.service
        .store
        .commit_with_inventory(
            &key(value.identity.request_id),
            0,
            &command(value.identity.request_id, 1),
            &body,
            &[NewEvent::new(
                format!("{COMMAND}{}", value.identity.request_id),
                Stage::OriginRetained.event(),
                body.clone(),
            )],
            &[],
            &[],
            &CommitInventory::project(&Uuid::new_v4().to_string(), 1),
        )
        .unwrap();
    assert!(recovery(&observe(&f)));
}
#[test]
fn immutable_original_cannot_change_between_native_stage_receipts() {
    for case in 0..3 {
        let f = Fixture::new();
        let mut value = original(&f);
        save(&f, &value, 1);
        match case {
            0 => value.identity.turn_id = Uuid::new_v4(),
            1 => value.core_instance = Uuid::new_v4(),
            _ => value.working_copy.working_copy_id = "agent:other".into(),
        }
        save(&f, &value, 2);
        assert!(recovery(&observe(&f)));
    }
}
#[test]
fn bodyless_original_or_event_survivor_cannot_become_an_empty_census() {
    for event_only in [false, true] {
        let f = Fixture::new();
        let value = original(&f);
        save(&f, &value, 1);
        f.corrupt(&format!("DELETE FROM projections WHERE projection_key='{}';DELETE FROM commands WHERE command_id='{}';",key(value.identity.request_id),command(value.identity.request_id,1)));
        if event_only {
            f.corrupt(&format!("DELETE FROM data_inventory_records WHERE origin_command_id='{}';DELETE FROM data_inventory_commits WHERE command_id='{}';",command(value.identity.request_id,1),command(value.identity.request_id,1)));
        }
        let view = observe(&f);
        assert!(!view.entries().is_empty());
        assert!(recovery(&view));
    }
}
#[test]
fn two_requests_cannot_claim_the_same_native_run_even_across_projects() {
    let f = Fixture::new();
    let first = original(&f);
    let mut second = original(&f);
    second.identity.turn_id = first.identity.turn_id;
    second.identity.project_id = Uuid::new_v4();
    second.working_copy.project_id = second.identity.project_id;
    save(&f, &first, 1);
    save(&f, &second, 1);
    let view = observe(&f);
    assert_eq!(view.entries().len(), 2);
    assert!(view
        .entries()
        .iter()
        .all(|v| matches!(v, OrdinarySendStartEntry::RecoveryRequired { .. })));
}
#[test]
fn orphan_typed_event_without_original_parent_remains_global_recovery() {
    let f = Fixture::new();
    let value = original(&f);
    save(&f, &value, 1);
    f.service
        .store
        .commit_with_inventory(
            "unrelated",
            0,
            "unrelated-original",
            &serde_json::json!({}),
            &[NewEvent::new(
                "foreign-stream",
                Stage::OriginRetained.event(),
                serde_json::json!({}),
            )],
            &[],
            &[],
            &CommitInventory::project(&f.project.to_string(), 1),
        )
        .unwrap();
    let view = observe(&f);
    assert!(view
        .entries()
        .iter()
        .any(|v| matches!(v, OrdinarySendStartEntry::RetainedOriginal { .. })));
    assert!(recovery(&view));
}
#[test]
fn newer_current_core_refuses_prior_snapshot_but_never_releases_old_original() {
    let f = Fixture::new();
    let value = original(&f);
    save(&f, &value, 1);
    let view = observe(&f);
    let new = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .revalidate_ordinary_history_send_starts(&f.session, &view)
        .is_err());
    assert!(f
        .service
        .revalidate_ordinary_history_send_starts(&new, &view)
        .is_err());
    let current = f.service.ordinary_history_send_starts(&new).unwrap();
    assert_eq!(
        current.entries(),
        [OrdinarySendStartEntry::RetainedOriginal {
            identity: value.identity,
            original_core: (value.core_instance, value.core_generation),
            stage: OrdinarySendStartStage::OriginRetained
        }]
    );
}
#[test]
fn late_retained_original_invalidates_exact_snapshot_including_initial_empty_read() {
    let f = Fixture::new();
    let before = observe(&f);
    assert!(before.entries().is_empty());
    save(&f, &original(&f), 1);
    assert!(f
        .service
        .revalidate_ordinary_history_send_starts(&f.session, &before)
        .is_err());
}
