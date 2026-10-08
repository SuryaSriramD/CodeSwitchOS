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

fn startup_record(f: &Fixture, original: &Original) -> Record {
    let mut value = record(original, Stage::ProviderStartupClaimed);
    value.startup = Some(StartupBindingV1 {
        format: 1,
        startup_id: Uuid::new_v4(),
        profile: crate::admission::conversation::ConversationStartupBinding {
            runtime: codeswitch_providers::connection::inspection::MeasuredExecutable {
                path: f.dir.path().join("historical-measured-runtime"),
                sha256: "1".repeat(64),
                size_bytes: 1,
                device: "1".into(),
                inode: "1".into(),
                file_mode: 0o100700,
                modified_at_ns: "1:000000000".into(),
                changed_at_ns: "1:000000000".into(),
            },
            launch_digest: "2".repeat(64),
            profile_id: Uuid::new_v4(),
            template_id: Uuid::new_v4(),
            qualification_receipt: Uuid::new_v4(),
            credential_precedence_receipt: Uuid::new_v4(),
            project_policy_revision: 1,
            signed_policy: crate::runtime_policy::PolicyBinding {
                generation: 1,
                digest: "3".repeat(64),
            },
            expires_at_ms: 1,
        },
    });
    value
}
fn save_startup_record(f: &Fixture, record: Record) {
    let body = serde_json::to_value(&record).unwrap();
    let project = record.original.identity.project_id;
    let request = record.original.identity.request_id;
    let mut inventory = CommitInventory::project(&project.to_string(), 1);
    inventory.primary.ownership = ownership(project);
    inventory.command.ownership = ownership(project);
    inventory.events[0].ownership = ownership(project);
    f.service
        .store
        .commit_with_inventory(
            &key(request),
            record.revision - 1,
            &command(request, record.revision),
            &body,
            &[NewEvent::new(
                format!("{COMMAND}{request}"),
                record.stage.event(),
                body.clone(),
            )],
            &[],
            &[],
            &inventory,
        )
        .unwrap();
}
#[test]
fn fifth_stage_is_retained_startup_observation_never_acceptance_or_settlement() {
    let f = Fixture::new();
    let original = original(&f);
    for n in 1..=4 {
        save(&f, &original, n);
    }
    save_startup_record(&f, startup_record(&f, &original));
    let observed = observe(&f);
    assert_eq!(
        observed.entries(),
        [OrdinarySendStartEntry::RetainedOriginal {
            identity: original.identity.clone(),
            original_core: (original.core_instance, original.core_generation),
            stage: OrdinarySendStartStage::StartupAttempted,
        }]
    );
    f.service
        .revalidate_ordinary_history_send_starts(&f.session, &observed)
        .unwrap();
}
#[test]
fn historical_four_stage_serialization_keeps_exact_absent_field_bytes() {
    let f = Fixture::new();
    let original = original(&f);
    #[derive(Serialize)]
    struct Historical<'a> {
        revision: u64,
        original: &'a Original,
        stage: Stage,
    }
    for n in 1..=4 {
        let stage = stage(n).unwrap();
        let value = record(&original, stage);
        let prior = Historical {
            revision: n,
            original: &original,
            stage,
        };
        assert_eq!(
            serde_json::to_vec(&value).unwrap(),
            serde_json::to_vec(&prior).unwrap()
        );
        assert!(serde_json::to_value(&value)
            .unwrap()
            .get("startup")
            .is_none());
        let decoded: Record = serde_json::from_slice(&serde_json::to_vec(&prior).unwrap()).unwrap();
        assert!(decoded.startup.is_none());
    }
}
#[test]
fn startup_binding_is_required_only_at_five_and_malformed_binding_stays_recovery() {
    for fault in 0..3 {
        let f = Fixture::new();
        let original = original(&f);
        let last = if fault == 0 { 4 } else { 5 };
        for n in 1..last {
            save(&f, &original, n);
        }
        let mut value = startup_record(&f, &original);
        if fault == 0 {
            value.revision = 4;
            value.stage = Stage::ArchivePublicationClaimed;
        }
        if fault == 1 {
            value.startup = None;
        }
        if fault == 2 {
            value.startup.as_mut().unwrap().format = 2;
        }
        save_startup_record(&f, value);
        assert!(recovery(&observe(&f)));
    }
}
