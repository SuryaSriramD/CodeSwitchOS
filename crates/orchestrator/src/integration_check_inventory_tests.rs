//! Actual encrypted original preparation/check services and scoped fixed children.
//! Mount/runtime qualification are synthetic; no provider or restored owner.
use super::*;
use crate::integration_checks::hooks;
use codeswitch_storage::{
    InventoryDisposition, InventoryRecordKind, InventoryResource, ProjectionGuard,
};
use std::collections::BTreeSet;

type Checks<'a, 'b, 'c, 'd> = &'a mut IntegrationCheckOwner<'b, 'c, 'd, Mount>;
struct Reset;
impl Drop for Reset {
    fn drop(&mut self) {
        hooks::INVENTORY_LEGACY.set(false);
        hooks::INVENTORY_FAIL.set(0);
        hooks::INVENTORY_GUARD.take();
        hooks::ACK.set(None);
    }
}
fn with_checks(test: impl FnOnce(&Fixture, &BeginIntegrationChecks, Checks<'_, '_, '_, '_>)) {
    let _reset = Reset;
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let program = script(&f, "printf 'actual check inventory output'");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    test(&f, &request, &mut checks);
}
fn batch(r: &BeginIntegrationChecks) -> String {
    format!("integration.check.batch.v1.{}", r.command_id)
}
fn cmd(r: &BeginIntegrationChecks, rev: u64) -> String {
    format!("integration-check:{}:{rev:03}", r.command_id)
}
fn stage(r: &BeginIntegrationChecks) -> String {
    format!(
        "integration.check.output-publication.v1.{}.003",
        r.command_id
    )
}
fn stage_cmd(r: &BeginIntegrationChecks) -> String {
    format!("integration-check-output-publication:{}:003", r.command_id)
}
fn inventory(f: &Fixture) -> codeswitch_storage::ProjectDeletionInventory {
    f.service
        .store
        .project_deletion_inventory(&f.requests[0].selection.expected_project_id.to_string())
        .unwrap()
}
fn until_failure(checks: Checks<'_, '_, '_, '_>) {
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        match checks.advance() {
            Err(Error::Persistence(_)) => break,
            Ok(_) => {}
            Err(e) => panic!("unexpected check failure: {e:?}"),
        }
        assert!(
            Instant::now() < until,
            "expected injected persistence failure"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(checks.progress().persistence_pending);
}
fn output(f: &Fixture, r: &BeginIntegrationChecks) -> codeswitch_storage::BlobRef {
    let v = f
        .service
        .store
        .load_projection(&stage(r))
        .unwrap()
        .unwrap()
        .value;
    serde_json::from_value(v["record"]["results"][0]["output"].clone()).unwrap()
}
fn blob_path(f: &Fixture, b: &codeswitch_storage::BlobRef) -> PathBuf {
    f._temp
        .path()
        .join("blobs")
        .join(format!("{}.blob", b.hash))
}
fn unchanged_flags(r: &IntegrationCheckRecord) {
    assert!(!r.execution_available);
    assert_eq!(r.results.len(), 1);
    assert!(!r.results[0].candidate_validated);
    assert!(!r.results[0].descendant_quiescence_verified);
    assert!(!r.results[0].workspace_reconciled);
    assert_eq!(
        r.lease.state,
        crate::execution::LeaseState::ReconciliationRequired
    );
}
fn row<'a>(
    i: &'a codeswitch_storage::ProjectDeletionInventory,
    kind: InventoryRecordKind,
    id: &str,
) -> &'a codeswitch_storage::InventoryRecordSummary {
    i.records
        .iter()
        .find(|r| r.kind == kind && r.id == id)
        .unwrap()
}
fn stale_guard() -> ProjectionGuard {
    ProjectionGuard {
        key: "integration-check-inventory-test.absent".into(),
        expected_revision: 1,
    }
}
fn proof(f: &Fixture, r: &BeginIntegrationChecks, rev: u64) -> codeswitch_storage::CommandEvidence {
    f.service
        .store
        .load_command_evidence(&batch(r), &cmd(r, rev))
        .unwrap()
        .unwrap()
}

#[test]
fn full_history_maps_direct_refs_and_keeps_shared_execution_application_owned() {
    with_checks(|f, r, checks| {
        let final_record = drive(checks);
        assert_eq!(
            final_record.results[0].outcome,
            CheckCommandOutcome::ExitZero
        );
        unchanged_flags(&final_record);
        let i = inventory(f);
        let project = f.requests[0].selection.expected_project_id.to_string();
        let mut refs = BTreeMap::<(InventoryRecordKind, String), BTreeSet<String>>::new();
        let candidate = final_record
            .preparation
            .source_candidate
            .frozen_record
            .clone();
        let result = final_record.results[0].output.clone().unwrap();
        for rev in 1..=4 {
            let p = proof(f, r, rev);
            assert_eq!(p.events.len(), if rev == 1 { 3 } else { 2 });
            let mut blobs = BTreeSet::from([candidate.hash.clone()]);
            if rev >= 3 {
                blobs.insert(result.hash.clone());
            }
            for (kind, id) in [
                (InventoryRecordKind::Command, cmd(r, rev)),
                (InventoryRecordKind::Event, p.events[0].sequence.to_string()),
            ] {
                let mapped = row(&i, kind, &id);
                assert_eq!(mapped.disposition, InventoryDisposition::ProjectExclusive);
                assert_eq!(
                    mapped.ownership.as_ref().unwrap().projects,
                    vec![project.clone()]
                );
                refs.insert((kind, id), blobs.clone());
            }
            assert_eq!(
                row(
                    &i,
                    InventoryRecordKind::Event,
                    &p.events[1].sequence.to_string()
                )
                .disposition,
                InventoryDisposition::ProjectExclusive
            );
            refs.insert(
                (InventoryRecordKind::Event, p.events[1].sequence.to_string()),
                BTreeSet::new(),
            );
            if rev == 1 {
                assert_eq!(
                    row(
                        &i,
                        InventoryRecordKind::Event,
                        &p.events[2].sequence.to_string()
                    )
                    .disposition,
                    InventoryDisposition::Application
                );
                refs.insert(
                    (InventoryRecordKind::Event, p.events[2].sequence.to_string()),
                    BTreeSet::new(),
                );
            }
        }
        let direct = BTreeSet::from([candidate.hash.clone(), result.hash.clone()]);
        refs.insert((InventoryRecordKind::Projection, batch(r)), direct.clone());
        let staged = f
            .service
            .store
            .load_command_evidence(&stage(r), &stage_cmd(r))
            .unwrap()
            .unwrap();
        for (kind, id) in [
            (InventoryRecordKind::Projection, stage(r)),
            (InventoryRecordKind::Command, stage_cmd(r)),
            (
                InventoryRecordKind::Event,
                staged.events[0].sequence.to_string(),
            ),
        ] {
            assert_eq!(
                row(&i, kind, &id).disposition,
                InventoryDisposition::ProjectExclusive
            );
            refs.insert((kind, id), direct.clone());
        }
        let binding = format!(
            "integration.check.workspace.v1.{}",
            final_record.preparation.workspace_id
        );
        assert_eq!(
            row(&i, InventoryRecordKind::Projection, &binding).disposition,
            InventoryDisposition::ProjectExclusive
        );
        refs.insert((InventoryRecordKind::Projection, binding), BTreeSet::new());
        let execution = crate::execution::KEY;
        assert_eq!(
            row(&i, InventoryRecordKind::Projection, execution).disposition,
            InventoryDisposition::Application
        );
        refs.insert(
            (InventoryRecordKind::Projection, execution.into()),
            BTreeSet::new(),
        );
        let mut actual: BTreeMap<_, BTreeSet<_>> =
            refs.keys().cloned().map(|k| (k, BTreeSet::new())).collect();
        let mut scan = f.service.store.begin_deletion_inventory(&project).unwrap();
        loop {
            let page = scan.next_page(7).unwrap();
            for edge in page.resource_references {
                if let Some(values) = actual.get_mut(&(edge.record_kind, edge.record_id)) {
                    assert!(
                        edge.resource == InventoryResource::blob(&candidate)
                            || edge.resource == InventoryResource::blob(&result)
                    );
                    assert!(!edge.ownership.as_ref().unwrap().application);
                    assert_eq!(edge.ownership.unwrap().projects, vec![project.clone()]);
                    assert!(values.insert(edge.resource.identity));
                }
            }
            if page.complete {
                break;
            }
        }
        assert_eq!(actual, refs);
        assert!(
            !i.domain_coverage_complete
                && !i.live_work_settled
                && !i.physical_blob_inventory_complete
                && !i.confirmation_available
        );
    });
}
#[test]
fn expected_output_is_durable_before_any_blob_put_and_is_not_a_result() {
    with_checks(|f, r, checks| {
        hooks::INVENTORY_FAIL.set(2);
        until_failure(checks);
        let b = output(f, r);
        assert!(!blob_path(f, &b).exists());
        assert_eq!(stored(f, r).phase, IntegrationCheckPhase::LaunchClaimed);
        assert!(f
            .service
            .integration_check_output(
                &f.session,
                f.requests[0].selection.expected_project_id,
                r.command_id,
                0,
                &f.blobs
            )
            .is_err());
        let i = inventory(f);
        assert!(i
            .resources
            .iter()
            .any(|v| v.resource == InventoryResource::blob(&b) && !v.physical_state_verified));
        let reopened = Store::open(&f.database, &KEY).unwrap();
        assert_eq!(
            reopened.load_projection(&stage(r)).unwrap(),
            f.service.store.load_projection(&stage(r)).unwrap()
        );
        assert!(reopened
            .load_command_evidence(&batch(r), &cmd(r, 3))
            .unwrap()
            .is_none());
        let done = drive(checks);
        unchanged_flags(&done);
        assert_eq!(f.blobs.get(&b).unwrap().len() as u64, b.size);
    });
}
#[test]
fn lost_expected_stage_ack_reuses_one_original_expectation() {
    with_checks(|f, r, checks| {
        hooks::INVENTORY_FAIL.set(1);
        until_failure(checks);
        let before = f
            .service
            .store
            .load_command_evidence(&stage(r), &stage_cmd(r))
            .unwrap()
            .unwrap();
        assert!(!blob_path(f, &output(f, r)).exists());
        let done = drive(checks);
        assert_eq!(done.results[0].outcome, CheckCommandOutcome::ExitZero);
        assert_eq!(
            before,
            f.service
                .store
                .load_command_evidence(&stage(r), &stage_cmd(r))
                .unwrap()
                .unwrap()
        );
        assert_eq!(
            f.service
                .store
                .command_ids_with_prefix(&stage_cmd(r), 2)
                .unwrap(),
            vec![stage_cmd(r)]
        );
    });
}
#[test]
fn blob_before_final_sql_failure_keeps_expected_ref_and_reopen_history() {
    with_checks(|f, r, checks| {
        hooks::INVENTORY_FAIL.set(3);
        until_failure(checks);
        let b = output(f, r);
        assert!(blob_path(f, &b).exists());
        assert_eq!(stored(f, r).revision, 2);
        let reopened = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
        assert_eq!(
            reopened
                .integration_check_receipt(
                    &f.session,
                    f.requests[0].selection.expected_project_id,
                    r
                )
                .unwrap()
                .unwrap()
                .record
                .revision,
            2
        );
        let done = drive(checks);
        assert_eq!(done.results[0].output, Some(b));
        unchanged_flags(&done);
    });
}
#[test]
fn exact_final_ack_after_stop_has_no_further_inventory_effect() {
    with_checks(|f, r, checks| {
        let _ack = Ack::lose(3);
        until_failure(checks);
        let before = inventory(f);
        let original = proof(f, r, 3);
        checks.request_stop();
        checks.advance().unwrap();
        assert_eq!(inventory(f), before);
        assert_eq!(proof(f, r, 3), original);
        assert_eq!(checks.progress().record.unwrap().revision, 3);
    });
}
#[test]
fn legacy_result_ack_after_stop_remains_unmapped_without_output_stage() {
    with_checks(|f, r, checks| {
        hooks::INVENTORY_LEGACY.set(true);
        let _ack = Ack::lose(3);
        until_failure(checks);
        let before = inventory(f);
        let original = proof(f, r, 3);
        assert!(f
            .service
            .store
            .load_projection(&stage(r))
            .unwrap()
            .is_none());
        assert_eq!(
            row(&before, InventoryRecordKind::Projection, &batch(r)).disposition,
            InventoryDisposition::Unmapped
        );
        hooks::INVENTORY_LEGACY.set(false);
        checks.request_stop();
        checks.advance().unwrap();
        assert_eq!(inventory(f), before);
        assert_eq!(proof(f, r, 3), original);
        assert!(f
            .service
            .store
            .load_projection(&stage(r))
            .unwrap()
            .is_none());
    });
}
#[test]
fn stale_reservation_guard_rolls_back_record_companions_and_inventory() {
    with_checks(|f, r, checks| {
        let before = inventory(f);
        hooks::INVENTORY_GUARD.replace(Some(stale_guard()));
        assert!(matches!(checks.advance(), Err(Error::Persistence(_))));
        assert_eq!(inventory(f), before);
        assert!(f
            .service
            .store
            .load_projection(&batch(r))
            .unwrap()
            .is_none());
        assert!(checks.progress().persistence_pending);
        checks.advance().unwrap();
        assert_eq!(stored(f, r).revision, 1);
    });
}
#[test]
fn stale_expected_stage_guard_rolls_back_stage_and_prevents_blob_put() {
    with_checks(|f, r, checks| {
        checks.advance().unwrap();
        checks.advance().unwrap();
        let before = inventory(f);
        let blobs = fs::read_dir(f._temp.path().join("blobs")).unwrap().count();
        hooks::INVENTORY_GUARD.replace(Some(stale_guard()));
        until_failure(checks);
        assert_eq!(inventory(f), before);
        assert_eq!(
            fs::read_dir(f._temp.path().join("blobs")).unwrap().count(),
            blobs
        );
        assert!(f
            .service
            .store
            .load_projection(&stage(r))
            .unwrap()
            .is_none());
        assert_eq!(stored(f, r).revision, 2);
    });
}
#[test]
fn stale_final_guard_keeps_stage_blob_but_no_partial_result_inventory() {
    with_checks(|f, r, checks| {
        hooks::INVENTORY_FAIL.set(3);
        until_failure(checks);
        let before = inventory(f);
        hooks::INVENTORY_GUARD.replace(Some(stale_guard()));
        assert!(matches!(checks.advance(), Err(Error::Persistence(_))));
        assert_eq!(inventory(f), before);
        assert_eq!(stored(f, r).revision, 2);
        unchanged_flags(&drive(checks));
    });
}
#[test]
fn replaced_stage_head_cannot_authorize_original_pending_publication() {
    with_checks(|f, r, checks| {
        hooks::INVENTORY_FAIL.set(2);
        until_failure(checks);
        let b = output(f, r);
        let original = f.service.store.load_projection(&stage(r)).unwrap().unwrap();
        f.service
            .store
            .commit(&stage(r), 1, "replace-check-stage", &original.value, &[])
            .unwrap();
        let before = inventory(f);
        assert!(checks.advance().is_err());
        assert_eq!(inventory(f), before);
        assert!(!blob_path(f, &b).exists());
        assert_eq!(stored(f, r).revision, 2);
    });
}
#[test]
fn altered_expected_output_hash_cannot_replace_original_pending_bytes() {
    with_checks(|f, r, checks| {
        hooks::INVENTORY_FAIL.set(2);
        until_failure(checks);
        let b = output(f, r);
        let mut original = f
            .service
            .store
            .load_projection(&stage(r))
            .unwrap()
            .unwrap()
            .value;
        original["record"]["results"][0]["output"]["hash"] = serde_json::json!("a".repeat(64));
        f.service
            .store
            .commit(&stage(r), 1, "change-check-output-ref", &original, &[])
            .unwrap();
        let before = inventory(f);
        assert!(checks.advance().is_err());
        assert_eq!(inventory(f), before);
        assert!(!blob_path(f, &b).exists());
    });
}
#[test]
fn corrupted_original_preparation_cannot_publish_even_with_intact_stage() {
    with_checks(|f, r, checks| {
        hooks::INVENTORY_FAIL.set(2);
        until_failure(checks);
        let b = output(f, r);
        let preparation = stored(f, r).preparation;
        let key = format!("integration.workspace.v1.{}", preparation.workspace_id);
        let head = f.service.store.load_projection(&key).unwrap().unwrap();
        f.service
            .store
            .commit(
                &key,
                head.revision,
                "corrupt-check-original-preparation",
                &serde_json::json!({"missing":"original"}),
                &[],
            )
            .unwrap();
        let before = inventory(f);
        assert!(checks.advance().is_err());
        assert_eq!(inventory(f), before);
        assert!(!blob_path(f, &b).exists());
    });
}
#[test]
fn observed_output_can_settle_after_original_check_revocation_and_stop() {
    with_checks(|f, r, checks| {
        hooks::INVENTORY_FAIL.set(2);
        until_failure(checks);
        let pin = &r.checks[0];
        change(
            f,
            ProjectCheckOperation::Disable {
                check_id: pin.check_id,
                definition_revision: pin.definition_revision,
                definition_hash: pin.definition_hash.clone(),
            },
        );
        checks.request_stop();
        checks.advance().unwrap();
        let saved = stored(f, r);
        assert_eq!(saved.revision, 3);
        unchanged_flags(&saved);
        assert_eq!(
            row(&inventory(f), InventoryRecordKind::Projection, &batch(r)).disposition,
            InventoryDisposition::ProjectExclusive
        );
    });
}
#[test]
fn later_ordinary_shared_write_does_not_inherit_check_inventory() {
    with_checks(|f, r, checks| {
        checks.advance().unwrap();
        let key = crate::execution::KEY;
        let before = inventory(f);
        assert_eq!(
            row(&before, InventoryRecordKind::Projection, key).disposition,
            InventoryDisposition::Application
        );
        let head = f.service.store.load_projection(key).unwrap().unwrap();
        f.service
            .store
            .commit(
                key,
                head.revision,
                "ordinary-shared-overwrite",
                &head.value,
                &[],
            )
            .unwrap();
        let after = inventory(f);
        assert_eq!(
            row(&after, InventoryRecordKind::Projection, key).disposition,
            InventoryDisposition::Unmapped
        );
        assert_eq!(
            row(&after, InventoryRecordKind::Command, &cmd(r, 1)).disposition,
            InventoryDisposition::ProjectExclusive
        );
    });
}

#[test]
fn pending_observation_retains_original_project_after_actual_navigation() {
    with_checks(|f, r, checks| {
        hooks::INVENTORY_FAIL.set(2);
        until_failure(checks);
        let original = f.requests[0].selection.expected_project_id;
        let catalog = f.service.project_catalog(&f.session).unwrap();
        let next = f._temp.path().join("check-inventory-other-project");
        fs::create_dir(&next).unwrap();
        let selected = f
            .service
            .open_project_fixture(
                &f.session,
                &crate::service::projects::OpenProjectRequest {
                    command_id: "check-inventory-navigation".into(),
                    expected_project_id: catalog.selected_project_id,
                    expected_project_revision: catalog.project_revision,
                    expected_catalog_revision: catalog.revision,
                    operation: crate::service::projects::ProjectOpenOperation::Register {
                        name: "Other project".into(),
                        root_path: next.to_str().unwrap().into(),
                    },
                },
            )
            .unwrap();
        assert_ne!(selected.project_id, original);
        assert_eq!(
            f.service
                .project_catalog(&f.session)
                .unwrap()
                .selected_project_id,
            Some(selected.project_id)
        );
        checks.request_stop();
        checks.advance().unwrap();
        let saved = stored(f, r);
        assert_eq!(saved.revision, 3);
        assert_eq!(
            saved.preparation.command.selection.expected_project_id,
            original
        );
        let i = inventory(f);
        assert_eq!(
            row(&i, InventoryRecordKind::Projection, &batch(r))
                .ownership
                .as_ref()
                .unwrap()
                .projects,
            vec![original.to_string()]
        );
        unchanged_flags(&saved);
    });
}

#[test]
fn missing_output_after_completed_ack_is_not_republished_or_relabelled_present() {
    with_checks(|f, r, checks| {
        let _ack = Ack::lose(3);
        until_failure(checks);
        let b = output(f, r);
        fs::remove_file(blob_path(f, &b)).unwrap();
        let before = inventory(f);
        checks.advance().unwrap();
        assert_eq!(inventory(f), before);
        assert!(!blob_path(f, &b).exists());
        assert!(f
            .service
            .integration_check_output(
                &f.session,
                f.requests[0].selection.expected_project_id,
                r.command_id,
                0,
                &f.blobs
            )
            .is_err());
        assert!(inventory(f)
            .resources
            .iter()
            .any(|v| v.resource == InventoryResource::blob(&b) && !v.physical_state_verified));
    });
}
