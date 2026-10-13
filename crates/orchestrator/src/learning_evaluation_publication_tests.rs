use super::super::publication::hooks;
use super::*;
use codeswitch_storage::{
    CommitInventory, InventoryAttribution, InventoryDisposition, InventoryRecordKind,
    InventoryResource,
};

fn receipt(f: &Fixture, grant: &EvaluationRunGrant) -> Result<LearningEvaluationView> {
    f.service.record_evaluation_provider_evidence(
        &f.session,
        &f.blobs,
        grant,
        EvaluationProviderEvidence {
            runtime: Some("fixture-runtime".into()),
            model: Some("fixture-model".into()),
            output: "Observed synthetic completion".into(),
        },
    )
}
fn inspect(f: &Fixture, id: Uuid) -> Option<LearningOutputInspection> {
    f.service
        .inspect_learning_output_publication(
            &f.session,
            &f.blobs,
            f.project,
            id,
            EvaluationArm::Baseline,
        )
        .unwrap()
}
fn record_key(f: &Fixture, id: Uuid, published: bool) -> String {
    format!(
        "learning.output.{}.v1.{}.{}.0",
        if published { "published" } else { "expected" },
        f.project,
        id
    )
}
#[test]
fn publication_crash_boundaries_retain_truthful_bytes_and_never_recapture_pending_work() {
    for point in [
        "beforeStage",
        "afterStage",
        "afterBlob",
        "afterPublication",
        "beforeLedger",
        "afterLedger",
    ] {
        let f = Fixture::new();
        let view = f.prepare();
        let (grant, _) = f.complete_without_publication(&view, EvaluationArm::Baseline);
        let blobs_before = std::fs::read_dir(f.dir.path().join("blobs"))
            .unwrap()
            .count();
        hooks::FAIL_AT.set(Some(point));
        let error = receipt(&f, &grant)
            .err()
            .unwrap_or_else(|| panic!("{point} did not interrupt"));
        assert!(
            error
                .to_string()
                .contains("Synthetic publication interruption"),
            "{point}: {error}"
        );
        let before_core = f
            .service
            .store
            .load_projection(crate::execution::KEY)
            .unwrap();
        let before_ledger = f.service.store.load_projection(&key(f.project)).unwrap();
        let observed = inspect(&f, view.id);
        if point == "beforeStage" {
            assert_eq!(
                std::fs::read_dir(f.dir.path().join("blobs"))
                    .unwrap()
                    .count(),
                blobs_before
            );
            assert!(observed.is_none());
            assert!(f
                .service
                .store
                .load_projection(&record_key(&f, view.id, false))
                .unwrap()
                .is_none());
            continue;
        }
        let observed = observed.unwrap();
        assert!(
            observed.historical_data_only && observed.non_atomic && !observed.execution_available
        );
        assert_eq!(
            observed.bytes,
            if point == "afterStage" {
                LearningOutputBytes::Missing
            } else {
                LearningOutputBytes::Intact
            },
            "{point}"
        );
        assert_eq!(
            observed.state,
            match point {
                "afterStage" | "afterBlob" => LearningOutputPublicationState::Expected,
                "afterPublication" | "beforeLedger" =>
                    LearningOutputPublicationState::PublishedButUnlinked,
                "afterLedger" => LearningOutputPublicationState::Linked,
                _ => unreachable!(),
            },
            "{point}"
        );
        let before_bytes = serde_json::to_value(&observed).unwrap();
        let repeated = receipt(&f, &grant);
        assert_eq!(repeated.is_ok(), point == "afterLedger", "{point}");
        assert_eq!(
            f.service
                .store
                .load_projection(crate::execution::KEY)
                .unwrap(),
            before_core,
            "retry must not reserve/capture: {point}"
        );
        assert_eq!(
            f.service.store.load_projection(&key(f.project)).unwrap(),
            before_ledger,
            "retry must not link/save: {point}"
        );
        assert_eq!(
            serde_json::to_value(inspect(&f, view.id).unwrap()).unwrap(),
            before_bytes
        );
    }
}
#[test]
fn fresh_output_and_ledger_records_are_attributed_and_shared_resources_stay_conservative() {
    let f = Fixture::new();
    let view = f.prepare();
    let metadata = f
        .service
        .learning()
        .inspect(&f.session, &f.candidate, &f.blobs)
        .unwrap()
        .receipt
        .metadata;
    let before = f
        .service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    let previous_metadata_refs = before
        .resources
        .iter()
        .find(|r| r.resource.identity == metadata.hash)
        .unwrap()
        .reference_count;
    f.complete(&view, EvaluationArm::Baseline, Some("fixture-model"));
    let observed = inspect(&f, view.id).unwrap();
    assert_eq!(observed.state, LearningOutputPublicationState::Linked);
    // Current producers attribute all fresh fixture records. Keep an actual
    // unowned legacy record to exercise the existing conservative omission
    // assertion, without removing ownership from any current publication.
    f.service
        .store
        .commit(
            "fixture.legacy-unowned-evaluation-metadata",
            0,
            "fixture-legacy-unowned-evaluation-metadata",
            &serde_json::json!({"legacy":true}),
            &[],
        )
        .unwrap();
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    let resource = inventory
        .resources
        .iter()
        .find(|r| r.resource.identity == observed.expected.output.hash)
        .unwrap();
    assert_eq!(resource.reference_count, 8);
    let metadata_pins = inventory
        .resources
        .iter()
        .find(|r| r.resource.identity == metadata.hash)
        .unwrap();
    assert_eq!(
        metadata_pins.reference_count,
        previous_metadata_refs + 5,
        "expected projection/command/event and two fresh ledger originals retain candidate metadata"
    );
    assert_eq!(resource.referenced_by_projects, vec![f.project.to_string()]);
    assert!(!resource.physical_state_verified);
    // Indexed references are authenticated; unknown legacy records keep the
    // overall SQL/domain inventory incomplete. Neither fact grants cleanup.
    assert!(resource.ownership_coverage_complete);
    assert!(!inventory.sql_mapping_complete && !inventory.domain_coverage_complete);
    assert!(inventory.unmapped_records > 0 && !inventory.confirmation_available);
    for published in [false, true] {
        let k = record_key(&f, view.id, published);
        for (kind, id) in [
            (InventoryRecordKind::Projection, k.clone()),
            (InventoryRecordKind::Command, format!("commit:{k}")),
        ] {
            assert!(inventory.records.iter().any(|r| r.kind == kind
                && r.id == id
                && r.disposition == InventoryDisposition::ProjectExclusive));
        }
    }
    assert!(inventory
        .records
        .iter()
        .any(|r| r.kind == InventoryRecordKind::Projection
            && r.id == key(f.project)
            && r.disposition == InventoryDisposition::ProjectExclusive));
    // A distinct native domain's existing resource reference must keep this blob
    // shared. This is an inventory-consumer fixture, not a second evaluation.
    let other = Uuid::new_v4();
    let mut attr = InventoryAttribution::project(other.to_string());
    attr.resources
        .push(InventoryResource::blob(&observed.expected.output));
    let inv = CommitInventory {
        primary: attr.clone(),
        command: attr,
        companions: Default::default(),
        events: vec![],
    };
    f.service
        .store
        .commit_with_inventory(
            "fixture.other-output-consumer",
            0,
            "other-output-consumer",
            &serde_json::json!({"blob":observed.expected.output}),
            &[],
            &[],
            &[],
            &inv,
        )
        .unwrap();
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    let shared = inventory
        .resources
        .iter()
        .find(|r| r.resource.identity == observed.expected.output.hash)
        .unwrap();
    assert!(shared.shared);
    assert_eq!(shared.reference_count, 10);
    assert!(shared.referenced_by_projects.contains(&other.to_string()));
    assert!(shared.ownership_coverage_complete && !shared.physical_state_verified);
    assert!(!inventory.sql_mapping_complete && !inventory.confirmation_available);
}
#[test]
fn changed_grant_identity_cannot_publish_or_claim_output_bytes() {
    for change in 0..9 {
        let f = Fixture::new();
        let view = f.prepare();
        let (mut grant, _) = f.complete_without_publication(&view, EvaluationArm::Baseline);
        match change {
            0 => grant.command_id = Uuid::new_v4(),
            1 => grant.candidate.candidate_digest = "0".repeat(64),
            2 => grant.review_digest = "0".repeat(64),
            3 => grant.core_generation += 1,
            4 => grant.objective = "substituted objective".into(),
            5 => grant.run_id = Uuid::new_v4(),
            6 => grant.arm = EvaluationArm::Candidate,
            7 => grant.project_id = Uuid::new_v4(),
            8 => grant.provider = Provider::Claude,
            _ => unreachable!(),
        }
        let core = f
            .service
            .store
            .load_projection(crate::execution::KEY)
            .unwrap();
        assert!(receipt(&f, &grant).is_err(), "change {change}");
        assert!(inspect(&f, view.id).is_none());
        assert_eq!(
            f.service
                .store
                .load_projection(crate::execution::KEY)
                .unwrap(),
            core
        );
    }
}
#[test]
fn published_bytes_missing_or_changed_are_observations_not_recovery_authority() {
    for corrupt in [false, true] {
        let f = Fixture::new();
        let view = f.prepare();
        f.complete(&view, EvaluationArm::Baseline, Some("fixture-model"));
        let first = inspect(&f, view.id).unwrap();
        let path = f
            .dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", first.expected.output.hash));
        if corrupt {
            std::fs::write(path, b"corrupt encrypted fixture").unwrap();
        } else {
            std::fs::remove_file(path).unwrap();
        }
        let before = f.service.store.load_projection(&key(f.project)).unwrap();
        let observed = inspect(&f, view.id).unwrap();
        assert_eq!(observed.state, LearningOutputPublicationState::Linked);
        assert_eq!(
            observed.bytes,
            if corrupt {
                LearningOutputBytes::Unverifiable
            } else {
                LearningOutputBytes::Missing
            }
        );
        assert!(!observed.execution_available);
        assert_eq!(
            f.service.store.load_projection(&key(f.project)).unwrap(),
            before
        );
    }
}
#[test]
fn immutable_record_overwrite_and_foreign_ledger_output_are_refused() {
    for kind in 0..3 {
        let f = Fixture::new();
        let view = f.prepare();
        f.complete(&view, EvaluationArm::Baseline, Some("fixture-model"));
        match kind {
            0 | 1 => {
                let k = record_key(&f, view.id, kind == 1);
                let mut saved = f.service.store.load_projection(&k).unwrap().unwrap();
                saved.value["output"]["hash"] = serde_json::json!("f".repeat(64));
                f.service
                    .store
                    .commit(&k, 1, &Uuid::new_v4().to_string(), &saved.value, &[])
                    .unwrap();
            }
            _ => {
                let mut ledger = load(&f.service, &f.session, f.project).unwrap();
                record_mut(&mut ledger, view.id).unwrap().outputs[0] =
                    Some(f.blobs.put(b"foreign fixture bytes").unwrap());
                save(&f.service, &f.session, f.project, &mut ledger).unwrap();
            }
        }
        assert!(
            f.service
                .inspect_learning_output_publication(
                    &f.session,
                    &f.blobs,
                    f.project,
                    view.id,
                    EvaluationArm::Baseline
                )
                .is_err(),
            "kind {kind}"
        );
    }
}
#[test]
fn historical_outputs_survive_comparison_promotion_rollback_and_core_restart_as_reads_only() {
    let f = Fixture::new();
    let view = f.prepare();
    f.complete(&view, EvaluationArm::Baseline, Some("fixture-model"));
    f.complete(&view, EvaluationArm::Candidate, Some("fixture-model"));
    let original = inspect(&f, view.id).unwrap();
    f.check(&view, EvaluationArm::Baseline, false);
    f.check(&view, EvaluationArm::Candidate, true);
    let promoted = f
        .service
        .promote_learning_evaluation(&f.session, f.project, view.id, &view.review_digest)
        .unwrap();
    f.service
        .rollback_learning_evaluation(&f.session, f.project, promoted.revision)
        .unwrap();
    let rolled = inspect(&f, view.id).unwrap();
    assert_eq!(
        serde_json::to_value(&original.expected).unwrap(),
        serde_json::to_value(&rolled.expected).unwrap()
    );
    assert_eq!(rolled.state, LearningOutputPublicationState::Linked);
    assert!(rolled.current_ledger_source.revision > original.current_ledger_source.revision);
    let service =
        CoordinatorService::new(Store::open(f.dir.path().join("state.db"), &[81; 32]).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    let before = service.store.load_projection(&key(f.project)).unwrap();
    let restored = service
        .inspect_learning_output_publication(
            &session,
            &f.blobs,
            f.project,
            view.id,
            EvaluationArm::Baseline,
        )
        .unwrap()
        .unwrap();
    assert_eq!(restored.state, LearningOutputPublicationState::Linked);
    assert!(!restored.execution_available);
    assert_eq!(
        service.store.load_projection(&key(f.project)).unwrap(),
        before
    );
}
#[test]
fn legacy_outputs_remain_unmapped_and_existing_ack_does_not_invent_publication_records() {
    let f = Fixture::new();
    let view = f.prepare();
    let (grant, _) = f.complete_without_publication(&view, EvaluationArm::Baseline);
    // Simulate an older retained output. No new-format proof is invented from it.
    let mut ledger = load(&f.service, &f.session, f.project).unwrap();
    let r = record_mut(&mut ledger, view.id).unwrap();
    r.outputs[0] = Some(f.blobs.put(b"legacy fixture output").unwrap());
    r.view.arms[0].output_digest = Some(hash(b"legacy capture fixture"));
    r.view.arms[0].phase = "completed".into();
    // Preserve the actual old unowned write recipe. Calling the current save
    // path here would create a newly inventoried record, not legacy evidence.
    let expected = ledger.revision;
    ledger.revision += 1;
    let core = crate::working_copy::check_session(&f.service, &f.session).unwrap();
    let lifecycle =
        crate::project_lifecycle::active_project_fence(&f.service.store, f.project).unwrap();
    f.service
        .store
        .commit_guarded(
            &key(f.project),
            expected,
            &Uuid::new_v4().to_string(),
            &serde_json::to_value(&ledger).unwrap(),
            &[],
            &[
                ProjectionGuard {
                    key: crate::execution::KEY.into(),
                    expected_revision: core,
                },
                lifecycle.projection_guard,
            ],
        )
        .unwrap();
    let before = f.service.store.load_projection(&key(f.project)).unwrap();
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    assert!(inventory
        .records
        .iter()
        .any(|r| r.kind == InventoryRecordKind::Projection
            && r.id == key(f.project)
            && r.disposition == InventoryDisposition::Unmapped));
    assert!(inspect(&f, view.id).is_none());
    receipt(&f, &grant).unwrap();
    assert!(inspect(&f, view.id).is_none());
    assert_eq!(
        f.service.store.load_projection(&key(f.project)).unwrap(),
        before
    );
}

#[test]
fn deletion_or_new_generation_after_publication_cannot_attach_output_to_legacy_ledger() {
    for (generation, deleting) in [(1, false), (0, true)] {
        let f = Fixture::new();
        let view = f.prepare();
        let (grant, _) = f.complete_without_publication(&view, EvaluationArm::Baseline);
        let ledger_before = f.service.store.load_projection(&key(f.project)).unwrap();
        hooks::LIFECYCLE_BEFORE_LEDGER.set(Some((generation, deleting)));
        assert!(receipt(&f, &grant).is_err());
        // The lifecycle refusal preserves both immutable publication receipts,
        // but the original ledger has not attached their output reference.
        assert!(f
            .service
            .store
            .load_projection(&record_key(&f, view.id, false))
            .unwrap()
            .is_some());
        assert!(f
            .service
            .store
            .load_projection(&record_key(&f, view.id, true))
            .unwrap()
            .is_some());
        assert_eq!(
            f.service.store.load_projection(&key(f.project)).unwrap(),
            ledger_before
        );
        assert!(f
            .service
            .inspect_learning_output_publication(
                &f.session,
                &f.blobs,
                f.project,
                view.id,
                EvaluationArm::Baseline
            )
            .is_err());
        assert!(receipt(&f, &grant).is_err());
        assert_eq!(
            f.service.store.load_projection(&key(f.project)).unwrap(),
            ledger_before
        );
    }
}
