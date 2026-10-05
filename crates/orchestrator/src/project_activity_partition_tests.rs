use super::*;

fn store() -> (tempfile::TempDir, CoordinatorService, CoreSession) {
    let dir = tempfile::tempdir().unwrap();
    let service =
        CoordinatorService::new(Store::open(dir.path().join("partition.db"), &[92; 32]).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    (dir, service, session)
}
fn write_legacy(service: &CoordinatorService, state: &Registry, command: &str) {
    let events: Vec<_> = state
        .pending_events
        .iter()
        .map(|e| {
            NewEvent::new(
                format!("project-activity:{}", e.project_id),
                "projectActivity",
                value(e).unwrap(),
            )
        })
        .collect();
    service
        .store
        .commit(
            KEY,
            state.revision - 1,
            command,
            &value(state).unwrap(),
            &events,
        )
        .unwrap();
}
#[test]
fn empty_and_full_legacy_reads_write_nothing_and_never_begin_execution() {
    let (_dir, service, session) = store();
    let permit = FormatPermit::fixture();
    let partition = Partition::new(&service, &session, &permit);
    let execution = service
        .store
        .load_projection(crate::execution::KEY)
        .unwrap();
    assert!(matches!(
        partition.read().unwrap(),
        Snapshot::Legacy(legacy) if matches!(legacy.source.proof, LegacyProof::Empty)
    ));
    assert!(service.store.load_projection(MIGRATION).unwrap().is_none());
    let mut state = Registry::default();
    state.revision = 1;
    write_legacy(&service, &state, "legacy-full");
    match partition.read().unwrap() {
        Snapshot::Legacy(read) => {
            assert_eq!(value(&read.state).unwrap(), value(&state).unwrap());
            assert!(matches!(read.source.proof, LegacyProof::Full { .. }));
        }
        _ => panic!("unexpected activation"),
    }
    assert_eq!(
        service
            .store
            .load_projection(crate::execution::KEY)
            .unwrap(),
        execution
    );
    assert!(service.store.load_projection(HEAD).unwrap().is_none());
    assert!(service.store.load_projection(RECEIPTS).unwrap().is_none());
}
#[test]
fn compact_legacy_receipt_revision_is_independent_and_digest_is_required() {
    let (_dir, service, session) = store();
    let mut state = Registry::default();
    state.revision = 1;
    write_legacy(&service, &state, "legacy-one");
    state.revision = 2;
    write_legacy(&service, &state, "legacy-two");
    super::super::mutate(&service, &session, |_| Ok(())).unwrap();
    let read = legacy(&service.store).unwrap();
    assert_eq!(read.source.registry_revision, 3);
    assert_eq!(read.compact_revision, 1);
    assert!(matches!(
        read.source.proof,
        LegacyProof::Compact {
            primary_revision: 1,
            ..
        }
    ));
    // An authentic later full receipt cannot mask an inconsistent compact head.
    state.revision = 4;
    write_legacy(&service, &state, "wrong-writer-after-compact");
    assert!(legacy(&service.store).is_err());
}
#[test]
fn absent_v2_head_never_falls_back_after_a_v2_receipt_exists() {
    let (_dir, service, session) = store();
    let receipt = Receipt {
        format: 2,
        kind: CommitKind::Activation,
        registry_revision: 0,
        registry_head_revision: 1,
        registry_head_sha256: "a".repeat(64),
        event_count: 0,
    };
    service
        .store
        .commit(
            RECEIPTS,
            0,
            &Uuid::new_v4().to_string(),
            &value(&receipt).unwrap(),
            &[],
        )
        .unwrap();
    let permit = FormatPermit::fixture();
    assert!(Partition::new(&service, &session, &permit).read().is_err());
    assert!(service.store.load_projection(KEY).unwrap().is_none());
}

#[test]
fn unknown_legacy_container_fields_are_preserved_and_refuse_migration() {
    for in_project in [false, true] {
        let (_dir, service, session) = store();
        let project = Uuid::new_v4();
        let mut state = Registry::default();
        append(&mut state, project, None, progress("Known content")).unwrap();
        state.revision = 1;
        let mut raw = value(&state).unwrap();
        if in_project {
            raw["projects"][project.to_string()]["futureField"] = "Do not discard".into();
        } else {
            raw["futureField"] = "Do not discard".into();
        }
        service
            .store
            .commit(KEY, 0, "unknown-source", &raw, &[])
            .unwrap();
        let before = service.store.load_projection(KEY).unwrap();
        let permit = FormatPermit::fixture();
        let partition = Partition::new(&service, &session, &permit);
        assert!(partition.read().is_err());
        assert!(partition.begin(Uuid::new_v4()).is_err());
        assert_eq!(service.store.load_projection(KEY).unwrap(), before);
        assert!(service.store.load_projection(MIGRATION).unwrap().is_none());
        assert!(super::super::load_store(&service.store).is_ok());
    }
}

fn progress(text: &str) -> ActivityUpdate {
    ActivityUpdate {
        kind: ActivityKind::Progress,
        text: text.into(),
        affected_paths: vec![],
        evidence_refs: vec![],
    }
}
fn seed(service: &CoordinatorService) -> (Uuid, Uuid) {
    let (one, two) = (Uuid::new_v4(), Uuid::new_v4());
    let mut state = Registry::default();
    append(
        &mut state,
        one,
        None,
        ActivityUpdate {
            kind: ActivityKind::Decision,
            text: "Keep the exact original request".into(),
            affected_paths: vec![],
            evidence_refs: vec!["fixture:evidence".into()],
        },
    )
    .unwrap();
    append(
        &mut state,
        two,
        None,
        progress("Other project's exact content"),
    )
    .unwrap();
    for n in 0..520 {
        append(&mut state, one, None, progress(&format!("Observed {n}"))).unwrap();
    }
    state.revision = 1;
    write_legacy(service, &state, "fixture-original");
    (one, two)
}
fn ready(partition: &Partition<'_>) -> Migration {
    let mut record = partition.begin(Uuid::new_v4()).unwrap();
    while record.phase == MigrationPhase::Copying {
        record = partition
            .step(record.migration_id, record.revision)
            .unwrap();
    }
    assert_eq!(record.phase, MigrationPhase::Ready);
    record
}
fn activate(partition: &Partition<'_>) -> Migration {
    let record = ready(partition);
    partition
        .activate(record.migration_id, record.revision)
        .unwrap();
    record
}
fn observed(store: &Store, project: Uuid) -> serde_json::Value {
    serde_json::json!({
        "head": store.load_projection(HEAD).unwrap(), "receipt": store.load_projection(RECEIPTS).unwrap(),
        "migration": store.load_projection(MIGRATION).unwrap(), "legacy": store.load_projection(KEY).unwrap(),
        "events": store.replay(&format!("project-activity:{project}"), 0, 1000).unwrap(),
        "execution": store.load_projection(crate::execution::KEY).unwrap(),
    })
}

#[test]
fn full_and_compact_sources_migrate_exactly_without_rewriting_original_evidence() {
    for compact in [false, true] {
        let (_dir, service, session) = store();
        let (one, _) = seed(&service);
        if compact {
            super::super::mutate(&service, &session, |_| Ok(())).unwrap();
        }
        let original = service
            .store
            .load_command_evidence(KEY, "fixture-original")
            .unwrap()
            .unwrap();
        let before = legacy(&service.store).unwrap();
        let permit = FormatPermit::fixture();
        let partition = Partition::new(&service, &session, &permit);
        let migration = activate(&partition);
        let Snapshot::Active(active) = partition.read().unwrap() else {
            panic!("not active")
        };
        assert_eq!(value(&active.state).unwrap(), value(&before.state).unwrap());
        assert_eq!(active.state.revision, before.source.registry_revision);
        assert_eq!(active.receipt_revision, 1);
        assert_eq!(active.head_revision, 1);
        assert_eq!(active.state.projects[&one].events.len(), WINDOW);
        assert_eq!(
            active.state.projects[&one]
                .checkpoint
                .decisions_and_blockers
                .len(),
            1
        );
        assert_eq!(
            service
                .store
                .load_command_evidence(KEY, "fixture-original")
                .unwrap()
                .unwrap(),
            original
        );
        let snapshot = observed(&service.store, one);
        partition
            .activate(migration.migration_id, migration.revision)
            .unwrap();
        assert_eq!(observed(&service.store, one), snapshot);
    }
}

#[test]
fn empty_activation_and_first_project_keep_storage_and_public_revisions_separate() {
    let (_dir, service, session) = store();
    let permit = FormatPermit::fixture();
    let partition = Partition::new(&service, &session, &permit);
    let migration = activate(&partition);
    let Snapshot::Active(empty) = partition.read().unwrap() else {
        panic!("not active")
    };
    assert_eq!(empty.state.revision, 0);
    assert_eq!(empty.head_revision, 1);
    let project = Uuid::new_v4();
    let prepared = partition
        .prepare(Uuid::new_v4(), 0, |state| {
            append(state, project, None, progress("First project"))?;
            Ok(())
        })
        .unwrap();
    let receipt = partition.commit(&prepared).unwrap();
    assert_eq!(receipt.registry_revision, 1);
    assert_eq!(receipt.registry_head_revision, 2);
    let Snapshot::Active(active) = partition.read().unwrap() else {
        panic!("not active")
    };
    assert_eq!(active.state.projects[&project].sequence, 1);
    assert_eq!(
        service
            .store
            .projection_revision_with_ownership(&shard_key(migration.migration_id, project))
            .unwrap(),
        Some((1, InventoryOwnership::project(project.to_string())))
    );
    assert!(service.store.load_projection(KEY).unwrap().is_none());
}

#[test]
fn original_decision_request_survives_checkpoint_partition_and_later_commits() {
    use crate::{Actor, Command, Operation};
    let (dir, service, session) = store();
    let root = dir.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let created = service
        .execute(Command {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: 0,
            actor: Actor::User,
            operation: Operation::CreateProject {
                name: "Original decision".into(),
                root_path: root.to_string_lossy().into(),
            },
        })
        .unwrap();
    let project: Uuid = created.project.unwrap().id.parse().unwrap();
    let request = "original-user-request";
    let note = "Preserve the user's exact decision";
    let sequence = service
        .publish_project_decision_once(&session, project, request, note)
        .unwrap();
    let before = legacy(&service.store).unwrap();
    let original = before.state.projects[&project]
        .events
        .iter()
        .find(|e| e.sequence == sequence)
        .unwrap()
        .clone();
    super::super::mutate(&service, &session, |state| {
        for n in 0..520 {
            append(
                state,
                project,
                None,
                progress(&format!("Later progress {n}")),
            )?;
        }
        Ok(())
    })
    .unwrap();
    let frozen = legacy(&service.store).unwrap();
    let permit = FormatPermit::fixture();
    let partition = Partition::new(&service, &session, &permit);
    activate(&partition);
    let prepared = partition
        .prepare(Uuid::new_v4(), frozen.state.revision, |state| {
            append(state, project, None, progress("After migration"))?;
            Ok(())
        })
        .unwrap();
    partition.commit(&prepared).unwrap();
    let Snapshot::Active(active) = partition.read().unwrap() else {
        panic!("not active")
    };
    // The existing decision-once lookup uses this exact ID/evidence pair in
    // either the current window or checkpoint. Partitioning must retain it.
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&Sha256::digest(format!("{project}:{request}"))[..16]);
    let duplicate = active.state.projects[&project]
        .checkpoint
        .decisions_and_blockers
        .iter()
        .find(|e| e.id == Uuid::from_bytes(bytes))
        .unwrap();
    assert_eq!(value(duplicate).unwrap(), value(&original).unwrap());
    assert_eq!(duplicate.sequence, sequence);
    assert_eq!(
        duplicate.evidence_refs,
        vec![format!(
            "user-command:{:x}",
            Sha256::digest(note.as_bytes())
        )]
    );
    let events = service
        .store
        .replay(&format!("project-activity:{project}"), 0, 1000)
        .unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.payload["id"] == original.id.to_string())
            .count(),
        1
    );
}

#[test]
fn copy_step_recovery_keeps_exact_original_identity_and_is_bounded_to_one_project() {
    let (_dir, service, session) = store();
    seed(&service);
    let permit = FormatPermit::fixture();
    let partition = Partition::new(&service, &session, &permit);
    let begun = partition.begin(Uuid::new_v4()).unwrap();
    assert_eq!(partition.begin(begun.migration_id).unwrap(), begun);
    let first = partition.step(begun.migration_id, begun.revision).unwrap();
    assert_eq!(first.copied_count, 1);
    assert_eq!(first.phase, MigrationPhase::Copying);
    let duplicate = partition.step(begun.migration_id, begun.revision).unwrap();
    assert_eq!(duplicate, first);
    let second = partition.step(first.migration_id, first.revision).unwrap();
    assert_eq!(second.copied_count, 2);
    assert_eq!(second.phase, MigrationPhase::Ready);
    assert_eq!(
        partition.step(begun.migration_id, begun.revision).unwrap(),
        first
    );
    assert!(service.store.load_projection(HEAD).unwrap().is_none());
}

#[test]
fn changed_source_marks_copy_stale_and_never_combines_different_generations() {
    let (_dir, service, session) = store();
    let (one, _) = seed(&service);
    let permit = FormatPermit::fixture();
    let partition = Partition::new(&service, &session, &permit);
    let begun = partition.begin(Uuid::new_v4()).unwrap();
    let first = partition.step(begun.migration_id, begun.revision).unwrap();
    super::super::mutate(&service, &session, |state| {
        append(state, one, None, progress("Source changed"))?;
        Ok(())
    })
    .unwrap();
    let stale = partition.step(first.migration_id, first.revision).unwrap();
    assert_eq!(stale.phase, MigrationPhase::Stale);
    assert!(partition
        .activate(stale.migration_id, stale.revision)
        .is_err());
    assert!(matches!(partition.read().unwrap(), Snapshot::Legacy(_)));
    let replacement = activate(&partition);
    assert_ne!(replacement.migration_id, stale.migration_id);
    for id in first.projects.keys() {
        assert!(service
            .store
            .load_projection(&shard_key(first.migration_id, *id))
            .unwrap()
            .is_some());
    }
}

#[test]
fn activation_refuses_changed_ready_source_without_touching_receipts_or_events() {
    let (_dir, service, session) = store();
    let (one, _) = seed(&service);
    let permit = FormatPermit::fixture();
    let partition = Partition::new(&service, &session, &permit);
    let ready = ready(&partition);
    let unchanged = observed(&service.store, one);
    assert_eq!(
        partition.step(ready.migration_id, ready.revision).unwrap(),
        ready
    );
    assert_eq!(observed(&service.store, one), unchanged);
    super::super::mutate(&service, &session, |state| {
        append(state, one, None, progress("New source revision"))?;
        Ok(())
    })
    .unwrap();
    let before = observed(&service.store, one);
    assert!(partition
        .activate(ready.migration_id, ready.revision)
        .is_err());
    assert_eq!(observed(&service.store, one), before);
    assert!(matches!(partition.read().unwrap(), Snapshot::Legacy(_)));
    assert_eq!(observed(&service.store, one), before);
    let stale = partition.step(ready.migration_id, ready.revision).unwrap();
    assert_eq!(stale.phase, MigrationPhase::Stale);
    assert_eq!(
        partition.step(ready.migration_id, ready.revision).unwrap(),
        stale
    );
    let next = activate(&partition);
    assert_ne!(next.migration_id, ready.migration_id);
}

#[test]
fn mutation_updates_only_changed_shard_and_keeps_replay_receipts_and_global_revision_distinct() {
    let (_dir, service, session) = store();
    let (one, two) = seed(&service);
    for _ in 0..3 {
        super::super::mutate(&service, &session, |_| Ok(())).unwrap();
    }
    let frozen = service.store.load_projection(KEY).unwrap();
    let permit = FormatPermit::fixture();
    let partition = Partition::new(&service, &session, &permit);
    let migration = activate(&partition);
    let other_key = shard_key(migration.migration_id, two);
    let other = service.store.load_projection(&other_key).unwrap();
    let prepared = partition
        .prepare(Uuid::new_v4(), 4, |state| {
            append(state, one, None, progress("New observed activity"))?;
            Ok(())
        })
        .unwrap();
    let receipt = partition.commit(&prepared).unwrap();
    assert_eq!(receipt.registry_revision, 5);
    assert_eq!(receipt.registry_head_revision, 2);
    let first_state = observed(&service.store, one);
    assert_eq!(partition.commit(&prepared).unwrap(), receipt);
    assert_eq!(observed(&service.store, one), first_state);
    assert_eq!(service.store.load_projection(&other_key).unwrap(), other);
    assert_eq!(service.store.load_projection(KEY).unwrap(), frozen);
    let next = partition.prepare(Uuid::new_v4(), 5, |_| Ok(())).unwrap();
    partition.commit(&next).unwrap();
    let later = observed(&service.store, one);
    assert_eq!(partition.commit(&prepared).unwrap(), receipt);
    assert_eq!(observed(&service.store, one), later);
    let mut changed = prepared.clone();
    changed.events[0].payload["text"] = "Different action".into();
    assert!(partition.commit(&changed).is_err());
    assert_eq!(observed(&service.store, one), later);
    assert!(partition
        .prepare(prepared.command_id, 6, |_| panic!(
            "replayed original closure"
        ))
        .is_err());
}

#[test]
fn stale_preparation_and_core_change_fail_atomically_without_replaying_events() {
    let (_dir, service, session) = store();
    let (one, _) = seed(&service);
    let permit = FormatPermit::fixture();
    let partition = Partition::new(&service, &session, &permit);
    activate(&partition);
    let a = partition
        .prepare(Uuid::new_v4(), 1, |state| {
            append(state, one, None, progress("A"))?;
            Ok(())
        })
        .unwrap();
    let b = partition
        .prepare(Uuid::new_v4(), 1, |state| {
            append(state, one, None, progress("B"))?;
            Ok(())
        })
        .unwrap();
    partition.commit(&a).unwrap();
    let before = observed(&service.store, one);
    assert!(partition.commit(&b).is_err());
    assert_eq!(observed(&service.store, one), before);
    let c = partition.prepare(Uuid::new_v4(), 2, |_| Ok(())).unwrap();
    service.begin_execution_lifecycle().unwrap();
    let before = observed(&service.store, one);
    assert!(partition.commit(&c).is_err());
    assert_eq!(observed(&service.store, one), before);
}

#[test]
fn staged_or_active_shard_substitution_never_falls_back_to_legacy() {
    for active in [false, true] {
        let (_dir, service, session) = store();
        let (one, _) = seed(&service);
        let permit = FormatPermit::fixture();
        let partition = Partition::new(&service, &session, &permit);
        let migration = ready(&partition);
        if active {
            partition
                .activate(migration.migration_id, migration.revision)
                .unwrap();
        }
        let key = shard_key(migration.migration_id, one);
        let p = service.store.load_projection(&key).unwrap().unwrap();
        let mut wrong = p.value.clone();
        wrong["projectId"] = Uuid::new_v4().to_string().into();
        service
            .store
            .commit(&key, p.revision, &Uuid::new_v4().to_string(), &wrong, &[])
            .unwrap();
        if active {
            assert!(partition.read().is_err());
        } else {
            assert!(partition
                .activate(migration.migration_id, migration.revision)
                .is_err());
        }
        assert!(service.store.load_projection(KEY).unwrap().is_some());
    }
}

#[test]
fn reopen_resumes_explicit_copy_only_and_preserves_original_writer_ownership() {
    use crate::{Actor, Command, Operation};
    let (dir, service, session) = store();
    let root = dir.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let project = service
        .execute(Command {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: 0,
            actor: Actor::User,
            operation: Operation::CreateProject {
                name: "Partition fixture".into(),
                root_path: root.to_string_lossy().into(),
            },
        })
        .unwrap();
    let id: Uuid = project.project.unwrap().id.parse().unwrap();
    let writer = service
        .reserve_direct_chat_writer(&session, id, project.revision, Uuid::new_v4())
        .unwrap();
    let run = service
        .register_project_run(
            &session,
            &writer,
            ProjectRunInput {
                conversation_id: "original-conversation".into(),
                task_id: None,
                parent_run_id: None,
                provider: Provider::Codex,
                objective: "Keep the original owner".into(),
                depends_on: vec![],
                parallel_enabled: false,
            },
        )
        .unwrap();
    assert!(service.try_start_project_run(&session, &run).unwrap());
    let prior = legacy(&service.store).unwrap().state;
    let execution = service
        .store
        .load_projection(crate::execution::KEY)
        .unwrap();
    let permit = FormatPermit::fixture();
    let partition = Partition::new(&service, &session, &permit);
    let begun = partition.begin(Uuid::new_v4()).unwrap();
    assert_eq!(
        service
            .store
            .load_projection(crate::execution::KEY)
            .unwrap(),
        execution
    );
    drop(writer);
    drop(service);
    let reopened =
        CoordinatorService::new(Store::open(dir.path().join("partition.db"), &[92; 32]).unwrap());
    let fresh = reopened.begin_execution_lifecycle().unwrap();
    let fenced = reopened
        .store
        .load_projection(crate::execution::KEY)
        .unwrap();
    let partition = Partition::new(&reopened, &fresh, &permit);
    assert!(matches!(partition.read().unwrap(), Snapshot::Legacy(_)));
    assert_eq!(controller(&reopened.store).unwrap().unwrap(), begun);
    let ready = partition.step(begun.migration_id, begun.revision).unwrap();
    partition
        .activate(ready.migration_id, ready.revision)
        .unwrap();
    let Snapshot::Active(active) = partition.read().unwrap() else {
        panic!("not active")
    };
    assert_eq!(value(&active.state).unwrap(), value(&prior).unwrap());
    assert!(reopened.try_start_project_run(&fresh, &run).is_err());
    // The established metadata fence is still applied only by an explicit
    // mutation. It cannot release, resume or reconstruct the native owner.
    let prepared = partition
        .prepare(Uuid::new_v4(), active.state.revision, |_| Ok(()))
        .unwrap();
    partition.commit(&prepared).unwrap();
    let Snapshot::Active(after) = partition.read().unwrap() else {
        panic!("not active")
    };
    assert_eq!(
        after.state.runs[&run.run_id].phase,
        RunPhase::RecoveryRequired
    );
    assert_eq!(
        reopened
            .store
            .load_projection(crate::execution::KEY)
            .unwrap(),
        fenced
    );
    assert_eq!(
        crate::execution::ExecutionAuthority::new(&reopened.store)
            .snapshot()
            .unwrap()
            .unreleased_writer_leases()
            .count(),
        1
    );
}

#[test]
fn excessive_attribution_refuses_without_changing_legacy_storage() {
    let (_dir, service, session) = store();
    let mut state = Registry::default();
    for _ in 0..65 {
        append(
            &mut state,
            Uuid::new_v4(),
            None,
            progress("Attributable source"),
        )
        .unwrap();
    }
    state.revision = 1;
    write_legacy(&service, &state, "too-many-owners");
    let before = service.store.load_projection(KEY).unwrap();
    let permit = FormatPermit::fixture();
    assert!(Partition::new(&service, &session, &permit)
        .begin(Uuid::new_v4())
        .is_err());
    assert_eq!(service.store.load_projection(KEY).unwrap(), before);
    assert!(service.store.load_projection(MIGRATION).unwrap().is_none());
    assert_eq!(
        super::super::load_store(&service.store)
            .unwrap()
            .projects
            .len(),
        65
    );
}

#[test]
fn oversized_or_excessive_companions_never_partially_publish() {
    let (_dir, service, session) = store();
    let (one, _) = seed(&service);
    let permit = FormatPermit::fixture();
    let partition = Partition::new(&service, &session, &permit);
    activate(&partition);
    let before = observed(&service.store, one);
    assert!(partition
        .prepare(Uuid::new_v4(), 1, |state| {
            state.projects.get_mut(&one).unwrap().events[0].text = "x".repeat(COMMIT_BYTES);
            Ok(())
        })
        .is_err());
    assert_eq!(observed(&service.store, one), before);
    // 64 exact owners fit attribution, but 62 new shards + head + two guards
    // exceed the existing atomic dependency bound. Never drop companions.
    let projects: Vec<_> = (0..62).map(|_| Uuid::new_v4()).collect();
    assert!(partition
        .prepare(Uuid::new_v4(), 1, |state| {
            for project in &projects {
                append(state, *project, None, progress("New project"))?;
            }
            Ok(())
        })
        .is_err());
    assert_eq!(observed(&service.store, one), before);
    let Snapshot::Active(active) = partition.read().unwrap() else {
        panic!("not active")
    };
    assert_eq!(active.state.projects.len(), 2);
    for project in projects {
        assert!(service
            .store
            .load_projection(&shard_key(active.head.layout_id, project))
            .unwrap()
            .is_none());
    }
}
