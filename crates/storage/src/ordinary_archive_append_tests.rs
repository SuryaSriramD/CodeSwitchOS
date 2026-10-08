use super::activation_tests::{activate, capture, request};
use super::*;
struct Prepared {
    f: Fixture,
    session: ArchiveNativeSession,
    blobs: BlobStore,
    intent: ArchiveNewRequestIntent,
    spec: RequestClaimSpec,
    record: ProtectedRequestRecord,
    changes: Vec<ArchiveRecordChange>,
}
impl Prepared {
    fn new() -> Self {
        let f = Fixture::new(0, false);
        f.finish();
        let session = activate(&f);
        let (blobs, intent, spec, record, changes) = {
            let gate = f.store.dispatch_guard().unwrap();
            request(&f, &session, &gate)
        };
        Self {
            f,
            session,
            blobs,
            intent,
            spec,
            record,
            changes,
        }
    }
    fn empty(&self, gate: &DispatchGuard<'_>) {
        let changes = self
            .changes
            .iter()
            .filter_map(|change| match change {
                ArchiveRecordChange::Conversation { record, .. } => {
                    let mut record = record.clone();
                    record.first_turn = None;
                    record.last_turn_ordinal = 0;
                    record.catalog.phase = None;
                    Some(ArchiveRecordChange::Conversation {
                        expected_revision: 0,
                        record,
                    })
                }
                ArchiveRecordChange::ActiveTurn { record, .. } => {
                    let mut record = record.clone();
                    record.identity = None;
                    Some(ArchiveRecordChange::ActiveTurn {
                        expected_revision: 0,
                        record,
                    })
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        self.f
            .store
            .publish_archive_project_metadata(
                gate,
                &self.blobs,
                Uuid::new_v4(),
                self.spec.project_id,
                &changes,
                &[],
            )
            .unwrap();
    }
    fn existing_intent(&self, gate: &DispatchGuard<'_>) -> ArchiveNewRequestIntent {
        self.f
            .store
            .mint_native_archive_request(
                gate,
                &self.session,
                self.spec.project_id,
                self.spec.conversation_id,
                Uuid::new_v4(),
            )
            .unwrap()
    }
}
#[test]
fn native_created_conversation_observes_new_then_first_publish_claims_original() {
    let p = Prepared::new();
    let gate = p.f.store.dispatch_guard().unwrap();
    assert_eq!(p.intent.project_id(), p.spec.project_id);
    assert_eq!(p.intent.conversation_id(), p.spec.conversation_id);
    assert_eq!(p.intent.turn_id(), p.spec.turn_id);
    let ArchiveRecordRead::Present(ArchiveAppendBaseline::New {
        epoch,
        lifecycle_revision,
        claim_root_revision,
    }) =
        p.f.store
            .read_archive_append_baseline(&gate, &p.blobs, &p.intent)
            .unwrap()
    else {
        panic!("native new was not proven")
    };
    assert_eq!(epoch, p.spec.epoch);
    assert_eq!(lifecycle_revision, 0);
    assert_eq!(claim_root_revision, p.spec.expected_root_revision);
    assert!(matches!(
        p.f.store
            .publish_prepared_archive_request(
                &gate,
                &p.blobs,
                p.intent,
                &p.spec,
                &p.record,
                &p.changes,
                &[]
            )
            .unwrap(),
        RequestClaimCommit::Fresh { .. }
    ));
    assert!(matches!(
        p.f.store
            .inspect_request_claim(p.spec.project_id, p.spec.request_id)
            .unwrap(),
        RequestClaimInspection::Occupied { .. }
    ));
}
#[test]
fn missing_selected_conversation_never_observes_new_or_accepts_first_publication() {
    let mut p = Prepared::new();
    let gate = p.f.store.dispatch_guard().unwrap();
    let selected =
        p.f.store
            .mint_native_archive_request(
                &gate,
                &p.session,
                p.spec.project_id,
                p.spec.conversation_id,
                p.spec.turn_id,
            )
            .unwrap();
    assert!(matches!(
        p.f.store
            .read_archive_append_baseline(&gate, &p.blobs, &selected)
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
    p.spec.request_id = selected.request_id();
    p.record.identity.request_id = selected.request_id();
    for change in &mut p.changes {
        match change {
            ArchiveRecordChange::Conversation { record, .. } => {
                record.first_turn = Some(p.record.identity.clone())
            }
            ArchiveRecordChange::Turn { record, .. } => record.identity = p.record.identity.clone(),
            ArchiveRecordChange::ActiveTurn { record, .. } => {
                record.identity = Some(p.record.identity.clone())
            }
            _ => {}
        }
    }
    assert!(p
        .f
        .store
        .publish_prepared_archive_request(
            &gate,
            &p.blobs,
            selected,
            &p.spec,
            &p.record,
            &p.changes,
            &[]
        )
        .is_err());
    assert!(matches!(
        p.f.store
            .inspect_request_claim(p.spec.project_id, p.spec.request_id)
            .unwrap(),
        RequestClaimInspection::UnusedAtRoot { .. }
    ));
}
#[test]
fn every_rogue_discovery_surface_prevents_new_and_first_publication() {
    for kind in 0..3 {
        let p = Prepared::new();
        let gate = p.f.store.dispatch_guard().unwrap();
        assert!(matches!(
            p.f.store
                .read_archive_append_baseline(&gate, &p.blobs, &p.intent)
                .unwrap(),
            ArchiveRecordRead::Present(ArchiveAppendBaseline::New { .. })
        ));
        let c = p.f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        match kind {
            0 => {
                c.execute("INSERT INTO ordinary_archive_catalog VALUES(?1,?2,'missing',1,'rogue','rogue','codex',0,NULL,0)", params![p.spec.project_id.to_string(), p.spec.conversation_id.to_string()]).unwrap();
            }
            1 => {
                c.execute(
                    "INSERT INTO ordinary_archive_turns VALUES(?1,?2,1,?3,?4,'missing',1,0)",
                    params![
                        p.spec.project_id.to_string(),
                        p.spec.conversation_id.to_string(),
                        Uuid::new_v4().to_string(),
                        Uuid::new_v4().to_string()
                    ],
                )
                .unwrap();
            }
            _ => {
                c.execute(
                    "INSERT INTO ordinary_archive_active VALUES(?1,?2,?3,'missing',1)",
                    params![
                        p.spec.project_id.to_string(),
                        p.spec.conversation_id.to_string(),
                        Uuid::new_v4().to_string()
                    ],
                )
                .unwrap();
            }
        }
        drop(c);
        assert!(matches!(
            p.f.store
                .read_archive_append_baseline(&gate, &p.blobs, &p.intent)
                .unwrap(),
            ArchiveRecordRead::RecoveryRequired { .. }
        ));
        assert!(p
            .f
            .store
            .publish_prepared_archive_request(
                &gate,
                &p.blobs,
                p.intent,
                &p.spec,
                &p.record,
                &p.changes,
                &[]
            )
            .is_err());
    }
}
#[test]
fn retained_raw_command_inventory_cannot_become_unused_after_body_loss() {
    let p = Prepared::new();
    let gate = p.f.store.dispatch_guard().unwrap();
    p.f.store
        .commit_with_inventory_with_dispatch(
            &gate,
            "foreign-original",
            0,
            &p.intent.request_id().to_string(),
            &json!({"original":true}),
            &[],
            &[],
            &[],
            &CommitInventory::project(&p.spec.project_id.to_string(), 0),
        )
        .unwrap();
    let c = p.f.store.lock().unwrap();
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c.execute(
        "DELETE FROM commands WHERE command_id=?1",
        [p.intent.request_id().to_string()],
    )
    .unwrap();
    c.execute(
        "DELETE FROM projections WHERE projection_key='foreign-original'",
        [],
    )
    .unwrap();
    drop(c);
    assert!(matches!(
        p.f.store
            .read_archive_append_baseline(&gate, &p.blobs, &p.intent)
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
    assert!(p
        .f
        .store
        .publish_prepared_archive_request(
            &gate,
            &p.blobs,
            p.intent,
            &p.spec,
            &p.record,
            &p.changes,
            &[]
        )
        .is_err());
}
#[test]
fn authenticated_empty_header_is_existing_and_never_reuses_new_origin() {
    let p = Prepared::new();
    let gate = p.f.store.dispatch_guard().unwrap();
    p.empty(&gate);
    let selected = p.existing_intent(&gate);
    let ArchiveRecordRead::Present(ArchiveAppendBaseline::Existing {
        header,
        latest,
        active,
        ..
    }) =
        p.f.store
            .read_archive_append_baseline(&gate, &p.blobs, &selected)
            .unwrap()
    else {
        panic!("missing authenticated empty baseline")
    };
    assert_eq!(header.record.last_turn_ordinal, 0);
    assert!(header.record.first_turn.is_none());
    assert!(latest.turn.is_none());
    assert!(active.record.identity.is_none());
    assert!(matches!(
        p.f.store
            .read_archive_append_baseline(&gate, &p.blobs, &p.intent)
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
    assert!(p
        .f
        .store
        .publish_prepared_archive_request(
            &gate,
            &p.blobs,
            p.intent,
            &p.spec,
            &p.record,
            &p.changes,
            &[]
        )
        .is_err());
}
#[test]
fn missing_selected_header_and_rogue_catalog_values_fail_closed() {
    for corrupt in 0..3 {
        let p = Prepared::new();
        let gate = p.f.store.dispatch_guard().unwrap();
        p.empty(&gate);
        let selected = p.existing_intent(&gate);
        let c = p.f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        match corrupt {
            0 => {
                c.execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [conversation_key(p.spec.project_id, p.spec.conversation_id)],
                )
                .unwrap();
            }
            1 => {
                c.execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [format!(
                        "{NAMESPACE}active.{}.{}",
                        p.spec.project_id, p.spec.conversation_id
                    )],
                )
                .unwrap();
            }
            _ => {
                c.execute("UPDATE ordinary_archive_catalog SET provider='claude' WHERE project_id=?1 AND conversation_id=?2", params![p.spec.project_id.to_string(), p.spec.conversation_id.to_string()]).unwrap();
            }
        }
        drop(c);
        assert!(matches!(
            p.f.store
                .read_archive_append_baseline(&gate, &p.blobs, &selected)
                .unwrap(),
            ArchiveRecordRead::RecoveryRequired { .. }
        ));
    }
}
#[test]
fn held_owner_and_unclosed_tail_independently_prevent_existing_append() {
    let p = Prepared::new();
    let gate = p.f.store.dispatch_guard().unwrap();
    let selected = p.existing_intent(&gate);
    p.f.store
        .publish_prepared_archive_request(
            &gate,
            &p.blobs,
            p.intent,
            &p.spec,
            &p.record,
            &p.changes,
            &[],
        )
        .unwrap();
    assert!(matches!(
        p.f.store
            .read_archive_append_baseline(&gate, &p.blobs, &selected)
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
    let (writers, activity) = capture(&p.f, &gate);
    let settlement =
        p.f.store
            .prepare_archive_writer_settlement(&gate, &p.record.identity, &writers, &activity)
            .unwrap();
    p.f.store
        .publish_archive_writer_settlement(&gate, &settlement, &writers, &activity, |_, _, _, _| {
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        p.f.store
            .read_archive_append_baseline(&gate, &p.blobs, &selected)
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
}
#[test]
fn exact_closed_tail_and_empty_owner_are_required_and_missing_body_is_recovery_only() {
    let p = Prepared::new();
    let gate = p.f.store.dispatch_guard().unwrap();
    let selected = p.existing_intent(&gate);
    p.f.store
        .publish_prepared_archive_request(
            &gate,
            &p.blobs,
            p.intent,
            &p.spec,
            &p.record,
            &p.changes,
            &[],
        )
        .unwrap();
    let changes = p
        .changes
        .iter()
        .filter_map(|change| match change {
            ArchiveRecordChange::Conversation { record, .. } => {
                let mut record = record.clone();
                record.closed_through_ordinal = 1;
                Some(ArchiveRecordChange::Conversation {
                    expected_revision: 1,
                    record,
                })
            }
            ArchiveRecordChange::Turn { record, .. } => {
                let mut record = record.clone();
                record.closed = true;
                Some(ArchiveRecordChange::Turn {
                    expected_revision: 1,
                    record,
                })
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    p.f.store
        .publish_archive_update(
            &gate,
            &p.blobs,
            Uuid::new_v4(),
            p.spec.request_id,
            p.spec.project_id,
            &changes,
            &[],
        )
        .unwrap();
    assert!(matches!(
        p.f.store
            .read_archive_append_baseline(&gate, &p.blobs, &selected)
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
    let (writers, activity) = capture(&p.f, &gate);
    let settlement =
        p.f.store
            .prepare_archive_writer_settlement(&gate, &p.record.identity, &writers, &activity)
            .unwrap();
    p.f.store
        .publish_archive_writer_settlement(&gate, &settlement, &writers, &activity, |_, _, _, _| {
            Ok(())
        })
        .unwrap();
    let ArchiveRecordRead::Present(ArchiveAppendBaseline::Existing {
        header,
        latest,
        active,
        ..
    }) =
        p.f.store
            .read_archive_append_baseline(&gate, &p.blobs, &selected)
            .unwrap()
    else {
        panic!("closed settled baseline unavailable")
    };
    assert_eq!(
        header.record.last_turn_ordinal,
        header.record.closed_through_ordinal
    );
    assert!(active.record.identity.is_none());
    let latest = latest.turn.as_ref().unwrap();
    assert!(latest.record.closed);
    fs::remove_file(
        p.f.dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", latest.record.body.hash)),
    )
    .unwrap();
    assert!(matches!(
        p.f.store
            .read_archive_append_baseline(&gate, &p.blobs, &selected)
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
}
#[test]
fn occupied_original_and_foreign_dispatch_never_produce_an_append_baseline() {
    let p = Prepared::new();
    let other = Prepared::new();
    let foreign = other.f.store.dispatch_guard().unwrap();
    assert!(p
        .f
        .store
        .read_archive_append_baseline(&foreign, &p.blobs, &p.intent)
        .is_err());
    drop(foreign);
    let gate = p.f.store.dispatch_guard().unwrap();
    let request_id = p.intent.request_id();
    // Record the exact claim through the existing native publication. A read
    // of a different freshly minted request cannot adopt this occupied UUID.
    p.f.store
        .publish_prepared_archive_request(
            &gate,
            &p.blobs,
            p.intent,
            &p.spec,
            &p.record,
            &p.changes,
            &[],
        )
        .unwrap();
    assert!(matches!(
        p.f.store
            .inspect_request_claim(p.spec.project_id, request_id)
            .unwrap(),
        RequestClaimInspection::Occupied { .. }
    ));
    let selected =
        p.f.store
            .mint_native_archive_request(
                &gate,
                &p.session,
                p.spec.project_id,
                p.spec.conversation_id,
                p.spec.turn_id,
            )
            .unwrap();
    assert!(matches!(
        p.f.store
            .read_archive_append_baseline(&gate, &p.blobs, &selected)
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
}

#[test]
fn lifecycle_change_after_new_observation_refuses_first_publication() {
    let p = Prepared::new();
    let gate = p.f.store.dispatch_guard().unwrap();
    assert!(matches!(
        p.f.store
            .read_archive_append_baseline(&gate, &p.blobs, &p.intent)
            .unwrap(),
        ArchiveRecordRead::Present(ArchiveAppendBaseline::New { .. })
    ));
    p.f.store.commit_with_inventory_with_dispatch(
        &gate, &format!("project.lifecycle.v1.{}", p.spec.project_id), 0, "append-project-deleting",
        &json!({"schema_version":1,"project_id":p.spec.project_id,"generation":1,"state":"deleting"}),
        &[], &[], &[], &CommitInventory::project(&p.spec.project_id.to_string(), 0),
    ).unwrap();
    assert!(p
        .f
        .store
        .publish_prepared_archive_request(
            &gate,
            &p.blobs,
            p.intent,
            &p.spec,
            &p.record,
            &p.changes,
            &[]
        )
        .is_err());
    assert!(matches!(
        p.f.store
            .inspect_request_claim(p.spec.project_id, p.spec.request_id)
            .unwrap(),
        RequestClaimInspection::UnusedAtRoot { .. }
    ));
}
