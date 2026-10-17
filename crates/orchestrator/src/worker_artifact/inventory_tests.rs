//! Real encrypted journals/blobs and held synthetic workspaces; no native backend.
use super::*;
use codeswitch_storage::{InventoryDisposition, InventoryRecordKind, ProjectDeletionInventory};
use std::cell::Cell;

thread_local! { static LEGACY: Cell<bool> = const { Cell::new(false) }; }
pub(super) fn legacy_commits() -> bool {
    LEGACY.get()
}
struct Legacy;
impl Legacy {
    fn new() -> Self {
        assert!(!LEGACY.replace(true));
        Self
    }
}
impl Drop for Legacy {
    fn drop(&mut self) {
        LEGACY.set(false);
    }
}

fn view(f: &Fixture) -> ProjectDeletionInventory {
    f.service
        .store
        .project_deletion_inventory(&f.requests[0].selection.expected_project_id.to_string())
        .unwrap()
}
fn row<'a>(
    v: &'a ProjectDeletionInventory,
    kind: InventoryRecordKind,
    id: &str,
) -> &'a codeswitch_storage::InventoryRecordSummary {
    v.records
        .iter()
        .find(|r| r.kind == kind && r.id == id)
        .unwrap()
}
fn owned(v: &ProjectDeletionInventory, kind: InventoryRecordKind, id: &str) {
    let r = row(v, kind, id);
    assert_eq!(r.disposition, InventoryDisposition::ProjectExclusive);
    assert_eq!(
        r.ownership.as_ref().unwrap().projects.as_slice(),
        std::slice::from_ref(&v.project_id)
    );
    assert!(!r.ownership.as_ref().unwrap().application);
}
fn application(v: &ProjectDeletionInventory, kind: InventoryRecordKind, id: &str) {
    let r = row(v, kind, id);
    assert_eq!(r.disposition, InventoryDisposition::Application);
    assert!(r.ownership.as_ref().unwrap().application);
    assert!(r.ownership.as_ref().unwrap().projects.is_empty());
}
fn refs(v: &ProjectDeletionInventory, hash: &str) -> usize {
    v.resources
        .iter()
        .find(|r| r.resource.identity == hash)
        .map_or(0, |r| r.reference_count)
}
fn observation_refs(f: &Fixture, record: &WorkspaceObservationRecord) -> usize {
    use std::collections::BTreeSet;
    let store = &f.service.store;
    let id = record.binding.observation_id;
    let mut expected = BTreeSet::new();
    for (key, command, staged) in [
        (
            format!("workspace.observation-evidence.v1.{id}"),
            format!("observe-evidence-{id}"),
            true,
        ),
        (
            format!(
                "workspace.observation.v1.{}",
                record.binding.allocation.binding.workspace_id
            ),
            format!("observe-commit-{id}"),
            false,
        ),
    ] {
        let proof = store
            .load_command_evidence(&key, &command)
            .unwrap()
            .unwrap();
        let saved = if staged {
            &proof.projection["observation"]["record"]
        } else {
            &proof.projection["record"]
        };
        assert_eq!(saved, &json(record).unwrap());
        expected.insert((InventoryRecordKind::Command, command));
        assert_eq!(proof.events.len(), 1);
        expected.insert((
            InventoryRecordKind::Event,
            proof.events[0].sequence.to_string(),
        ));
        // Latest observation projection may now reference a different blob;
        // immutable earlier command/event and evidence-stage rows remain.
        if store.load_projection(&key).unwrap().unwrap().value == proof.projection {
            expected.insert((InventoryRecordKind::Projection, key));
        }
    }
    let mut scan = store
        .begin_deletion_inventory(&record.binding.allocation.binding.project_id)
        .unwrap();
    let mut actual = BTreeSet::new();
    loop {
        let page = scan.next_page(13).unwrap();
        for edge in page.resource_references {
            let key = (edge.record_kind, edge.record_id);
            if edge.resource.identity == record.evidence.hash && expected.contains(&key) {
                assert!(actual.insert(key));
            }
        }
        if page.complete {
            break;
        }
    }
    assert_eq!(actual, expected);
    expected.len()
}
fn command(id: Uuid, revision: u64) -> String {
    format!("artifact:{id}:{revision}")
}
fn manifest(owner: &WorkerArtifactOwner<'_, '_>) -> PendingCommit {
    assert_eq!(owner.journal.as_ref().unwrap().revision, 2);
    let captured = owner.captured.as_ref().unwrap();
    let mut j = owner.journal.clone().unwrap();
    j.revision = 3;
    j.phase = ArtifactPhase::ManifestStaged;
    j.artifact = Some(WorkerArtifactRecord {
        artifact_id: j.artifact_id,
        revision: owner.command.expected_artifact_revision + 1,
        source: j.source.clone(),
        working_tree_digest: captured.working_tree_digest().into(),
        archive: codec::describe(captured.snapshot(), &owner.options.cancellation).unwrap(),
        execution_available: false,
    });
    PendingCommit {
        journal: j,
        index: None,
        head: None,
        next: OwnerState::Staged,
    }
}
fn persist(f: &Fixture, p: &PendingCommit) -> Result<()> {
    let gate = f.service.store.dispatch_guard().unwrap();
    persist_pending(&f.service.store, &gate, p)
}
fn overwrite(f: &Fixture, key: &str, value: &Value, label: &str) {
    let revision = f
        .service
        .store
        .load_projection(key)
        .unwrap()
        .unwrap()
        .revision;
    f.service
        .store
        .commit(key, revision, label, value, &[])
        .unwrap();
}

#[test]
fn every_stage_maps_observation_and_exact_archive_refs_with_application_pending() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "inventory-stages");
        let mut owner = f.service.worker_artifacts().owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        let mut seen = 0;
        for _ in 0..8 {
            owner.advance()?;
            let j = owner.journal.as_ref().unwrap();
            if seen == j.revision {
                continue;
            }
            seen = j.revision;
            let v = view(&f);
            owned(
                &v,
                InventoryRecordKind::Projection,
                &journal_key(j.artifact_id),
            );
            owned(
                &v,
                InventoryRecordKind::Command,
                &command(j.artifact_id, j.revision),
            );
            let proof = f
                .service
                .store
                .load_command_evidence(
                    &journal_key(j.artifact_id),
                    &command(j.artifact_id, j.revision),
                )
                .unwrap()
                .unwrap();
            owned(
                &v,
                InventoryRecordKind::Event,
                &proof.events[0].sequence.to_string(),
            );
            application(&v, InventoryRecordKind::Projection, ledger::PENDING_KEY);
            if j.revision == 1 || j.revision == 5 {
                application(
                    &v,
                    InventoryRecordKind::Event,
                    &proof.events[1].sequence.to_string(),
                );
            }
            assert_eq!(
                refs(&v, &j.source.observation.evidence.hash),
                1 + 2 * j.revision as usize + observation_refs(&f, &j.source.observation)
            );
            if let Some(a) = &j.artifact {
                for chunk in &a.archive.chunks {
                    assert_eq!(refs(&v, &chunk.hash), 1 + 2 * (j.revision - 2) as usize);
                }
                if j.revision == 3 {
                    assert!(a.archive.chunks.iter().all(|b| f.blobs.get(b).is_err()));
                }
            }
            if j.revision == 4 {
                owned(
                    &v,
                    InventoryRecordKind::Projection,
                    &head_key(workspace.binding().workspace_id),
                );
                owned(
                    &v,
                    InventoryRecordKind::Event,
                    &proof.events[1].sequence.to_string(),
                );
            }
            assert!(
                !v.confirmation_available
                    && !v.physical_blob_inventory_complete
                    && !v.live_work_settled
            );
            if j.revision == 5 {
                break;
            }
        }
        assert_eq!(seen, 5);
        assert!(read_pending(&f.service.store)?.artifacts.is_empty());
        Ok(())
    });
}

#[test]
fn sql_guard_failure_leaves_no_manifest_command_event_or_inventory() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "inventory-guard");
        let mut owner = f.service.worker_artifacts().owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        for _ in 0..3 {
            owner.advance()?;
        }
        let mut pending = manifest(&owner);
        pending.journal.guards.push(ProjectionGuard {
            key: "inventory-missing-guard".into(),
            expected_revision: 1,
        });
        let before = view(&f);
        assert!(matches!(
            persist(&f, &pending),
            Err(Error::StaleRevision { .. })
        ));
        assert_eq!(view(&f), before);
        assert!(f
            .service
            .store
            .load_command_evidence(
                &journal_key(pending.journal.artifact_id),
                &command(pending.journal.artifact_id, 3)
            )
            .unwrap()
            .is_none());
        assert_eq!(
            read_journal(&f.service.store, pending.journal.artifact_id)?
                .unwrap()
                .revision,
            2
        );
        Ok(())
    });
}

#[test]
fn exact_lost_ack_at_each_inventory_boundary_preserves_mappings_after_stop() {
    for revision in [1, 3, 4, 5] {
        let f = Fixture::new();
        f.prepared(|workspace, job| {
            let c = f.command(workspace, job, "inventory-lost-ack");
            let options = VolumeOperationOptions::default();
            let mut owner = f
                .service
                .worker_artifacts()
                .owner(&f.session, &c, workspace, &f.blobs, &options)?;
            owner.fail_ack_revision = Some(revision);
            let mut failed = false;
            for _ in 0..8 {
                match owner.advance() {
                    Err(Error::Persistence(_)) => {
                        failed = true;
                        break;
                    }
                    Ok(_) => {}
                    other => panic!("unexpected {other:?}"),
                }
            }
            assert!(failed);
            let pending = json(&owner.pending.as_ref().unwrap().journal)?;
            let before = view(&f);
            options.cancellation.cancel();
            owner.advance()?;
            assert_eq!(json(owner.journal.as_ref().unwrap())?, pending);
            assert_eq!(view(&f), before);
            assert!(!owner.progress().persistence_pending);
            if revision < 5 {
                assert!(owner.advance().is_err());
            }
            Ok(())
        });
    }
}

#[test]
fn failed_blob_publication_keeps_all_expected_references_without_reobserving() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "inventory-blob-failure");
        let mut owner = f.service.worker_artifacts().owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        for _ in 0..4 {
            owner.advance()?;
        }
        let before = view(&f);
        let root = f._temp.path().join("blobs");
        let held = f._temp.path().join("held-blobs");
        fs::rename(&root, &held).unwrap();
        fs::write(&root, b"blocked").unwrap();
        let error = owner.advance();
        fs::remove_file(&root).unwrap();
        fs::rename(&held, &root).unwrap();
        assert!(matches!(error, Err(Error::Persistence(_))));
        assert_eq!(view(&f), before);
        fs::write(workspace.root().join("app.txt"), b"later bytes").unwrap();
        let done = finish(&mut owner);
        let snapshot =
            f.service
                .worker_artifacts()
                .open(&f.session, done.record.artifact_id, &f.blobs)?;
        assert_eq!(
            snapshot.file_contents().next().unwrap().1,
            b"original captured bytes\n"
        );
        Ok(())
    });
}

#[test]
fn repeated_real_archives_share_chunks_and_retain_each_observation_and_old_receipt() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let mut records = vec![];
        for name in ["inventory-version-a", "inventory-version-b"] {
            let c = f.command(workspace, job, name);
            let mut owner = f.service.worker_artifacts().owner(
                &f.session,
                &c,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default(),
            )?;
            records.push(finish(&mut owner).record);
        }
        assert_eq!(records[0].archive, records[1].archive);
        assert_ne!(
            records[0].source.observation.evidence,
            records[1].source.observation.evidence
        );
        let v = view(&f);
        for r in &records {
            assert_eq!(
                refs(&v, &r.source.observation.evidence.hash),
                11 + observation_refs(&f, &r.source.observation)
            );
            owned(&v, InventoryRecordKind::Command, &command(r.artifact_id, 3));
        }
        for b in &records[0].archive.chunks {
            assert_eq!(refs(&v, &b.hash), 14);
        }
        let mut scan = f
            .service
            .store
            .begin_deletion_inventory(&v.project_id)
            .unwrap();
        let mut resources = vec![];
        let mut edges = vec![];
        loop {
            let p = scan.next_page(7).unwrap();
            resources.extend(p.resources);
            edges.extend(p.resource_references);
            if p.complete {
                break;
            }
        }
        for b in &records[0].archive.chunks {
            assert_eq!(
                resources
                    .iter()
                    .find(|r| r.resource.identity == b.hash)
                    .unwrap()
                    .reference_count,
                14
            );
            assert_eq!(
                edges
                    .iter()
                    .filter(|e| e.resource.identity == b.hash)
                    .count(),
                14
            );
        }
        assert!(edges.iter().all(|e| e.record_id != ledger::PENDING_KEY));
        Ok(())
    });
}

#[test]
fn reopened_store_reads_exact_artifact_mapping_without_republication() {
    let f = Fixture::new();
    let mut saved = None;
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "inventory-reopen");
        let mut o = f.service.worker_artifacts().owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        saved = Some((c, finish(&mut o)));
        Ok(())
    });
    let before = view(&f);
    let (command, receipt) = saved.unwrap();
    let Fixture {
        _temp,
        _provider_lock,
        service,
        session,
        blobs: _,
        source: _,
        root: _,
        database,
        requests: _,
    } = f;
    drop(service);
    let service = CoordinatorService::new(Store::open(&database, &KEY).unwrap());
    let recovered = service
        .worker_artifacts()
        .receipt(&session, &command)
        .unwrap()
        .unwrap();
    assert_eq!(
        json(&recovered.record).unwrap(),
        json(&receipt.record).unwrap()
    );
    assert_eq!(
        service
            .store
            .project_deletion_inventory(&before.project_id)
            .unwrap(),
        before
    );
    drop(service);
    drop(_provider_lock);
    drop(_temp);
}

#[test]
fn legacy_exact_ack_survives_unavailable_new_source_without_backfill_or_preflight() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "inventory-legacy");
        let original = {
            let _old = Legacy::new();
            let mut o = f.service.worker_artifacts().owner(
                &f.session,
                &c,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default(),
            )?;
            finish(&mut o)
        };
        let key = format!(
            "workspace.capture.v1.{}",
            original.record.source.job.capture_id
        );
        overwrite(
            &f,
            &key,
            &serde_json::json!({"missing":"original capture source"}),
            "inventory-lose-capture",
        );
        let before = view(&f);
        assert_eq!(
            row(
                &before,
                InventoryRecordKind::Command,
                &command(original.record.artifact_id, 5)
            )
            .disposition,
            InventoryDisposition::Unmapped
        );
        assert!(crate::worker_repository_input::authenticate(
            &f.service.store,
            &original.record.source.allocation,
            Some(&original.record.source.job)
        )
        .is_err());
        let mut retry = f.service.worker_artifacts().owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        let recovered = retry.advance()?.receipt.unwrap();
        assert!(recovered.duplicate);
        assert_eq!(json(&recovered.record)?, json(&original.record)?);
        assert_eq!(view(&f), before);
        let mut changed = c.clone();
        changed.expected_artifact_revision += 1;
        assert!(f
            .service
            .worker_artifacts()
            .receipt(&f.session, &changed)
            .is_err());
        assert_eq!(view(&f), before);
        Ok(())
    });
}

#[test]
fn legacy_reserved_and_reading_progress_maps_only_new_manifest_and_later_receipts() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "inventory-legacy-stage");
        let mut owner = f.service.worker_artifacts().owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        {
            let _old = Legacy::new();
            owner.advance()?;
            owner.advance()?;
        }
        let result = finish(&mut owner);
        let v = view(&f);
        for revision in [1, 2] {
            assert_eq!(
                row(
                    &v,
                    InventoryRecordKind::Command,
                    &command(result.record.artifact_id, revision)
                )
                .disposition,
                InventoryDisposition::Unmapped
            );
        }
        for revision in [3, 4, 5] {
            owned(
                &v,
                InventoryRecordKind::Command,
                &command(result.record.artifact_id, revision),
            );
        }
        assert_eq!(
            refs(&v, &result.record.source.observation.evidence.hash),
            7 + observation_refs(&f, &result.record.source.observation)
        );
        Ok(())
    });
}

#[test]
fn new_version_after_legacy_maps_only_new_version_and_new_heads() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "inventory-legacy-old");
        let old = {
            let _legacy = Legacy::new();
            let mut o = f.service.worker_artifacts().owner(
                &f.session,
                &c,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default(),
            )?;
            finish(&mut o)
        };
        let c = f.command(workspace, job, "inventory-modern-new");
        let mut o = f.service.worker_artifacts().owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        let new = finish(&mut o);
        let v = view(&f);
        assert_eq!(
            row(
                &v,
                InventoryRecordKind::Projection,
                &journal_key(old.record.artifact_id)
            )
            .disposition,
            InventoryDisposition::Unmapped
        );
        owned(
            &v,
            InventoryRecordKind::Projection,
            &journal_key(new.record.artifact_id),
        );
        owned(
            &v,
            InventoryRecordKind::Projection,
            &head_key(workspace.binding().workspace_id),
        );
        for b in &new.record.archive.chunks {
            assert_eq!(refs(&v, &b.hash), 7);
        }
        Ok(())
    });
}

#[test]
fn reconstructed_legacy_stage_remains_interrupted_without_inventory_or_new_effects() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "inventory-legacy-interrupted");
        {
            let _legacy = Legacy::new();
            let mut o = f.service.worker_artifacts().owner(
                &f.session,
                &c,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default(),
            )?;
            for _ in 0..4 {
                o.advance()?;
            }
        }
        let before = view(&f);
        let lifecycle = WorkspaceLifecycleService::new(&f.service.store)
            .snapshot()?
            .revision;
        let mut retry = f.service.worker_artifacts().owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        assert!(retry.advance().is_err());
        assert_eq!(view(&f), before);
        assert_eq!(
            WorkspaceLifecycleService::new(&f.service.store)
                .snapshot()?
                .revision,
            lifecycle
        );
        Ok(())
    });
}

#[test]
fn later_settlement_uses_original_project_after_real_navigation() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "inventory-navigation");
        let mut o = f.service.worker_artifacts().owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        for _ in 0..6 {
            o.advance()?;
        }
        assert_eq!(o.progress().phase, ArtifactPhase::Committed);
        let catalog = f.service.project_catalog(&f.session)?;
        let next = f._temp.path().join("other-project");
        fs::create_dir(&next).unwrap();
        let selected = f.service.open_project_fixture(
            &f.session,
            &crate::service::projects::OpenProjectRequest {
                command_id: "inventory-navigation-other".into(),
                expected_project_id: catalog.selected_project_id,
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation: crate::service::projects::ProjectOpenOperation::Register {
                    name: "Other".into(),
                    root_path: next.to_str().unwrap().into(),
                },
            },
        )?;
        assert_ne!(
            selected.project_id,
            o.journal.as_ref().unwrap().source.job.project_id
        );
        let r = finish(&mut o);
        let v = view(&f);
        owned(
            &v,
            InventoryRecordKind::Command,
            &command(r.record.artifact_id, 5),
        );
        assert!(r.lifecycle_settled);
        Ok(())
    });
}

fn rejected_manifest_source(
    expected_persistence: Option<&str>,
    change: impl FnOnce(&Fixture, &mut Journal),
) {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "inventory-bad-source");
        let mut owner = f.service.worker_artifacts().owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        for _ in 0..3 {
            owner.advance()?;
        }
        let mut p = manifest(&owner);
        change(&f, &mut p.journal);
        p.journal.artifact.as_mut().unwrap().source = p.journal.source.clone();
        let before = view(&f);
        let rejected = persist(&f, &p).unwrap_err();
        match expected_persistence {
            Some(expected) => {
                assert!(
                    matches!(&rejected, Error::Persistence(actual) if actual == expected),
                    "unexpected source error: {rejected:?}"
                );
            }
            None => assert!(
                matches!(rejected, Error::InvalidState(_)),
                "unexpected source error: {rejected:?}"
            ),
        }
        assert_eq!(view(&f), before);
        assert!(f
            .service
            .store
            .load_command_evidence(
                &journal_key(p.journal.artifact_id),
                &command(p.journal.artifact_id, 3)
            )
            .unwrap()
            .is_none());
        Ok(())
    });
}
#[test]
fn substituted_original_job_fields_cannot_seed_new_attribution() {
    rejected_manifest_source(
        Some("Workspace preparation record is inconsistent"),
        |_, j| {
            j.source.job.request.approved_plan_hash = "1".repeat(64);
        },
    );
}
#[test]
fn missing_original_observation_command_cannot_seed_new_attribution() {
    rejected_manifest_source(None, |_, j| {
        j.request["observation"]["command_id"] =
            Value::String("missing-original-observation".into());
        j.request_digest = digest(&j.request).unwrap();
    });
}
#[test]
fn unavailable_original_capture_publication_cannot_seed_new_attribution() {
    rejected_manifest_source(
        Some("Capture archive metadata or authenticated content is inconsistent"),
        |f, j| {
            let key = format!("workspace.capture.v1.{}", j.source.job.capture_id);
            let original = f.service.store.load_projection(&key).unwrap().unwrap();
            overwrite(
                f,
                &key,
                &original.value,
                "inventory-capture-revision-substitution",
            );
        },
    );
}
#[test]
fn fabricated_consumption_pin_cannot_seed_new_attribution() {
    rejected_manifest_source(None, |_, j| {
        j.source.consumption = Some(
            crate::managed_workspace::consumption::ArtifactConsumptionPin {
                job_id: j.source.job.job_id,
                workspace_id: j.source.job.workspace_id,
                revision: 5,
                command_id: "fabricated-consumption".into(),
                record_digest: "0".repeat(64),
            },
        );
    });
}
#[test]
fn shaped_different_project_source_cannot_own_original_workspace_rows() {
    rejected_manifest_source(None, |_, j| {
        let id = Uuid::new_v4();
        j.source.job.project_id = id;
        j.source.job.request.selection.expected_project_id = id;
        j.source.allocation.binding.project_id = id.to_string();
        j.source.observation.binding.allocation = j.source.allocation.clone();
    });
}
#[test]
fn changed_original_owner_nonce_cannot_continue_prior_attribution() {
    rejected_manifest_source(None, |_, j| {
        j.owner_nonce = Uuid::new_v4();
    });
}

#[test]
fn missing_prior_publication_head_source_rejects_new_head_inventory() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "inventory-head-first");
        let old = {
            let mut o = f.service.worker_artifacts().owner(
                &f.session,
                &c,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default(),
            )?;
            finish(&mut o)
        };
        let c = f.command(workspace, job, "inventory-head-next");
        let mut o = f.service.worker_artifacts().owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        for _ in 0..5 {
            o.advance()?;
        }
        let before = view(&f);
        let _missing = ProjectionOverride::set(journal_key(old.record.artifact_id), None);
        assert!(o.advance().is_err());
        assert_eq!(view(&f), before);
        assert!(f
            .service
            .store
            .load_command_evidence(&journal_key(artifact_id(&c)), &command(artifact_id(&c), 4))
            .unwrap()
            .is_none());
        Ok(())
    });
}

fn maximum(p: &mut PendingCommit) {
    let a = &mut p.journal.artifact.as_mut().unwrap().archive;
    a.limits = codeswitch_workspace::SnapshotLimits {
        max_files: 50_000,
        max_file_bytes: 32 * 1024 * 1024,
        max_total_bytes: 256 * 1024 * 1024,
    };
    a.raw_bytes = 256 * 1024 * 1024;
    a.encoded_bytes = 272 * 1024 * 1024 + 16;
    a.file_count = 50_000;
    a.chunks = (0..35)
        .map(|i| codeswitch_storage::BlobRef {
            hash: format!("{:064x}", i + 1),
            size: if i == 34 { 16 } else { 8 * 1024 * 1024 },
        })
        .collect();
    a.validate().unwrap();
    ledger::validate_for_test(&p.journal).unwrap();
}
#[test]
fn maximum_worker_metadata_has_36_references_and_fits_commit_and_both_readers() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "inventory-maximum-metadata");
        let mut o = f.service.worker_artifacts().owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        for _ in 0..3 {
            o.advance()?;
        }
        let mut p = manifest(&o);
        maximum(&mut p);
        // Expected metadata only. No256MiB data, blobs, publication or artifact
        // completion is fabricated by this adapter boundary test.
        assert_eq!(
            p.journal.artifact.as_ref().unwrap().archive.chunks.len(),
            35
        );
        persist(&f, &p)?;
        let v = view(&f);
        for b in &p.journal.artifact.as_ref().unwrap().archive.chunks {
            assert_eq!(refs(&v, &b.hash), 3);
            assert!(f.blobs.get(b).is_err());
        }
        let mut scan = f
            .service
            .store
            .begin_deletion_inventory(&v.project_id)
            .unwrap();
        let mut count = 0;
        loop {
            let page = scan.next_page(13).unwrap();
            count += page
                .resource_references
                .iter()
                .filter(|e| {
                    e.record_kind == InventoryRecordKind::Command
                        && e.record_id == command(p.journal.artifact_id, 3)
                })
                .count();
            if page.complete {
                break;
            }
        }
        assert_eq!(count, 36);
        assert!(f
            .service
            .worker_artifacts()
            .receipt(&f.session, &c)?
            .is_none());
        Ok(())
    });
}
#[test]
fn actual_equal_chunk_metadata_deduplicates_but_conflicting_sizes_reject() {
    let f = Fixture::new();
    f.prepared(|workspace, job| {
        let c = f.command(workspace, job, "inventory-reference-identity");
        let mut o = f.service.worker_artifacts().owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        for _ in 0..3 {
            o.advance()?;
        }
        let mut p = manifest(&o);
        maximum(&mut p);
        let archive = &mut p.journal.artifact.as_mut().unwrap().archive;
        archive.chunks[1].hash = archive.chunks[0].hash.clone();
        archive.chunks[34].hash = archive.chunks[0].hash.clone();
        let before = view(&f);
        assert!(persist(&f, &p).is_err());
        assert_eq!(view(&f), before);
        p.journal.artifact.as_mut().unwrap().archive.chunks[34].hash = format!("{:064x}", 35);
        persist(&f, &p)?;
        let mut scan = f
            .service
            .store
            .begin_deletion_inventory(&before.project_id)
            .unwrap();
        let mut count = 0;
        loop {
            let page = scan.next_page(13).unwrap();
            count += page
                .resource_references
                .iter()
                .filter(|e| {
                    e.record_kind == InventoryRecordKind::Command
                        && e.record_id == command(p.journal.artifact_id, 3)
                })
                .count();
            if page.complete {
                break;
            }
        }
        assert_eq!(count, 35);
        Ok(())
    });
}

#[test]
fn dependent_output_authenticates_consumption_and_settles_after_withdrawal() {
    use crate::artifact_dependencies::{
        DependencyScope, DependencyVersionCommand, DependencyVersionOperation,
    };
    use crate::project_checks::artifact_requests::ArtifactCheckPin;
    let f = Fixture::with_dependency(true);
    let mut producer = None;
    f.prepared(|workspace, job| {
        fs::write(
            workspace.root().join("app.txt"),
            b"actual dependency output\n",
        )
        .unwrap();
        let c = f.command(workspace, job, "inventory-producer");
        let mut o = f.service.worker_artifacts().owner(
            &f.session,
            &c,
            workspace,
            &f.blobs,
            &VolumeOperationOptions::default(),
        )?;
        producer = Some(finish(&mut o).record);
        Ok(())
    });
    let producer = producer.unwrap();
    let team = crate::plans::PlanRegistry::new(&f.service.store)
        .snapshot(f.requests[0].selection.expected_team_id)
        .unwrap()
        .unwrap();
    let scope = DependencyScope {
        selection: f.requests[0].selection.clone(),
        expected_project_revision: f
            .service
            .project_catalog(&f.session)
            .unwrap()
            .project_revision,
        expected_team_revision: team.revision,
        approved_plan_revision: f.requests[0].approved_plan_revision,
        approved_plan_hash: f.requests[0].approved_plan_hash.clone(),
        producer_assignment_id: f.requests[0].assignment_id,
        producer_assignment_generation: f.requests[0].assignment_generation,
        consumer_assignment_id: f.requests[1].assignment_id,
        consumer_assignment_generation: f.requests[1].assignment_generation,
    };
    let selected = f
        .service
        .artifact_dependencies()
        .change_user(
            &f.session,
            &DependencyVersionCommand {
                command_id: Uuid::new_v4(),
                scope: scope.clone(),
                expected_revision: 0,
                operation: DependencyVersionOperation::Select {
                    artifact: ArtifactCheckPin::from_record(&producer),
                },
            },
        )
        .unwrap();
    let job = f
        .service
        .assignment_workspaces()
        .create_with_dependency(
            &f.session,
            &f.requests[1],
            &f.root,
            &scope,
            &selected.record.selection,
        )
        .unwrap();
    let fake = f.fake(job.job_id);
    f.service
        .assignment_workspaces()
        .with_dependency_owner_backends(
            &f.session,
            job.job_id,
            &f.blobs,
            &VolumeOperationOptions::default(),
            (fake.clone(), fake.clone(), fake),
            Arc::new(()),
            |dependency| {
                for _ in 0..6 {
                    dependency.advance()?;
                    if dependency.execution().is_ok() {
                        break;
                    }
                }
                let workspace = dependency.execution()?;
                assert_eq!(
                    fs::read(workspace.root().join("app.txt")).unwrap(),
                    b"actual dependency output\n"
                );
                let c = f.command(&workspace, job.job_id, "inventory-dependent");
                let mut o = f.service.worker_artifacts().owner(
                    &f.session,
                    &c,
                    &workspace,
                    &f.blobs,
                    &VolumeOperationOptions::default(),
                )?;
                for _ in 0..3 {
                    o.advance()?;
                }
                let pending = manifest(&o);
                let before = view(&f);
                struct Missing;
                impl Drop for Missing {
                    fn drop(&mut self) {
                        crate::managed_workspace::consumption::hooks::MISSING_RECEIPT.set(None);
                    }
                }
                {
                    crate::managed_workspace::consumption::hooks::MISSING_RECEIPT
                        .set(Some((workspace.binding().workspace_id, 1)));
                    let _missing = Missing;
                    assert!(persist(&f, &pending).is_err());
                    assert_eq!(view(&f), before);
                }
                for _ in 0..4 {
                    if o.progress().phase == ArtifactPhase::Committed {
                        break;
                    }
                    o.advance()?;
                }
                assert_eq!(o.progress().phase, ArtifactPhase::Committed);
                f.service.artifact_dependencies().change_user(
                    &f.session,
                    &DependencyVersionCommand {
                        command_id: Uuid::new_v4(),
                        scope,
                        expected_revision: selected.record.revision,
                        operation: DependencyVersionOperation::Withdraw {
                            expected: selected.record.selection.clone(),
                        },
                    },
                )?;
                let b = finish(&mut o).record;
                assert_eq!(b.source.job.capture_id, producer.source.job.capture_id);
                assert_eq!(b.source.job.snapshot_id, producer.source.job.snapshot_id);
                assert!(b.source.consumption.is_some());
                assert_eq!(b.source.allocation.snapshot_id, producer.snapshot_id());
                let v = view(&f);
                owned(&v, InventoryRecordKind::Command, &command(b.artifact_id, 5));
                assert_eq!(
                    refs(&v, &b.source.observation.evidence.hash),
                    11 + observation_refs(&f, &b.source.observation)
                );
                assert!(
                    !f.service
                        .artifact_dependencies()
                        .status(&f.session, &selected.record.command.scope)?
                        .selected_input_current
                );
                assert!(!b.execution_available);
                Ok(())
            },
        )
        .unwrap();
}
