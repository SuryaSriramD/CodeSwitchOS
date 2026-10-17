//! Real SQLCipher/BlobStore ownership. No deletion or original-repository writes.
use super::*;
use codeswitch_orchestrator::service::projects::{OpenProjectRequest, ProjectOpenOperation};
use codeswitch_storage::{
    InventoryDisposition, InventoryRecordKind, InventoryResourceKind, NewEvent,
    ProjectDeletionInventory, ProjectionUpdate,
};
use serde_json::{json, Value};

const ACTIVE: &str = "desktop.active-project.v1";
const PENDING: &str = "workspace.capture-pending.v1";
fn store(f: &Fixture) -> Store {
    Store::open(&f.database, &KEY).unwrap()
}
fn inventory(f: &Fixture) -> ProjectDeletionInventory {
    store(f)
        .project_deletion_inventory(&f.project.to_string())
        .unwrap()
}
fn id(request: &CaptureRequest) -> Uuid {
    let bytes = Sha256::digest(
        format!(
            "CodeSwitchOS/capture/v1/{}/{}",
            request.expected_project_id, request.command_id
        )
        .as_bytes(),
    );
    Uuid::from_bytes(bytes[..16].try_into().unwrap())
}
fn journal(request: &CaptureRequest) -> String {
    format!("workspace.capture-intent.v1.{}", id(request))
}
fn phase(request: &CaptureRequest, phase: &str) -> String {
    format!("capture-journal:{}:{phase}", id(request))
}
fn owned(view: &ProjectDeletionInventory, kind: InventoryRecordKind, id: &str) {
    let row = view
        .records
        .iter()
        .find(|r| r.kind == kind && r.id == id)
        .unwrap();
    assert_eq!(row.disposition, InventoryDisposition::ProjectExclusive);
    assert_eq!(
        row.ownership.as_ref().unwrap().projects.as_slice(),
        std::slice::from_ref(&view.project_id)
    );
}
fn blobs(view: &ProjectDeletionInventory) -> Vec<String> {
    view.resources
        .iter()
        .filter(|r| r.resource.kind == InventoryResourceKind::Blob)
        .map(|r| r.resource.identity.clone())
        .collect()
}
fn overwrite_companion(s: &Store, key: &str, value: Value, command: &str) {
    let revision = s.load_projection(key).unwrap().unwrap().revision;
    s.commit_with_updates(
        command,
        0,
        command,
        &json!({"fixture":true}),
        &[],
        &[ProjectionUpdate {
            key: key.into(),
            expected_revision: revision,
            value,
        }],
        &[],
    )
    .unwrap();
}
fn advance_project(f: &Fixture) {
    simulation_command::execute(
        &f.service,
        &f.session,
        Command {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: f.service.snapshot().unwrap().revision,
            actor: Actor::User,
            operation: Operation::ProposeDemoPlan {
                objective: "Change the project through its original command service".into(),
                supervisor_provider: codeswitch_orchestrator::Provider::Codex,
                worker_providers: [codeswitch_orchestrator::Provider::Codex; 2],
            },
        },
    )
    .unwrap();
}

#[test]
fn intent_owns_original_project_rows_but_pending_index_is_application_owned() {
    let f = Fixture::new();
    let root_references = || {
        let storage = store(&f);
        let mut scan = storage
            .begin_deletion_inventory(&f.project.to_string())
            .unwrap();
        let mut references = std::collections::BTreeSet::new();
        loop {
            let page = scan.next_page(7).unwrap();
            for reference in page.resource_references {
                if reference.resource.kind == InventoryResourceKind::OriginalRepository {
                    assert!(references.insert((reference.record_kind, reference.record_id)));
                }
            }
            if page.complete {
                break;
            }
        }
        references
    };
    let mut expected_references = root_references();
    let request = f.request("owned-intent", 0);
    let _preparation = f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .unwrap();
    let view = inventory(&f);
    owned(&view, InventoryRecordKind::Projection, &journal(&request));
    owned(
        &view,
        InventoryRecordKind::Command,
        &phase(&request, "intent"),
    );
    let pending = view.records.iter().find(|r| r.id == PENDING).unwrap();
    assert_eq!(pending.disposition, InventoryDisposition::Application);
    assert!(pending.ownership.as_ref().unwrap().projects.is_empty());
    assert!(blobs(&view).is_empty());
    assert_eq!(view.resources.len(), 1);
    let root = &view.resources[0];
    assert_eq!(
        root.resource.kind,
        InventoryResourceKind::OriginalRepository
    );
    assert_eq!(root.resource.bytes, None);
    assert!(!root.resource.identity.contains(f.root.to_str().unwrap()));
    // Opening the project already owns its exact repository references.
    // This intent adds only its own original command and journal projection.
    assert!(expected_references.insert((InventoryRecordKind::Command, phase(&request, "intent"))));
    assert!(expected_references.insert((InventoryRecordKind::Projection, journal(&request))));
    assert_eq!(root_references(), expected_references);
    assert_eq!(root.reference_count, expected_references.len());
    assert!(!root.physical_state_verified && !view.confirmation_available);
    assert_eq!(
        fs::read(f.root.join("file.txt")).unwrap(),
        b"original baseline\n"
    );
}

#[test]
#[cfg(feature = "fixture-dispatch")]
fn staged_manifest_owns_expected_chunks_before_their_physical_publication() {
    let f = Fixture::new();
    fs::write(
        f.root.join("file.txt"),
        vec![0x93; CAPTURE_CHUNK_BYTES + 13],
    )
    .unwrap();
    let request = f.request("owned-stage", 0);
    let mut observed = false;
    let publication = f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .unwrap()
        .publish_observed(&f.blobs, |point| {
            if point != CapturePublicationBoundary::ManifestStaged {
                return;
            }
            observed = true;
            let s = store(&f);
            let saved = s.load_projection(&journal(&request)).unwrap().unwrap();
            let staged: CaptureRecord =
                serde_json::from_value(saved.value["phase"]["publication"]["capture"].clone())
                    .unwrap();
            assert_eq!(staged.chunks.len(), 2);
            let view = s
                .project_deletion_inventory(&f.project.to_string())
                .unwrap();
            for chunk in &staged.chunks {
                let resource = view
                    .resources
                    .iter()
                    .find(|r| r.resource.identity == chunk.hash)
                    .unwrap();
                assert_eq!(resource.resource.bytes, Some(chunk.size));
                assert_eq!(resource.reference_count, 2);
                assert!(!resource.physical_state_verified);
                assert!(!f.blob_root.join(format!("{}.blob", chunk.hash)).exists());
            }
            owned(
                &view,
                InventoryRecordKind::Command,
                &phase(&request, "stage"),
            );
            assert!(f
                .service
                .capture_archives()
                .selection(f.project)
                .unwrap()
                .is_none());
        })
        .unwrap();
    assert!(observed);
    assert_eq!(publication.record().chunks.len(), 2);
}

#[test]
fn final_commit_owns_exact_capture_selection_journal_event_and_original_commands() {
    let f = Fixture::new();
    let request = f.request("owned-final", 0);
    let receipt = f.commit(&request);
    let view = inventory(&f);
    for key in [
        format!("workspace.capture.v1.{}", receipt.capture.capture_id),
        format!("workspace.baseline-selection.v1.{}", f.project),
        journal(&request),
    ] {
        owned(&view, InventoryRecordKind::Projection, &key);
    }
    for command in [
        request.command_id.clone(),
        phase(&request, "intent"),
        phase(&request, "stage"),
    ] {
        owned(&view, InventoryRecordKind::Command, &command);
    }
    let proof = store(&f)
        .load_command_evidence(
            &format!("workspace.capture.v1.{}", id(&request)),
            &request.command_id,
        )
        .unwrap()
        .unwrap();
    owned(
        &view,
        InventoryRecordKind::Event,
        &proof.events[0].sequence.to_string(),
    );
    assert_eq!(
        proof.events[0].payload,
        json!({
            "captureId":receipt.capture.capture_id,"snapshotId":receipt.capture.snapshot_id,
            "captureDigest":receipt.capture.capture_digest,"selectionRevision":1,
            "fileCount":receipt.capture.file_count,"rawBytes":receipt.capture.raw_bytes,
        })
    );
    for chunk in &receipt.capture.chunks {
        let resource = view
            .resources
            .iter()
            .find(|r| r.resource.identity == chunk.hash)
            .unwrap();
        assert_eq!(resource.reference_count, 6); // Five final rows plus immutable staged receipt.
        assert_eq!(f.blobs.get(chunk).unwrap().len() as u64, chunk.size);
    }
    assert!(!view.domain_coverage_complete && !view.confirmation_available);
}

#[test]
fn fenced_publication_retains_stage_references_without_final_selection_or_receipt() {
    let f = Fixture::new();
    let request = f.request("owned-fenced", 0);
    let publication = f.publish(&request);
    let chunks = publication.record().chunks.clone();
    advance_project(&f);
    assert!(f
        .service
        .capture_archives()
        .commit(&f.session, &publication)
        .is_err());
    let view = inventory(&f);
    owned(
        &view,
        InventoryRecordKind::Command,
        &phase(&request, "interrupt"),
    );
    assert!(!view
        .records
        .iter()
        .any(|r| r.kind == InventoryRecordKind::Command && r.id == request.command_id));
    assert!(f
        .service
        .capture_archives()
        .selection(f.project)
        .unwrap()
        .is_none());
    for chunk in chunks {
        let resource = view
            .resources
            .iter()
            .find(|r| r.resource.identity == chunk.hash)
            .unwrap();
        assert_eq!(resource.reference_count, 3);
        assert!(f.blobs.get(&chunk).is_ok());
    }
}

#[test]
fn discarded_final_ack_reopens_exact_mapping_without_source_access_or_new_writes() {
    let f = Fixture::new();
    let request = f.request("owned-lost-ack", 0);
    let first = f.commit(&request);
    let Fixture {
        _directory,
        root,
        database,
        blob_root: _,
        blobs,
        service,
        session: _,
        project,
    } = f;
    fs::remove_dir_all(&root).unwrap();
    drop(service);
    let service = CoordinatorService::new(Store::open(&database, &KEY).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    let inventory = || {
        Store::open(&database, &KEY)
            .unwrap()
            .project_deletion_inventory(&project.to_string())
            .unwrap()
    };
    let before = inventory();
    let publication = service
        .capture_archives()
        .prepare(&session, &request)
        .unwrap()
        .publish(&blobs)
        .unwrap();
    let recovered = service
        .capture_archives()
        .commit(&session, &publication)
        .unwrap();
    assert!(recovered.duplicate);
    assert_eq!(recovered.capture, first.capture);
    assert_eq!(inventory(), before);
    assert_eq!(
        Store::open(&database, &KEY)
            .unwrap()
            .replay(&project.to_string(), 0, 1000)
            .unwrap()
            .iter()
            .filter(|e| e.kind == "baselineCaptured")
            .count(),
        1
    );
}

#[test]
fn supersession_and_repeated_archive_retain_exact_old_and_shared_chunk_references() {
    let f = Fixture::new();
    let first = f.commit(&f.request("owned-first", 0));
    let repeated = f.commit(&f.request("owned-repeat", 1));
    assert_eq!(first.capture.chunks, repeated.capture.chunks);
    let before = inventory(&f);
    for chunk in &first.capture.chunks {
        assert_eq!(
            before
                .resources
                .iter()
                .find(|r| r.resource.identity == chunk.hash)
                .unwrap()
                .reference_count,
            11
        );
    }
    fs::write(f.root.join("file.txt"), b"new exact baseline\n").unwrap();
    let third = f.commit(&f.request("owned-third", 2));
    assert_ne!(first.capture.chunks, third.capture.chunks);
    let after = inventory(&f);
    for chunk in &first.capture.chunks {
        assert_eq!(
            after
                .resources
                .iter()
                .find(|r| r.resource.identity == chunk.hash)
                .unwrap()
                .reference_count,
            10
        );
        assert!(f.blobs.get(chunk).is_ok());
    }
    assert_eq!(
        bytes(&first.capture.open(&f.blobs).unwrap(), "file.txt"),
        b"original baseline\n"
    );
}

#[test]
fn ordinary_project_revision_and_catalog_navigation_both_supply_authenticated_source() {
    let f = Fixture::new();
    advance_project(&f);
    f.commit(&f.request("after-coordinator", 0));
    let directory = f._directory.path().join("other");
    git2::Repository::init(&directory).unwrap();
    let catalog = f.service.project_catalog(&f.session).unwrap();
    let opened = f
        .service
        .open_project_fixture(
            &f.session,
            &OpenProjectRequest {
                command_id: "catalog-other".into(),
                expected_project_id: Some(f.project),
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation: ProjectOpenOperation::Register {
                    name: "Other source".into(),
                    root_path: directory.to_str().unwrap().into(),
                },
            },
        )
        .unwrap();
    let selected = f
        .service
        .open_project_fixture(
            &f.session,
            &OpenProjectRequest {
                command_id: "catalog-return".into(),
                expected_project_id: Some(opened.project_id),
                expected_project_revision: opened.project_revision,
                expected_catalog_revision: opened.catalog_revision,
                operation: ProjectOpenOperation::Select {
                    project_id: f.project,
                },
            },
        )
        .unwrap();
    assert_eq!(selected.project_id, f.project);
    f.commit(&f.request("after-navigation", 1));
}

#[test]
fn shaped_current_project_without_original_domain_events_cannot_acquire_ownership() {
    let f = Fixture::new();
    let s = store(&f);
    let mut current = s.load_projection(ACTIVE).unwrap().unwrap();
    current.value["snapshot"]["revision"] = json!(current.revision + 1);
    s.commit(
        ACTIVE,
        current.revision,
        "fixture-shaped-project",
        &current.value,
        &[],
    )
    .unwrap();
    let before = inventory(&f);
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &f.request("reject-shaped", 0))
        .is_err());
    assert_eq!(before, inventory(&f));
}

#[test]
fn modified_intent_head_is_not_used_to_attribute_a_new_stage_or_interruption() {
    let f = Fixture::new();
    let request = f.request("intent-substitution", 0);
    let preparation = f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .unwrap();
    let s = store(&f);
    let mut head = s
        .load_projection(&journal(&request))
        .unwrap()
        .unwrap()
        .value;
    head["revision"] = json!(2);
    head["phase"] = json!({"state":"interrupted","publication":null});
    overwrite_companion(&s, &journal(&request), head, "fixture-intent-substitution");
    let before = inventory(&f);
    assert!(preparation.publish(&f.blobs).is_err());
    assert_eq!(before, inventory(&f));
    assert!(blobs(&before).is_empty());
}

#[test]
fn modified_staged_head_cannot_publish_or_reclassify_its_copied_archive() {
    let f = Fixture::new();
    let request = f.request("stage-substitution", 0);
    let publication = f.publish(&request);
    let s = store(&f);
    let mut head = s
        .load_projection(&journal(&request))
        .unwrap()
        .unwrap()
        .value;
    head["revision"] = json!(3);
    head["phase"]["state"] = json!("interrupted");
    overwrite_companion(&s, &journal(&request), head, "fixture-stage-substitution");
    let before = inventory(&f);
    assert!(f
        .service
        .capture_archives()
        .commit(&f.session, &publication)
        .is_err());
    assert_eq!(before, inventory(&f));
    assert!(f
        .service
        .capture_archives()
        .selection(f.project)
        .unwrap()
        .is_none());
}

#[test]
fn substituted_selected_publication_rejects_new_intent_even_at_matching_selection_revision() {
    let f = Fixture::new();
    let receipt = f.commit(&f.request("selected-source", 0));
    let s = store(&f);
    let key = format!("workspace.capture.v1.{}", receipt.capture.capture_id);
    let value = s.load_projection(&key).unwrap().unwrap().value;
    // A copied immutable-looking payload in a newer mutable row is not its original receipt.
    overwrite_companion(&s, &key, value, "fixture-publication-substitution");
    let before = inventory(&f);
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &f.request("reject-selection", 1))
        .is_err());
    assert_eq!(before, inventory(&f));
}

// Build an actual pre-inventory archive/receipt using the prior public Store API.
// No ownership rows are removed or inferred from its namespace after the fact.
fn legacy(f: &Fixture, request: &CaptureRequest) -> Value {
    let snapshot = capture(&f.root, &request.selected_paths, request.limits).unwrap();
    let mut archive = Vec::new();
    snapshot.write_archive(&mut archive).unwrap();
    let record = CaptureRecord {
        revision: 1,
        capture_id: id(request),
        project_id: f.project,
        source_root: snapshot.source_root().into(),
        source_head: snapshot.source_head().map(str::to_owned),
        selected_paths: snapshot.selected_paths().to_vec(),
        snapshot_id: snapshot.id().into(),
        capture_digest: snapshot.capture_digest().unwrap(),
        archive_digest: format!("{:x}", Sha256::digest(&archive)),
        encoded_bytes: archive.len() as u64,
        raw_bytes: snapshot.total_bytes(),
        file_count: snapshot.file_count(),
        limits: snapshot.limits(),
        chunks: archive
            .chunks(CAPTURE_CHUNK_BYTES)
            .map(|chunk| f.blobs.put(chunk).unwrap())
            .collect(),
        format_version: codeswitch_workspace::SNAPSHOT_ARCHIVE_VERSION,
    };
    let selection = BaselineSelection {
        revision: request.expected_selection_revision + 1,
        project_id: f.project,
        capture_id: record.capture_id,
        snapshot_id: record.snapshot_id.clone(),
        capture_digest: record.capture_digest.clone(),
    };
    json!({"capture":record,"selection":selection,"requestDigest":format!("{:x}",Sha256::digest(serde_json::to_vec(request).unwrap()))})
}
fn legacy_publication(f: &Fixture, request: &CaptureRequest) {
    let saved = legacy(f, request);
    let c = &saved["capture"];
    store(f).commit_with_updates(&format!("workspace.capture.v1.{}",id(request)),0,&request.command_id,&saved,
        &[NewEvent::new(f.project.to_string(),"baselineCaptured",json!({
            "captureId":c["captureId"],"snapshotId":c["snapshotId"],"captureDigest":c["captureDigest"],
            "selectionRevision":saved["selection"]["revision"],"fileCount":c["fileCount"],"rawBytes":c["rawBytes"]
        }))],&[ProjectionUpdate { key:format!("workspace.baseline-selection.v1.{}",f.project),expected_revision:0,value:saved["selection"].clone() }],&[]).unwrap();
}

#[test]
fn exact_legacy_publication_retry_remains_unmapped_and_does_not_reselect_or_reread() {
    let f = Fixture::new();
    let request = f.request("legacy-receipt", 0);
    legacy_publication(&f, &request);
    let before = inventory(&f);
    assert!(blobs(&before).is_empty());
    let s = store(&f);
    let original = s
        .load_command_evidence(
            &format!("workspace.capture.v1.{}", id(&request)),
            &request.command_id,
        )
        .unwrap()
        .unwrap();
    assert_eq!(original.events.len(), 1);
    let mut legacy_rows = vec![
        (InventoryRecordKind::Command, request.command_id.clone()),
        (
            InventoryRecordKind::Projection,
            format!("workspace.capture.v1.{}", id(&request)),
        ),
        (
            InventoryRecordKind::Projection,
            format!("workspace.baseline-selection.v1.{}", f.project),
        ),
    ];
    legacy_rows.extend(
        original
            .events
            .iter()
            .map(|e| (InventoryRecordKind::Event, e.sequence.to_string())),
    );
    for (kind, id) in legacy_rows {
        let row = before
            .records
            .iter()
            .find(|r| r.kind == kind && r.id == id)
            .unwrap();
        assert_eq!(row.disposition, InventoryDisposition::Unmapped);
        assert!(row.ownership.is_none());
    }
    // The old public API still has no original project inventory. Schema 9's
    // independently generated protected receipts/private footprints are owned.
    let suffix = format!("{:x}", Sha256::digest(request.command_id.as_bytes()));
    for (kind, id) in [
        (
            InventoryRecordKind::Command,
            format!("execution-continuity:receipt:v1:{suffix}"),
        ),
        (
            InventoryRecordKind::Projection,
            "execution.continuity.head.v1".into(),
        ),
        (
            InventoryRecordKind::Command,
            format!("execution-continuity:footprint:v1:{suffix}"),
        ),
        (
            InventoryRecordKind::Projection,
            format!("execution.continuity.footprint.v1.{suffix}"),
        ),
    ] {
        let row = before
            .records
            .iter()
            .find(|r| r.kind == kind && r.id == id)
            .unwrap();
        assert_eq!(row.disposition, InventoryDisposition::Application);
        assert_eq!(
            row.ownership.as_ref(),
            Some(&codeswitch_storage::InventoryOwnership {
                application: true,
                projects: vec![],
            })
        );
    }
    fs::remove_dir_all(&f.root).unwrap();
    let publication = f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .unwrap()
        .publish(&f.blobs)
        .unwrap();
    assert!(
        f.service
            .capture_archives()
            .commit(&f.session, &publication)
            .unwrap()
            .duplicate
    );
    assert_eq!(before, inventory(&f));
    let mut changed = request;
    changed.selected_paths.clear();
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &changed)
        .is_err());
    assert_eq!(before, inventory(&f));
}

#[test]
fn new_capture_after_legacy_selection_maps_only_new_records() {
    let f = Fixture::new();
    let old = f.request("legacy-before-new", 0);
    legacy_publication(&f, &old);
    f.commit(&f.request("new-after-legacy", 1));
    let view = inventory(&f);
    let command = view
        .records
        .iter()
        .find(|r| r.kind == InventoryRecordKind::Command && r.id == old.command_id)
        .unwrap();
    assert_eq!(command.disposition, InventoryDisposition::Unmapped);
    owned(&view, InventoryRecordKind::Command, "new-after-legacy");
    assert!(!view.sql_mapping_complete);
}

fn legacy_intent(f: &Fixture, request: &CaptureRequest, staged: bool) {
    let s = store(f);
    let project = f.service.snapshot().unwrap();
    let mut value = json!({
        "revision":1,"captureId":id(request),"request":request,
        "requestDigest":format!("{:x}",Sha256::digest(serde_json::to_vec(request).unwrap())),
        "project":project.project.unwrap(),"projectGuard":{"key":ACTIVE,"expected_revision":project.revision},
        "phase":{"state":"preparing"},
    });
    s.commit_with_updates(
        &journal(request),
        0,
        &phase(request, "intent"),
        &value,
        &[],
        &[ProjectionUpdate {
            key: PENDING.into(),
            expected_revision: 0,
            value: json!({"revision":1,"captures":[id(request)]}),
        }],
        &[],
    )
    .unwrap();
    if staged {
        value["revision"] = json!(2);
        value["phase"] = json!({"state":"publishing","publication":legacy(f,request)});
        s.commit(&journal(request), 1, &phase(request, "stage"), &value, &[])
            .unwrap();
    }
}

#[test]
fn legacy_staged_archive_is_retained_but_missing_original_lifecycle_refuses_publication() {
    let f = Fixture::new();
    let request = f.request("legacy-stage", 0);
    legacy_intent(&f, &request, true);
    let s = store(&f);
    let original_intent = s
        .load_command_projection(&journal(&request), &phase(&request, "intent"))
        .unwrap();
    let original_stage = s
        .load_command_projection(&journal(&request), &phase(&request, "stage"))
        .unwrap();
    let staged: CaptureRecord = serde_json::from_value(
        original_stage.as_ref().unwrap()["phase"]["publication"]["capture"].clone(),
    )
    .unwrap();
    let physical: Vec<_> = staged
        .chunks
        .iter()
        .enumerate()
        .map(|(i, _)| fs::read(f.blob_path(&staged, i)).unwrap())
        .collect();
    fs::remove_dir_all(&f.root).unwrap();
    let result = f.service.capture_archives().prepare(&f.session, &request);
    assert!(
        matches!(result, Err(codeswitch_orchestrator::Error::InvalidState(ref message)) if message.contains("no original lifecycle evidence"))
    );
    assert!(f
        .service
        .capture_archives()
        .recover_receipt(&f.session, &request)
        .unwrap()
        .is_none());
    assert!(f
        .service
        .capture_archives()
        .selection(f.project)
        .unwrap()
        .is_none());
    assert!(f
        .service
        .capture_archives()
        .record(id(&request))
        .unwrap()
        .is_none());
    assert!(f
        .service
        .capture_archives()
        .pending_requests(&f.session)
        .unwrap()
        .is_empty());
    let view = inventory(&f);
    for name in [phase(&request, "intent"), phase(&request, "stage")] {
        let row = view
            .records
            .iter()
            .find(|r| r.kind == InventoryRecordKind::Command && r.id == name)
            .unwrap();
        assert_eq!(row.disposition, InventoryDisposition::Unmapped);
        assert!(row.ownership.is_none());
    }
    owned(
        &view,
        InventoryRecordKind::Command,
        &phase(&request, "interrupt"),
    );
    assert_eq!(
        s.load_command_projection(&journal(&request), &phase(&request, "intent"))
            .unwrap(),
        original_intent
    );
    assert_eq!(
        s.load_command_projection(&journal(&request), &phase(&request, "stage"))
            .unwrap(),
        original_stage
    );
    let interrupted = s
        .load_projection(&journal(&request))
        .unwrap()
        .unwrap()
        .value;
    assert_eq!(interrupted["phase"]["state"], "interrupted");
    assert!(interrupted.get("lifecycle").is_none());
    assert_eq!(
        interrupted["phase"]["publication"],
        original_stage.as_ref().unwrap()["phase"]["publication"]
    );
    for (i, chunk) in staged.chunks.iter().enumerate() {
        let resource = view
            .resources
            .iter()
            .find(|r| r.resource.identity == chunk.hash)
            .unwrap();
        assert_eq!(resource.reference_count, 2);
        assert!(!resource.physical_state_verified);
        assert_eq!(fs::read(f.blob_path(&staged, i)).unwrap(), physical[i]);
    }
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .is_err());
    assert_eq!(view, inventory(&f));
}

#[test]
fn legacy_incomplete_intent_maps_only_new_interruption_and_never_recaptures() {
    let f = Fixture::new();
    let request = f.request("legacy-incomplete", 0);
    legacy_intent(&f, &request, false);
    let before_bytes = fs::read(f.root.join("file.txt")).unwrap();
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .is_err());
    let view = inventory(&f);
    owned(
        &view,
        InventoryRecordKind::Command,
        &phase(&request, "interrupt"),
    );
    assert_eq!(
        view.records
            .iter()
            .find(|r| r.kind == InventoryRecordKind::Command && r.id == phase(&request, "intent"))
            .unwrap()
            .disposition,
        InventoryDisposition::Unmapped
    );
    assert!(blobs(&view).is_empty());
    let before = inventory(&f);
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .is_err());
    assert_eq!(before, inventory(&f));
    assert_eq!(fs::read(f.root.join("file.txt")).unwrap(), before_bytes);
}

#[test]
fn missing_legacy_staged_blob_retains_references_in_new_interruption_without_backfill() {
    let f = Fixture::new();
    let request = f.request("legacy-missing-chunk", 0);
    legacy_intent(&f, &request, true);
    let s = store(&f);
    let saved = s
        .load_projection(&journal(&request))
        .unwrap()
        .unwrap()
        .value;
    let capture: CaptureRecord =
        serde_json::from_value(saved["phase"]["publication"]["capture"].clone()).unwrap();
    fs::remove_file(f.blob_path(&capture, 0)).unwrap();
    let original_stage = s
        .load_command_projection(&journal(&request), &phase(&request, "stage"))
        .unwrap();
    let result = f.service.capture_archives().prepare(&f.session, &request);
    assert!(
        matches!(result, Err(codeswitch_orchestrator::Error::InvalidState(ref message)) if message.contains("no original lifecycle evidence"))
    );
    assert!(!f.blob_path(&capture, 0).exists());
    assert!(f
        .service
        .capture_archives()
        .recover_receipt(&f.session, &request)
        .unwrap()
        .is_none());
    assert!(f
        .service
        .capture_archives()
        .selection(f.project)
        .unwrap()
        .is_none());
    assert_eq!(
        s.load_command_projection(&journal(&request), &phase(&request, "stage"))
            .unwrap(),
        original_stage
    );
    let view = inventory(&f);
    owned(
        &view,
        InventoryRecordKind::Command,
        &phase(&request, "interrupt"),
    );
    let chunk = view
        .resources
        .iter()
        .find(|r| r.resource.identity == capture.chunks[0].hash)
        .unwrap();
    assert_eq!(chunk.reference_count, 2);
    assert!(!chunk.physical_state_verified);
    assert!(view
        .records
        .iter()
        .filter(|r| r.kind == InventoryRecordKind::Command
            && [phase(&request, "intent"), phase(&request, "stage")].contains(&r.id))
        .all(|r| r.ownership.is_none()));
    let before = inventory(&f);
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .is_err());
    assert_eq!(before, inventory(&f));
}

#[test]
fn fabricated_pending_head_without_original_intent_receipt_cannot_be_new_owned_progress() {
    let f = Fixture::new();
    let request = f.request("fabricated-intent", 0);
    let state = f.service.snapshot().unwrap();
    store(&f).commit_with_updates(&journal(&request),0,"fixture-shaped-journal",&json!({
        "revision":1,"captureId":id(&request),"request":request,
        "requestDigest":format!("{:x}",Sha256::digest(serde_json::to_vec(&request).unwrap())),
        "project":state.project.unwrap(),"projectGuard":{"key":ACTIVE,"expected_revision":state.revision},
        "phase":{"state":"preparing"},
    }),&[],&[ProjectionUpdate {key:PENDING.into(),expected_revision:0,value:json!({"revision":1,"captures":[id(&request)]})}],&[]).unwrap();
    let before = inventory(&f);
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &request)
        .is_err());
    assert_eq!(before, inventory(&f));
    assert!(blobs(&before).is_empty());
}

#[test]
fn selected_capture_with_no_original_publication_event_cannot_seed_new_owned_intent() {
    let f = Fixture::new();
    let old = f.request("legacy-shaped-publication", 0);
    let saved = legacy(&f, &old);
    store(&f)
        .commit_with_updates(
            &format!("workspace.capture.v1.{}", id(&old)),
            0,
            &old.command_id,
            &saved,
            &[],
            &[ProjectionUpdate {
                key: format!("workspace.baseline-selection.v1.{}", f.project),
                expected_revision: 0,
                value: saved["selection"].clone(),
            }],
            &[],
        )
        .unwrap();
    // It has a correctly shaped capture, selection, revision and original primary
    // response, but no domain publication event. Shape is insufficient for new ownership.
    assert!(f
        .service
        .capture_archives()
        .selection(f.project)
        .unwrap()
        .is_some());
    let before = inventory(&f);
    assert!(f
        .service
        .capture_archives()
        .prepare(&f.session, &f.request("needs-original-event", 1))
        .is_err());
    assert_eq!(before, inventory(&f));
    // The old command's exact retry remains its existing, unmapped history behavior.
    let publication = f
        .service
        .capture_archives()
        .prepare(&f.session, &old)
        .unwrap()
        .publish(&f.blobs)
        .unwrap();
    assert!(
        f.service
            .capture_archives()
            .commit(&f.session, &publication)
            .unwrap()
            .duplicate
    );
    assert_eq!(before, inventory(&f));
}

#[test]
fn unbound_legacy_negative_recovery_preserves_deletion_and_refuses_unknown_lifecycle() {
    for state in ["deleting", "deleted", "damaged"] {
        let f = Fixture::new();
        let request = f.request("legacy-negative-lifecycle", 0);
        legacy_intent(&f, &request, true);
        let s = store(&f);
        let key = codeswitch_orchestrator::project_lifecycle::project_lifecycle_key(f.project);
        let value =
            json!({"schema_version":1,"project_id":f.project,"generation":1,"state":"deleted"});
        let mut value = value;
        if state == "deleting" {
            value["state"] = json!("deleting");
        }
        s.commit_with_inventory(
            &key,
            0,
            "original-lifecycle",
            &value,
            &[],
            &[],
            &[],
            &codeswitch_storage::CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
        let original = s
            .load_command_projection(&journal(&request), &phase(&request, "stage"))
            .unwrap();
        let before_source = fs::read(f.root.join("file.txt")).unwrap();
        if state == "damaged" {
            let raw = rusqlite::Connection::open(&f.database).unwrap();
            raw.pragma_update(None, "key", format!("x'{}'", "49".repeat(32)))
                .unwrap();
            raw.pragma_update(None, "foreign_keys", false).unwrap();
            assert_eq!(
                raw.execute("DELETE FROM projections WHERE projection_key=?1", [&key])
                    .unwrap(),
                1
            );
        }
        let before = inventory(&f);
        assert!(f
            .service
            .capture_archives()
            .prepare(&f.session, &request)
            .is_err());
        assert_eq!(
            s.load_command_projection(&journal(&request), &phase(&request, "stage"))
                .unwrap(),
            original
        );
        assert!(f
            .service
            .capture_archives()
            .selection(f.project)
            .unwrap()
            .is_none());
        assert!(f
            .service
            .capture_archives()
            .recover_receipt(&f.session, &request)
            .unwrap()
            .is_none());
        assert_eq!(fs::read(f.root.join("file.txt")).unwrap(), before_source);
        if state == "damaged" {
            assert_eq!(inventory(&f), before);
            assert_eq!(
                s.load_projection(&journal(&request))
                    .unwrap()
                    .unwrap()
                    .value["phase"]["state"],
                "publishing"
            );
            assert!(s
                .load_command_projection(&journal(&request), &phase(&request, "interrupt"))
                .unwrap()
                .is_none());
        } else {
            let view = inventory(&f);
            owned(
                &view,
                InventoryRecordKind::Command,
                &phase(&request, "interrupt"),
            );
            assert_eq!(s.load_projection(&key).unwrap().unwrap().value, value);
            let interrupted = s
                .load_projection(&journal(&request))
                .unwrap()
                .unwrap()
                .value;
            assert_eq!(interrupted["phase"]["state"], "interrupted");
            assert!(interrupted.get("lifecycle").is_none());
            assert_eq!(
                interrupted["phase"]["publication"],
                original.as_ref().unwrap()["phase"]["publication"]
            );
            assert!(f
                .service
                .capture_archives()
                .pending_requests(&f.session)
                .unwrap()
                .is_empty());
            assert!(f
                .service
                .capture_archives()
                .prepare(&f.session, &request)
                .is_err());
            assert_eq!(inventory(&f), view);
        }
    }
}
