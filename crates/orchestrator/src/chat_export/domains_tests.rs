use super::*;
use crate::file_operations::*;
use crate::native_process_evidence::*;

#[test]
fn original_version_two_preview_never_selects_later_added_learning_family() {
    let f = Fixture::new();
    f.append(1);
    file(&f, "v2-native.txt");
    process(&f);
    let proposal = Uuid::new_v4();
    let key = format!("learning-proposal:{}:{proposal}", f.project);
    // Deliberately incomplete candidate must never reach an old v2 reader.
    // It has a valid candidate index shape/ownership, but cannot authenticate as
    // an actual staged proposal if v3 selection is accidentally substituted.
    let body = json!({"request":{"reference":{"projectId":f.project,"proposalId":proposal}}});
    f.service
        .store
        .commit_with_inventory(
            &key,
            0,
            &Uuid::new_v4().to_string(),
            &body,
            &[codeswitch_storage::NewEvent::new(
                &key,
                "learningProposalStaged",
                body.clone(),
            )],
            &[],
            &[],
            &codeswitch_storage::CommitInventory::project(&f.project.to_string(), 1),
        )
        .unwrap();
    let fresh = f
        .service
        .prepare_chat_export_preview(&f.session, &f.request())
        .unwrap();
    let request = f.request();
    let mut original = state::load(&f.service, fresh.operation.operation_id)
        .unwrap()
        .unwrap();
    original.format = 2;
    original.operation_id = request.request_id;
    original.creation_digest = state::digest(&request).unwrap();
    original.owner.id = Uuid::new_v4();
    original
        .coverage
        .retain(|v| v.domain != "stagedLearningProposal");
    let gate = f.service.store.dispatch_guard().unwrap();
    let core = crate::working_copy::check_session(&f.service, &f.session).unwrap();
    let lifecycle =
        crate::project_lifecycle::active_project_fence(&f.service.store, f.project).unwrap();
    let old = state::create(
        &f.service,
        &gate,
        core,
        lifecycle.projection_guard,
        original,
    )
    .unwrap();
    drop(gate);
    let (ready, entries) = scan(&f, old.work.as_ref().unwrap());
    assert_eq!(entries.len(), 6);
    assert!(!entries
        .iter()
        .any(|v| v["domain"] == "stagedLearningProposal"));
    let ArchiveExportPhase::Ready { seal } = ready.state else {
        panic!("missing old seal")
    };
    assert_eq!(seal.format, state::PROJECT_FORMAT_V2);
    assert!(f
        .service
        .read_chat_export_chunk(&f.session, &f.blobs, fresh.work.as_ref().unwrap())
        .is_err());
}

fn file(f: &Fixture, path: &str) -> Uuid {
    let snapshot = f.service.snapshot().unwrap();
    let request = FileEntryRequest {
        project_id: f.project,
        original_project_revision: snapshot.revision,
        requested_binding: Some(
            f.service
                .resolve_working_copy(&f.session, f.project, "original")
                .unwrap()
                .binding,
        ),
        command_id: Uuid::new_v4(),
        operation: FileEntryOperation::CreateFile { path: path.into() },
    };
    f.service
        .perform_file_entry(&f.session, &request, |root| {
            std::fs::write(root.join(path), "disposable original file").unwrap();
            FileEntryOutcome::Completed(FileEntryChange {
                project_id: f.project,
                command_id: request.command_id,
                path: path.into(),
                destination: None,
            })
        })
        .unwrap();
    request.command_id
}
fn process(f: &Fixture) -> Uuid {
    let resolved = f
        .service
        .resolve_working_copy(&f.session, f.project, "original")
        .unwrap();
    let request = PrepareNativeProcess {
        request_id: Uuid::new_v4(),
        project_id: f.project,
        original_project_revision: f.service.snapshot().unwrap().revision,
        binding: resolved.binding,
        kind: NativeProcessKind::PtyShell,
        canonical_cwd: resolved.root.to_str().unwrap().into(),
        program: "/bin/sh".into(),
        args: vec!["-l".into()],
        definition: None,
        native_service_session_id: None,
    };
    let batch = f
        .service
        .prepare_native_process(&f.session, &request)
        .unwrap();
    f.service
        .append_native_launcher_observation(
            &f.session,
            &AppendNativeProcessObservation {
                event_id: Uuid::new_v4(),
                project_id: f.project,
                process_run_id: batch.receipt.process_run_id,
                expected_revision: batch.receipt.revision,
                observed_at_ms: 10,
                data: NativeProcessData::LaunchNotStarted {
                    detail: "Fixture records no process launch.".into(),
                },
            },
        )
        .unwrap();
    batch.receipt.process_run_id
}
fn scan(f: &Fixture, work: &ArchiveExportWork) -> (ArchiveExportOperation, Vec<serde_json::Value>) {
    let mut entries = vec![];
    loop {
        let chunk = f
            .service
            .read_chat_export_chunk(&f.session, &f.blobs, work)
            .unwrap();
        entries.extend(
            chunk
                .rows
                .iter()
                .map(|row| serde_json::from_slice(&row.normalized).unwrap()),
        );
        let done = chunk.final_chunk;
        let view = f
            .service
            .acknowledge_chat_export_chunk(
                &f.session,
                work,
                chunk,
                ArchiveExportWriteProgress::default(),
            )
            .unwrap();
        if done {
            return (view, entries);
        }
    }
}
#[test]
fn preview_and_save_include_exact_native_sources_and_exclude_later_effects() {
    let f = Fixture::new();
    f.append(1);
    let request = file(&f, "first.txt");
    let run = process(&f);
    let original = f.request();
    let prepared = f
        .service
        .prepare_chat_export_preview(&f.session, &original)
        .unwrap();
    file(&f, "after-watermark.txt");
    let (ready, entries) = scan(&f, prepared.work.as_ref().unwrap());
    assert_eq!(entries.len(), 6); // one chat, three file phases, process intent/result
    let ArchiveExportPhase::Ready { seal } = &ready.state else {
        panic!("missing seal")
    };
    assert_eq!(seal.format, state::PROJECT_FORMAT);
    assert_eq!(seal.totals.events, 6);
    assert_eq!(seal.totals.captured_raw_references, 1);
    assert_eq!(seal.totals.omitted_raw, 5);
    let files: Vec<_> = entries
        .iter()
        .filter(|row| row["domain"] == "nativeFileOperation")
        .collect();
    assert_eq!(files.len(), 3);
    assert!(files
        .iter()
        .all(|row| row["originalRequestId"] == request.to_string()
            && row["affectedObjects"]["sourcePath"] == "first.txt"));
    assert!(entries
        .iter()
        .filter(|row| row["domain"] == "nativeProcessObservation")
        .all(|row| row["affectedObjects"]["processRunId"] == run.to_string()));
    assert!(!serde_json::to_string(&entries)
        .unwrap()
        .contains("after-watermark"));
    let save = f
        .service
        .prepare_chat_export_save(&f.session, &f.save_request(&ready))
        .unwrap();
    let work = save.work.as_ref().unwrap();
    f.service
        .select_chat_export_destination(&f.session, work, "fixture.tar", json!({"fixture":true}))
        .unwrap();
    let (saved_scan, saved_entries) = scan(&f, work);
    assert_eq!(saved_entries, entries);
    assert_eq!(saved_scan.progress.evidence_digest, seal.evidence_digest);
    assert!(f
        .service
        .prepare_chat_export_preview(&f.session, &original)
        .unwrap()
        .work
        .is_none());
}
#[test]
fn legacy_format_owner_keeps_original_canonical_bytes_and_omits_new_native_domains() {
    let f = Fixture::new();
    f.append(1);
    file(&f, "not-in-legacy.txt");
    process(&f);
    let preview = f
        .service
        .prepare_chat_export_preview(&f.session, &f.request())
        .unwrap();
    let (current, entries) = scan(&f, preview.work.as_ref().unwrap());
    let old_request = f.request();
    let mut record = state::load(&f.service, preview.operation.operation_id)
        .unwrap()
        .unwrap();
    record.format = 1;
    record.operation_id = old_request.request_id;
    record.creation_digest = state::digest(&old_request).unwrap();
    record.revision = 1;
    record.owner.id = Uuid::new_v4();
    record.state = ArchiveExportPhase::Preparing;
    record.coverage = vec![ArchiveExportCoverage {
        domain: "ordinaryCanonicalHistory".into(),
        status: "selected".into(),
        reason: "Frozen original fixture selection".into(),
    }];
    let gate = f.service.store.dispatch_guard().unwrap();
    let core = crate::working_copy::check_session(&f.service, &f.session).unwrap();
    let lifecycle =
        crate::project_lifecycle::active_project_fence(&f.service.store, f.project).unwrap();
    let old = state::create(&f.service, &gate, core, lifecycle.projection_guard, record).unwrap();
    drop(gate);
    let (ready, old_entries) = scan(&f, old.work.as_ref().unwrap());
    assert_eq!(old_entries.len(), 1);
    assert_eq!(old_entries[0], entries[0]);
    let ArchiveExportPhase::Ready { seal } = ready.state else {
        panic!("missing old seal")
    };
    assert_eq!(seal.format, state::FORMAT);
    assert_ne!(seal.evidence_digest, current.progress.evidence_digest);
    assert!(f
        .service
        .prepare_chat_export_preview(&f.session, &old_request)
        .unwrap()
        .work
        .is_none());
}

#[test]
fn changed_original_native_command_refuses_preview_and_never_uses_latest_head() {
    let f = Fixture::new();
    let original = file(&f, "frozen-original.txt");
    file(&f, "later-original.txt");
    let query = crate::file_operations::evidence::FileEvidenceSearchRequest {
        recorded_dates: None,
        project_id: f.project,
        query: "frozen-original".into(),
        request_id: Some(original),
        phase: None,
        limit: 20,
    };
    let selected = f
        .service
        .search_file_evidence(&f.session, &query)
        .unwrap()
        .matches
        .remove(0)
        .reference;
    let preview = f
        .service
        .prepare_chat_export_preview(&f.session, &f.request())
        .unwrap();
    let connection = rusqlite::Connection::open(f._dir.path().join("store.db")).unwrap();
    connection
        .pragma_update(None, "key", format!("x'{}'", "4b".repeat(32)))
        .unwrap();
    connection.execute("UPDATE commands SET projection_json=json_set(projection_json,'$.view.detail','forged retained result') WHERE command_id=?1",[selected.original_command_id]).unwrap();
    let work = preview.work.unwrap();
    let mut rejected = false;
    for _ in 0..16 {
        match f
            .service
            .read_chat_export_chunk(&f.session, &f.blobs, &work)
        {
            Err(_) => {
                rejected = true;
                break;
            }
            Ok(chunk) => {
                let done = chunk.final_chunk;
                f.service
                    .acknowledge_chat_export_chunk(
                        &f.session,
                        &work,
                        chunk,
                        ArchiveExportWriteProgress::default(),
                    )
                    .unwrap();
                if done {
                    break;
                }
            }
        }
    }
    assert!(
        rejected,
        "A later valid file request cannot replace a corrupted original"
    );
    let view = f
        .service
        .inspect_chat_export(
            &f.session,
            &ArchiveExportInspectRequest {
                project_id: f.project,
                operation_id: work.operation_id(),
            },
        )
        .unwrap()
        .unwrap();
    assert!(!matches!(view.state, ArchiveExportPhase::Ready { .. }));
}

#[test]
fn missing_or_changed_export_control_progress_cannot_restart_the_original_request() {
    for damage in 0..4 {
        let f = Fixture::new();
        f.append(1);
        let request = f.request();
        let prepared = f
            .service
            .prepare_chat_export_preview(&f.session, &request)
            .unwrap();
        let _ready = f.ready(prepared.work.as_ref().unwrap());
        let before = f.service.store.event_sequence_watermark().unwrap();
        let connection = rusqlite::Connection::open(f._dir.path().join("store.db")).unwrap();
        connection
            .pragma_update(None, "key", format!("x'{}'", "4b".repeat(32)))
            .unwrap();
        connection
            .pragma_update(None, "foreign_keys", "OFF")
            .unwrap();
        match damage {
            0 => {
                connection
                    .execute(
                        "DELETE FROM projections WHERE projection_key=?1",
                        [state::key(request.request_id)],
                    )
                    .unwrap();
            }
            1 => {
                connection
                    .execute(
                        "DELETE FROM commands WHERE command_id=?1",
                        [format!("chat-export-create:{}", request.request_id)],
                    )
                    .unwrap();
            }
            2 => {
                connection
                    .execute(
                        "DELETE FROM projections WHERE projection_key=?1",
                        [state::progress_key(request.request_id)],
                    )
                    .unwrap();
            }
            _ => {
                connection.execute("UPDATE projections SET value_json=json_set(value_json,'$.view.afterSequence',0) WHERE projection_key=?1",[state::progress_key(request.request_id)]).unwrap();
            }
        }
        assert!(f
            .service
            .prepare_chat_export_preview(&f.session, &request)
            .is_err());
        assert_eq!(f.service.store.event_sequence_watermark().unwrap(), before);
    }
}
