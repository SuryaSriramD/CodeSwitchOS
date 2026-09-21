//! Actual encrypted candidate/catalog/selection receipts and original managed
//! check owners. Mount and check qualification remain explicitly synthetic.
use super::*;
use crate::integration_candidate::check_selection::hooks as selection_hooks;
use crate::integration_candidate::{IntegrationCheckSelectionReceipt, SelectIntegrationChecks};
use codeswitch_storage::{InventoryDisposition, InventoryRecordKind};
use sha2::{Digest, Sha256};

fn value(v: &impl serde::Serialize) -> serde_json::Value {
    serde_json::to_value(v).unwrap()
}
// Optional raw wire outputs belong only to these real encrypted fixture tests.
// Production DTO fields are serialized directly; the envelope identifies their
// provenance and never supplies native qualification or execution authority.
fn export_wire(suffix: &str, envelope: &impl serde::Serialize) {
    let Some(prefix) = std::env::var_os("CODESWITCH_INTEGRATION_SELECTION_WIRE") else {
        return;
    };
    let mut path = prefix;
    path.push(format!(".{suffix}.json"));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(PathBuf::from(path))
        .expect("wire fixture output must be a fresh exclusive file");
    serde_json::to_writer_pretty(&mut file, envelope).unwrap();
    std::io::Write::write_all(&mut file, b"\n").unwrap();
    file.sync_all().unwrap();
}
fn actual_error(error: &crate::Error) -> serde_json::Value {
    let kind = match error {
        crate::Error::InvalidInput(_) => "invalidInput",
        crate::Error::InvalidState(_) => "invalidState",
        crate::Error::Permission(_) => "permission",
        crate::Error::StaleRevision { .. } => "staleRevision",
        crate::Error::Persistence(_) => "persistence",
        crate::Error::WorkerToolScopeConflict { .. } => "workerToolScopeConflict",
    };
    serde_json::json!({"sampleKind":"actualError", "kind":kind, "message":error.to_string()})
}
fn selection_request(
    f: &Fixture,
    candidate: &IntegrationCandidateReceipt,
    checks: Vec<ApprovedCheckPin>,
    revision: u64,
) -> SelectIntegrationChecks {
    SelectIntegrationChecks {
        command_id: Uuid::new_v4(),
        selection: candidate.record.request.selection.clone(),
        expected_project_revision: f
            .service
            .project_catalog(&f.session)
            .unwrap()
            .project_revision,
        expected_team_revision: PlanRegistry::new(&f.service.store)
            .snapshot(candidate.record.request.selection.expected_team_id)
            .unwrap()
            .unwrap()
            .revision,
        candidate_id: candidate.record.candidate_id,
        expected_candidate_revision: candidate.record.revision,
        expected_merge_digest: candidate.record.merge_digest.clone(),
        expected_selection_revision: revision,
        checks,
    }
}
fn select(f: &Fixture, request: &SelectIntegrationChecks) -> IntegrationCheckSelectionReceipt {
    f.service
        .integration_candidates()
        .select_required_checks_user(&f.session, request)
        .unwrap()
}
fn selection_key(request: &SelectIntegrationChecks) -> String {
    format!(
        "integration.required-checks.v1.{}.{}",
        request.selection.expected_project_id, request.candidate_id
    )
}
fn current(f: &Fixture, request: &SelectIntegrationChecks) -> IntegrationCheckSelectionReceipt {
    f.service
        .integration_candidates()
        .current_required_check_selection(
            &f.session,
            request.selection.expected_project_id,
            request.candidate_id,
        )
        .unwrap()
        .unwrap()
}
fn two_pins(f: &Fixture, program: &Path) -> Vec<ApprovedCheckPin> {
    let mut pins = vec![
        approve(f, program, 10000, vec![], vec![]),
        approve(f, program, 10000, vec![], vec![]),
    ];
    let revision = catalog(f).catalog_revision;
    for pin in &mut pins {
        pin.catalog_revision = revision;
    }
    pins
}
fn inventory(f: &Fixture) -> codeswitch_storage::ProjectDeletionInventory {
    f.service
        .store
        .project_deletion_inventory(&f.requests[0].selection.expected_project_id.to_string())
        .unwrap()
}
struct HeadOverride;
impl HeadOverride {
    fn set(value: Option<codeswitch_storage::Projection>) -> Self {
        selection_hooks::HEAD.replace(Some(value));
        Self
    }
}
impl Drop for HeadOverride {
    fn drop(&mut self) {
        selection_hooks::HEAD.replace(None);
    }
}

#[test]
fn explicit_full_ordered_list_maps_original_project_without_execution_or_resources() {
    let f = Fixture::new();
    let candidate = input(&f);
    let program = script(&f, "exit 0");
    let request = selection_request(&f, &candidate, two_pins(&f, &program), 0);
    let before = inventory(&f);
    let execution = value(
        &ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
    );
    let receipt = select(&f, &request);
    assert_eq!(receipt.record.request.checks, request.checks);
    assert_eq!(receipt.record.definitions.len(), 2);
    assert!(!receipt.record.execution_available);
    assert!(!receipt.duplicate);
    assert_eq!(
        receipt.record.requested_by.actor,
        CheckProvenanceActor::User
    );
    assert_eq!(receipt.record.candidate_source, candidate.source);
    assert_eq!(
        execution,
        value(
            &ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
    );
    let after = inventory(&f);
    assert_eq!(before.resources, after.resources);
    for (kind, id) in [
        (InventoryRecordKind::Projection, selection_key(&request)),
        (
            InventoryRecordKind::Command,
            receipt.binding.source.command_id.clone(),
        ),
        (
            InventoryRecordKind::Event,
            receipt.binding.source.event_sequence.to_string(),
        ),
    ] {
        let row = after
            .records
            .iter()
            .find(|r| r.kind == kind && r.id == id)
            .unwrap();
        assert_eq!(row.disposition, InventoryDisposition::ProjectExclusive);
        let ownership = row.ownership.as_ref().unwrap();
        assert_eq!(
            ownership.projects.as_slice(),
            std::slice::from_ref(&after.project_id)
        );
        assert!(!ownership.application);
    }
}
#[test]
fn newer_user_list_supersedes_head_but_exact_old_ack_and_bytes_remain() {
    let f = Fixture::new();
    let candidate = input(&f);
    let program = script(&f, "exit 0");
    let request = selection_request(&f, &candidate, two_pins(&f, &program), 0);
    let first = select(&f, &request);
    let proof = f
        .service
        .store
        .load_command_evidence(&selection_key(&request), &first.binding.source.command_id)
        .unwrap()
        .unwrap();
    let mut next = request.clone();
    next.command_id = Uuid::new_v4();
    next.expected_selection_revision = 1;
    next.checks.reverse();
    let second = select(&f, &next);
    assert_eq!(second.record.revision, 2);
    assert_eq!(current(&f, &request).binding, second.binding);
    let before = inventory(&f);
    let retry = select(&f, &request);
    assert!(retry.duplicate);
    assert_eq!(value(&retry.record), value(&first.record));
    assert_eq!(retry.binding, first.binding);
    assert_eq!(before, inventory(&f));
    let head = current(&f, &request);
    let inspected = f
        .service
        .integration_candidates()
        .inspect_required_check_selection(&f.session, &second.binding)
        .unwrap();
    assert_eq!(inspected.binding, second.binding);
    let stale_inspection = f
        .service
        .integration_candidates()
        .inspect_required_check_selection(&f.session, &first.binding)
        .unwrap_err();
    assert!(matches!(
        stale_inspection,
        crate::Error::StaleRevision {
            expected: 1,
            actual: 2
        }
    ));
    let reopened_service = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let reopened = reopened_service
        .integration_candidates()
        .required_check_selection_receipt(
            &f.session,
            request.selection.expected_project_id,
            request.candidate_id,
            request.command_id,
        )
        .unwrap()
        .unwrap();
    assert!(reopened.duplicate);
    assert_eq!(value(&reopened.record), value(&first.record));
    assert_eq!(before, inventory(&f));
    export_wire(
        "supersession",
        &serde_json::json!({
            "schemaVersion":1,
            "sourceTest":"newer_user_list_supersedes_head_but_exact_old_ack_and_bytes_remain",
            "provenance":"Actual public core serde DTOs and observed errors from real encrypted synthetic fixtures. Managed mounts and qualification are synthetic; no provider, native qualification or execution authority.",
            "candidate":candidate,
            "firstRequest":request,
            "firstReceipt":first,
            "secondRequest":next,
            "secondReceipt":second,
            "exactDuplicateAck":retry,
            "currentHead":head,
            "reopenedOldReceipt":reopened,
            "currentInspection":inspected,
            "supersededInspectionError":actual_error(&stale_inspection),
        }),
    );
    assert_eq!(
        proof.projection,
        f.service
            .store
            .load_command_evidence(&selection_key(&request), &first.binding.source.command_id)
            .unwrap()
            .unwrap()
            .projection
    );
    let mut changed = request;
    changed.checks.reverse();
    assert!(f
        .service
        .integration_candidates()
        .select_required_checks_user(&f.session, &changed)
        .is_err());
}
#[test]
fn empty_duplicate_mixed_catalog_and_stale_lists_write_nothing() {
    let f = Fixture::new();
    let candidate = input(&f);
    let program = script(&f, "exit 0");
    let request = selection_request(&f, &candidate, two_pins(&f, &program), 0);
    let before = inventory(&f);
    let mut invalid = vec![];
    let mut r = request.clone();
    r.checks.clear();
    invalid.push(r);
    let mut r = request.clone();
    r.checks[1] = r.checks[0].clone();
    invalid.push(r);
    let mut r = request.clone();
    r.checks[1].catalog_revision += 1;
    invalid.push(r);
    let mut r = request.clone();
    r.expected_selection_revision = 1;
    invalid.push(r);
    let mut r = request.clone();
    r.expected_team_revision += 1;
    invalid.push(r);
    let mut r = request.clone();
    r.expected_project_revision += 1;
    invalid.push(r);
    let mut r = request.clone();
    r.expected_merge_digest = "a".repeat(64);
    invalid.push(r);
    for r in invalid {
        assert!(f
            .service
            .integration_candidates()
            .select_required_checks_user(&f.session, &r)
            .is_err());
    }
    assert_eq!(before, inventory(&f));
}
#[test]
fn exact_ack_survives_catalog_revocation_and_plan_stop_but_fresh_selection_does_not() {
    let f = Fixture::new();
    let candidate = input(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let request = selection_request(&f, &candidate, vec![pin.clone()], 0);
    let saved = select(&f, &request);
    change(
        &f,
        ProjectCheckOperation::Disable {
            check_id: pin.check_id,
            definition_revision: pin.definition_revision,
            definition_hash: pin.definition_hash,
        },
    );
    let disabled_inspection = f
        .service
        .integration_candidates()
        .inspect_required_check_selection(&f.session, &saved.binding)
        .unwrap_err();
    assert!(matches!(disabled_inspection, crate::Error::Permission(_)));
    stop_plan(&f, &candidate.record.request);
    let before = inventory(&f);
    let historical_ack = select(&f, &request);
    assert_eq!(value(&historical_ack.record), value(&saved.record));
    let saved_head = current(&f, &request);
    let stopped_inspection = f
        .service
        .integration_candidates()
        .inspect_required_check_selection(&f.session, &saved.binding)
        .unwrap_err();
    export_wire(
        "revocation",
        &serde_json::json!({
            "schemaVersion":1,
            "sourceTest":"exact_ack_survives_catalog_revocation_and_plan_stop_but_fresh_selection_does_not",
            "provenance":"Actual public core serde DTOs and observed errors from real encrypted synthetic fixtures. The check is Disabled before the plan is stopped; saved records are historical data, not execution eligibility.",
            "candidate":candidate,
            "request":request,
            "originalReceipt":saved,
            "historicalAckAfterDisableAndStop":historical_ack,
            "savedHeadAfterDisableAndStop":saved_head,
            "disabledInspectionError":actual_error(&disabled_inspection),
            "stoppedInspectionError":actual_error(&stopped_inspection),
        }),
    );
    let mut next = request;
    next.command_id = Uuid::new_v4();
    next.expected_selection_revision = 1;
    assert!(f
        .service
        .integration_candidates()
        .select_required_checks_user(&f.session, &next)
        .is_err());
    assert_eq!(before, inventory(&f));
}
#[test]
fn precommit_rejection_leaves_no_record_then_real_commit_lost_ack_reopens_exactly() {
    let f = Fixture::new();
    let candidate = input(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let request = selection_request(&f, &candidate, vec![pin], 0);
    let before = inventory(&f);
    selection_hooks::FAIL_BEFORE.set(true);
    assert!(matches!(
        f.service
            .integration_candidates()
            .select_required_checks_user(&f.session, &request),
        Err(crate::Error::Persistence(_))
    ));
    assert_eq!(before, inventory(&f));
    assert!(f
        .service
        .store
        .load_projection(&selection_key(&request))
        .unwrap()
        .is_none());
    selection_hooks::LOSE_ACK.set(true);
    assert!(matches!(
        f.service
            .integration_candidates()
            .select_required_checks_user(&f.session, &request),
        Err(crate::Error::Persistence(_))
    ));
    let saved = current(&f, &request);
    let after = inventory(&f);
    let reopened = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let retry = reopened
        .integration_candidates()
        .select_required_checks_user(&f.session, &request)
        .unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.binding, saved.binding);
    assert_eq!(value(&retry.record), value(&saved.record));
    assert_eq!(after, inventory(&f));
}
#[test]
fn two_connection_duplicate_recovers_one_original_selection_and_event() {
    let f = Fixture::new();
    let candidate = input(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let request = selection_request(&f, &candidate, vec![pin], 0);
    let other = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let barrier = std::sync::Barrier::new(2);
    let (a, b) = std::thread::scope(|s| {
        let one = s.spawn(|| {
            barrier.wait();
            select(&f, &request)
        });
        barrier.wait();
        let b = other
            .integration_candidates()
            .select_required_checks_user(&f.session, &request)
            .unwrap();
        (one.join().unwrap(), b)
    });
    assert_ne!(a.duplicate, b.duplicate);
    assert_eq!(a.binding, b.binding);
    assert_eq!(current(&f, &request).record.revision, 1);
    let proof = f
        .service
        .store
        .load_command_evidence(&selection_key(&request), &a.binding.source.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(proof.events.len(), 1);
}
#[test]
fn authentic_old_or_missing_head_is_rejected_with_later_immutable_receipts_retained() {
    let f = Fixture::new();
    let candidate = input(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let request = selection_request(&f, &candidate, vec![pin], 0);
    let first = select(&f, &request);
    let old = f
        .service
        .store
        .load_projection(&selection_key(&request))
        .unwrap()
        .unwrap();
    let mut next = request.clone();
    next.command_id = Uuid::new_v4();
    next.expected_selection_revision = 1;
    let second = select(&f, &next);
    for replacement in [Some(old), None] {
        let _override = HeadOverride::set(replacement);
        assert!(f
            .service
            .integration_candidates()
            .current_required_check_selection(
                &f.session,
                request.selection.expected_project_id,
                request.candidate_id
            )
            .is_err());
        assert_eq!(select(&f, &request).binding, first.binding); // historical ACK is not current authority
        assert!(f
            .service
            .store
            .load_command_evidence(&selection_key(&request), &second.binding.source.command_id)
            .unwrap()
            .is_some());
    }
    assert_eq!(current(&f, &request).binding, second.binding);
}
#[test]
fn current_head_relabel_and_forged_binding_cannot_authorize_batch() {
    let f = Fixture::new();
    let candidate = input(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let request = selection_request(&f, &candidate, vec![pin], 0);
    let saved = select(&f, &request);
    let mut bad = f
        .service
        .store
        .load_projection(&selection_key(&request))
        .unwrap()
        .unwrap();
    bad.value["request"]["expectedMergeDigest"] = value(&"b".repeat(64));
    {
        let _override = HeadOverride::set(Some(bad));
        assert!(f
            .service
            .integration_candidates()
            .current_required_check_selection(
                &f.session,
                request.selection.expected_project_id,
                request.candidate_id
            )
            .is_err());
    }
    let mut binding = saved.binding.clone();
    binding.digest = "a".repeat(64);
    assert!(api::check_selection::authenticate_batch(
        &f.service.store,
        &binding,
        &candidate.record,
        &request.checks,
        &saved.record.definitions
    )
    .is_err());
    binding = saved.binding;
    binding.source.command_id = "x".repeat(4096);
    assert!(api::check_selection::validate_binding(&binding).is_err());
}
#[test]
fn selected_owner_requires_exact_full_order_and_rejects_legacy_bypass() {
    let f = Fixture::new();
    let candidate = input(&f);
    let c = command(&candidate);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let selection = selection_request(&f, &candidate, two_pins(&f, &program), 0);
    let saved = select(&f, &selection);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let full = check_request(&r, selection.checks.clone());
    let mut missing = full.clone();
    missing.checks.pop();
    assert!(prepared
        .begin_selected_checks_user(&missing, &saved.binding, &runtime)
        .is_err());
    let mut reordered = full.clone();
    reordered.checks.reverse();
    assert!(prepared
        .begin_selected_checks_user(&reordered, &saved.binding, &runtime)
        .is_err());
    assert!(prepared.begin_checks_user(&full, &runtime).is_err());
    let mut checks = prepared
        .begin_selected_checks_user(&full, &saved.binding, &runtime)
        .unwrap();
    let p = checks.advance().unwrap();
    assert_eq!(
        p.record.as_ref().unwrap().required_selection.as_ref(),
        Some(&saved.binding)
    );
    assert_eq!(stored(&f, &full).request.checks, selection.checks);
}
fn superseded_boundary(advances: usize) {
    let f = Fixture::new();
    let candidate = input(&f);
    let c = command(&candidate);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let selection = selection_request(&f, &candidate, vec![pin], 0);
    let saved = select(&f, &selection);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, selection.checks.clone());
    let mut checks = prepared
        .begin_selected_checks_user(&request, &saved.binding, &runtime)
        .unwrap();
    for _ in 0..advances {
        checks.advance().unwrap();
    }
    let mut next = selection;
    next.command_id = Uuid::new_v4();
    next.expected_selection_revision = 1;
    select(&f, &next);
    assert!(checks.advance().is_err());
    assert!(!checks.progress().process_retained);
    let execution = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    if advances == 0 {
        assert!(!execution.check_runs.contains_key(&request.command_id));
    } else {
        let historical = stored(&f, &request);
        assert_eq!(historical.required_selection, Some(saved.binding));
        assert_eq!(historical.results.len(), 0);
        assert_ne!(
            historical.lease.state,
            crate::execution::LeaseState::Released
        );
    }
}
#[test]
fn selection_change_before_reservation_creates_no_writer() {
    superseded_boundary(0);
}
#[test]
fn selection_change_after_reservation_prevents_claim() {
    superseded_boundary(1);
}
#[test]
fn selection_change_after_claim_prevents_original_launch() {
    superseded_boundary(2);
}
#[test]
fn lost_reservation_ack_is_historical_after_supersession_and_never_launches() {
    let f = Fixture::new();
    let candidate = input(&f);
    let c = command(&candidate);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let selection = selection_request(&f, &candidate, vec![pin], 0);
    let saved = select(&f, &selection);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, selection.checks.clone());
    let mut checks = prepared
        .begin_selected_checks_user(&request, &saved.binding, &runtime)
        .unwrap();
    {
        let _ack = Ack::lose(1);
        assert!(matches!(
            checks.advance(),
            Err(crate::Error::Persistence(_))
        ));
    }
    let before = stored(&f, &request);
    let mut next = selection;
    next.command_id = Uuid::new_v4();
    next.expected_selection_revision = 1;
    select(&f, &next);
    let acknowledged = checks.advance().unwrap();
    assert!(!acknowledged.persistence_pending);
    assert_eq!(value(acknowledged.record.as_ref().unwrap()), value(&before));
    assert!(checks.advance().is_err());
    assert!(!checks.progress().process_retained);
    assert_eq!(value(&stored(&f, &request)), value(&before));
}
#[test]
fn legacy_none_preserves_original_serialization_digest_and_history_after_selection() {
    let f = Fixture::new();
    let candidate = input(&f);
    let c = command(&candidate);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let selection = selection_request(&f, &candidate, vec![pin.clone()], 0);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    checks.advance().unwrap();
    let before = stored(&f, &request);
    let original = value(&before);
    assert!(before.required_selection.is_none());
    assert!(original.get("requiredSelection").is_none());
    let old_tuple = (
        &before.request,
        &before.preparation,
        &before.prepared_source,
        &before.requested_by,
        &before.definitions,
        &before.policy,
        before.runtime_id,
        &before.runtime_digest,
        before.synthetic_runtime,
        before.execution_budget_ms,
        &before.scope,
    );
    let expected = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&old_tuple).unwrap())
    );
    assert_eq!(
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap()
            .check_runs[&request.command_id]
            .immutable_digest,
        expected
    );
    let decoded: IntegrationCheckRecord = serde_json::from_value(original.clone()).unwrap();
    assert_eq!(value(&decoded), original);
    select(&f, &selection);
    assert!(checks.advance().is_err());
    assert_eq!(value(&stored(&f, &request)), original);
}
#[test]
fn selected_full_list_survives_first_command_result_without_claiming_complete_validation() {
    let f = Fixture::new();
    let candidate = input(&f);
    let c = command(&candidate);
    let (v, _) = destination(&f);
    let program = script(&f, "printf selected; exit 0");
    let selection = selection_request(&f, &candidate, two_pins(&f, &program), 0);
    let saved = select(&f, &selection);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, selection.checks.clone());
    let timing = crate::integration_checks::hooks::timing::begin();
    let mut checks = prepared
        .begin_selected_checks_user(&request, &saved.binding, &runtime)
        .unwrap();
    let (record, timing) = if let Some(timing) = timing {
        let driven = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drive(&mut checks)));
        let measured = timing.finish();
        match driven {
            Ok(record) => (record, Some(measured)),
            Err(panic) => {
                let progress = checks.progress();
                export_wire(
                    "auth-timing",
                    &serde_json::json!({
                        "schemaVersion":1,
                        "sourceTest":"selected_full_list_survives_first_command_result_without_claiming_complete_validation",
                        "provenance":"Bounded cfg(test) timings after actual fixture panic; actual retained owner progress only. Original panic is resumed without policy or deadline change.",
                        "sampleKind":"fixturePanicked",
                        "timing":measured,
                        "request":request,
                        "ownerRecord":progress.record,
                        "persistencePending":progress.persistence_pending,
                        "processRetained":progress.process_retained,
                        "ownerLive":progress.owner_live,
                    }),
                );
                std::panic::resume_unwind(panic)
            }
        }
    } else {
        (drive(&mut checks), None)
    };
    assert_eq!(record.required_selection, Some(saved.binding));
    assert_eq!(record.request.checks, selection.checks);
    assert_eq!(record.definitions.len(), 2);
    assert_eq!(record.results.len(), 1);
    let receipt = f
        .service
        .integration_check_receipt(
            &f.session,
            selection.selection.expected_project_id,
            &request,
        )
        .unwrap()
        .unwrap();
    assert_eq!(value(&receipt.record), value(&record));
    if let Some(timing) = timing {
        export_wire(
            "auth-timing",
            &serde_json::json!({
                "schemaVersion":1,
                "sourceTest":"selected_full_list_survives_first_command_result_without_claiming_complete_validation",
                "provenance":"Bounded cfg(test) timing and call counts from the unchanged actual two-check encrypted fixture; actual owner record and authenticated receipt. No speed or cause inference; no policy, deadline or qualification change.",
                "sampleKind":"terminalOwnerRecord",
                "timing":timing,
                "request":request,
                "ownerRecord":record,
                "persistedReceipt":receipt,
            }),
        );
    }
    export_wire(
        "case-diagnostic",
        &serde_json::json!({
            "schemaVersion":1,
            "sourceTest":"selected_full_list_survives_first_command_result_without_claiming_complete_validation",
            "provenance":"Actual original owner record and authenticated immutable receipt from the exact failing encrypted synthetic check fixture; no deadline, policy or qualification changes.",
            "request":request,
            "ownerRecord":record,
            "persistedReceipt":receipt,
        }),
    );
    assert_eq!(
        record.results[0].outcome,
        CheckCommandOutcome::ExitZero,
        "actual original check record: {record:#?}"
    );
    assert!(!record.results[0].candidate_validated);
    assert!(!record.results[0].descendant_quiescence_verified);
    assert!(!record.results[0].workspace_reconciled);
    assert_eq!(
        record.lease.state,
        crate::execution::LeaseState::ReconciliationRequired
    );
    assert!(!record.execution_available);
}
#[test]
fn supersession_during_original_process_preserves_result_but_cancels_current_eligibility() {
    let f = Fixture::new();
    let candidate = input(&f);
    let c = command(&candidate);
    let (v, _) = destination(&f);
    let program = script(&f, "exec /bin/sleep 10");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let selection = selection_request(&f, &candidate, vec![pin], 0);
    let saved = select(&f, &selection);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, selection.checks.clone());
    let mut checks = prepared
        .begin_selected_checks_user(&request, &saved.binding, &runtime)
        .unwrap();
    for _ in 0..3 {
        checks.advance().unwrap();
    }
    assert!(checks.progress().process_retained);
    let mut next = selection;
    next.command_id = Uuid::new_v4();
    next.expected_selection_revision = 1;
    select(&f, &next);
    let record = drive(&mut checks);
    assert!(record.stop_requested);
    assert!(!record.results[0].current_inputs);
    assert_eq!(record.required_selection, Some(saved.binding));
    assert!(!record.results[0].candidate_validated);
}
#[test]
fn captured_absent_selection_guard_rejects_transaction_after_first_selection() {
    let f = Fixture::new();
    let candidate = input(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let request = selection_request(&f, &candidate, vec![pin], 0);
    let definitions = request
        .checks
        .iter()
        .map(|p| {
            crate::project_checks::integration_check_definition(
                &f.service.store,
                request.selection.expected_project_id,
                p,
            )
            .unwrap()
            .0
        })
        .collect::<Vec<_>>();
    let guards = {
        let _gate = f.service.store.dispatch_guard().unwrap();
        api::check_selection::current_batch(
            &f.service,
            &f.session,
            &_gate,
            None,
            &candidate.record,
            &request.checks,
            &definitions,
        )
        .unwrap()
    };
    assert_eq!(
        guards,
        vec![codeswitch_storage::ProjectionGuard {
            key: selection_key(&request),
            expected_revision: 0
        }]
    );
    let second = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    second
        .integration_candidates()
        .select_required_checks_user(&f.session, &request)
        .unwrap();
    let before = inventory(&f);
    let result = f.service.store.commit_with_updates(
        "selection-test-reservation",
        0,
        "selection-test-stale-reservation",
        &value(&"reserved"),
        &[],
        &[codeswitch_storage::ProjectionUpdate {
            key: "selection-test-writer".into(),
            expected_revision: 0,
            value: value(&"held"),
        }],
        &guards,
    );
    assert!(matches!(
        result,
        Err(codeswitch_storage::Error::GuardConflict {
            expected: 0,
            actual: 1,
            ..
        })
    ));
    assert!(f
        .service
        .store
        .load_projection("selection-test-reservation")
        .unwrap()
        .is_none());
    assert!(f
        .service
        .store
        .load_projection("selection-test-writer")
        .unwrap()
        .is_none());
    assert_eq!(before, inventory(&f));
}
#[test]
fn inspection_distinguishes_saved_history_from_superseded_and_revoked_eligibility() {
    let f = Fixture::new();
    let candidate = input(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let request = selection_request(&f, &candidate, vec![pin.clone()], 0);
    let first = select(&f, &request);
    let service = f.service.integration_candidates();
    let before = inventory(&f);
    assert_eq!(
        service
            .inspect_required_check_selection(&f.session, &first.binding)
            .unwrap()
            .binding,
        first.binding
    );
    assert_eq!(before, inventory(&f));
    let mut next = request.clone();
    next.command_id = Uuid::new_v4();
    next.expected_selection_revision = 1;
    let second = select(&f, &next);
    assert!(matches!(
        service.inspect_required_check_selection(&f.session, &first.binding),
        Err(crate::Error::StaleRevision {
            expected: 1,
            actual: 2
        })
    ));
    change(
        &f,
        ProjectCheckOperation::Disable {
            check_id: pin.check_id,
            definition_revision: pin.definition_revision,
            definition_hash: pin.definition_hash,
        },
    );
    assert!(service
        .inspect_required_check_selection(&f.session, &second.binding)
        .is_err());
    assert_eq!(current(&f, &request).binding, second.binding);
    assert_eq!(select(&f, &request).binding, first.binding);
}
#[test]
fn fresh_selection_and_inspection_reject_shape_valid_project_relabel_but_keep_old_ack() {
    let f = Fixture::new();
    let candidate = input(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let request = selection_request(&f, &candidate, vec![pin], 0);
    let saved = select(&f, &request);
    let key = "desktop.active-project.v1";
    let old = f.service.store.load_projection(key).unwrap().unwrap();
    let mut changed = old.value;
    changed["snapshot"]["project"]["name"] = value(&"Relabeled current project");
    changed["snapshot"]["revision"] = value(&(old.revision + 1));
    f.service
        .store
        .commit(
            key,
            old.revision,
            "selection-unverified-project-head",
            &changed,
            &[],
        )
        .unwrap();
    assert!(f.service.selected_plan_bounded(&request.selection).is_ok());
    let mut next = request.clone();
    next.command_id = Uuid::new_v4();
    next.expected_selection_revision = 1;
    next.expected_project_revision = old.revision + 1;
    assert!(f
        .service
        .integration_candidates()
        .select_required_checks_user(&f.session, &next)
        .is_err());
    assert!(f
        .service
        .integration_candidates()
        .inspect_required_check_selection(&f.session, &saved.binding)
        .is_err());
    // The registered historical project is unchanged in this fixture; the exact
    // old command remains available and never supplies fresh project authority.
    assert_eq!(select(&f, &request).binding, saved.binding);
}
struct SelectionProofOverride;
impl Drop for SelectionProofOverride {
    fn drop(&mut self) {
        selection_hooks::SELECTION_PROOF.replace(None);
    }
}
#[test]
fn fresh_selection_reauthenticates_original_selection_receipt_and_complete_event() {
    let f = Fixture::new();
    let candidate = input(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let request = selection_request(&f, &candidate, vec![pin], 0);
    let saved = select(&f, &request);
    let key = format!(
        "desktop.plan-selection.v1.{}",
        request.selection.expected_project_id
    );
    let command = f.service.store.latest_command_id(&key).unwrap().unwrap();
    let proof = f
        .service
        .store
        .load_command_evidence(&key, &command)
        .unwrap()
        .unwrap();
    for case in 0..4 {
        let mut bad = proof.clone();
        match case {
            0 => bad.events.clear(),
            1 => bad.events[0].payload["teamId"] = value(&Uuid::new_v4()),
            2 => bad.events[0].project_id = Uuid::new_v4().to_string(),
            _ => bad.projection["registrationDigest"] = value(&"a".repeat(64)),
        }
        let _reset = SelectionProofOverride;
        selection_hooks::SELECTION_PROOF.replace(Some(bad));
        // Only this proof read is substituted. Actual well-shaped selection,
        // authenticated team and all later original receipts remain untouched.
        assert!(f.service.selected_plan_bounded(&request.selection).is_ok());
        assert!(PlanRegistry::new(&f.service.store)
            .authenticated_snapshot(request.selection.expected_team_id)
            .unwrap()
            .is_some());
        let mut next = request.clone();
        next.command_id = Uuid::new_v4();
        next.expected_selection_revision = 1;
        assert!(f
            .service
            .integration_candidates()
            .select_required_checks_user(&f.session, &next)
            .is_err());
        assert!(f
            .service
            .integration_candidates()
            .inspect_required_check_selection(&f.session, &saved.binding)
            .is_err());
        assert_eq!(select(&f, &request).binding, saved.binding);
    }
}

#[test]
fn reused_pass_preserves_exact_baseline_guards_with_fewer_original_reads() {
    let f = Fixture::new();
    let candidate = input(&f);
    let program = script(&f, "exit 0");
    let request = selection_request(&f, &candidate, two_pins(&f, &program), 0);
    let saved = select(&f, &request);
    let before = inventory(&f);
    let gate = f.service.store.dispatch_guard().unwrap();
    let trace = crate::integration_checks::hooks::timing::begin_for_test();
    let baseline = selection_hooks::unreused_current_batch(
        &f.service,
        &f.session,
        Some(&saved.binding),
        &candidate.record,
        &request.checks,
        &saved.record.definitions,
    )
    .unwrap();
    assert_eq!(trace.finish().call_counts(), [2, 3, 2, 0]);
    let trace = crate::integration_checks::hooks::timing::begin_for_test();
    let reused = api::check_selection::current_batch(
        &f.service,
        &f.session,
        &gate,
        Some(&saved.binding),
        &candidate.record,
        &request.checks,
        &saved.record.definitions,
    )
    .unwrap();
    assert_eq!(trace.finish().call_counts(), [1, 1, 2, 0]);
    assert_eq!(reused, baseline);
    assert!(reused.contains(&codeswitch_storage::ProjectionGuard {
        key: selection_key(&request),
        expected_revision: 1,
    }));
    // The ledger's independent entry still authenticates original history;
    // it does not accept an execution-side cache or skip source authentication.
    let trace = crate::integration_checks::hooks::timing::begin_for_test();
    api::check_selection::authenticate_batch(
        &f.service.store,
        &saved.binding,
        &candidate.record,
        &request.checks,
        &saved.record.definitions,
    )
    .unwrap();
    assert_eq!(trace.finish().call_counts(), [1, 1, 0, 0]);
    drop(gate);
    assert_eq!(inventory(&f), before);
    assert_eq!(value(&select(&f, &request).record), value(&saved.record));
}

#[test]
fn reused_pass_rejects_changed_candidate_binding_subset_and_order() {
    let f = Fixture::new();
    let candidate = input(&f);
    let program = script(&f, "exit 0");
    let request = selection_request(&f, &candidate, two_pins(&f, &program), 0);
    let saved = select(&f, &request);
    let before = inventory(&f);
    let gate = f.service.store.dispatch_guard().unwrap();
    let call = |binding: &api::IntegrationCheckSelectionBinding,
                record: &IntegrationCandidateRecord,
                pins: &[ApprovedCheckPin],
                definitions: &[artifact_requests::RequestedCheckDefinition]| {
        api::check_selection::current_batch(
            &f.service,
            &f.session,
            &gate,
            Some(binding),
            record,
            pins,
            definitions,
        )
    };
    call(
        &saved.binding,
        &candidate.record,
        &request.checks,
        &saved.record.definitions,
    )
    .unwrap();
    let mut binding = saved.binding.clone();
    binding.digest = "0".repeat(64);
    assert!(call(
        &binding,
        &candidate.record,
        &request.checks,
        &saved.record.definitions
    )
    .is_err());
    let mut record = candidate.record.clone();
    record.merge_digest = "0".repeat(64);
    assert!(call(
        &saved.binding,
        &record,
        &request.checks,
        &saved.record.definitions
    )
    .is_err());
    assert!(call(
        &saved.binding,
        &candidate.record,
        &request.checks[..1],
        &saved.record.definitions[..1]
    )
    .is_err());
    let mut pins = request.checks.clone();
    pins.reverse();
    let mut definitions = saved.record.definitions.clone();
    definitions.reverse();
    assert!(call(&saved.binding, &candidate.record, &pins, &definitions).is_err());
    drop(gate);
    assert_eq!(inventory(&f), before);
}

#[test]
fn reused_pass_cannot_survive_a_new_head_or_plan_stop_between_gates() {
    let f = Fixture::new();
    let candidate = input(&f);
    let program = script(&f, "exit 0");
    let request = selection_request(&f, &candidate, two_pins(&f, &program), 0);
    let first = select(&f, &request);
    let check = |saved: &IntegrationCheckSelectionReceipt| {
        let gate = f.service.store.dispatch_guard().unwrap();
        api::check_selection::current_batch(
            &f.service,
            &f.session,
            &gate,
            Some(&saved.binding),
            &candidate.record,
            &saved.record.request.checks,
            &saved.record.definitions,
        )
    };
    check(&first).unwrap();
    let mut next = request.clone();
    next.command_id = Uuid::new_v4();
    next.expected_selection_revision = 1;
    next.checks.reverse();
    let second_service = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let second = second_service
        .integration_candidates()
        .select_required_checks_user(&f.session, &next)
        .unwrap();
    assert!(check(&first).is_err());
    check(&second).unwrap();
    stop_plan(&f, &candidate.record.request);
    assert!(check(&second).is_err());
    assert_eq!(value(&select(&f, &request).record), value(&first.record));
    assert_eq!(value(&select(&f, &next).record), value(&second.record));
}

#[test]
fn original_selected_owner_rechecks_disabled_catalog_after_reused_reservation() {
    let f = Fixture::new();
    let candidate = input(&f);
    let c = command(&candidate);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let selection = selection_request(&f, &candidate, two_pins(&f, &program), 0);
    let saved = select(&f, &selection);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, selection.checks.clone());
    let mut checks = prepared
        .begin_selected_checks_user(&request, &saved.binding, &runtime)
        .unwrap();
    let trace = crate::integration_checks::hooks::timing::begin_for_test();
    checks.advance().unwrap();
    assert_eq!(trace.finish().call_counts()[3], 0);
    let before = stored(&f, &request);
    assert_eq!(before.phase, IntegrationCheckPhase::Reserved);
    let pin = &selection.checks[1];
    change(
        &f,
        ProjectCheckOperation::Disable {
            check_id: pin.check_id,
            definition_revision: pin.definition_revision,
            definition_hash: pin.definition_hash.clone(),
        },
    );
    assert!(checks.advance().is_err());
    assert!(!checks.progress().process_retained);
    let after = stored(&f, &request);
    assert_eq!(value(&after), value(&before));
    assert_eq!(after.required_selection, Some(saved.binding));
    assert!(after.results.is_empty());
    assert_ne!(after.lease.state, crate::execution::LeaseState::Released);
}

fn assert_required_checks_reader_conversation(f: &Fixture, expected_revision: u64) {
    use super::super::super::inventory_tests::change_reader_conversation;
    use crate::conversations::{ConversationOperation, PlanSelectionSource};
    let project = f.requests[0].selection.expected_project_id;
    let (selected, guard, source) = f
        .service
        .authenticated_plan_selection(project)
        .unwrap()
        .unwrap();
    assert_eq!(selected.revision, expected_revision);
    let PlanSelectionSource::ConversationCatalog { command_id } = source else {
        panic!("expected real catalog companion selection");
    };
    if expected_revision == 1 {
        assert!(f
            .service
            .store
            .latest_command_id(&guard.key)
            .unwrap()
            .is_none());
    }
    let legacy_command = f.service.store.latest_command_id(&guard.key).unwrap();
    let legacy_proof = legacy_command.as_ref().map(|command| {
        f.service
            .store
            .load_command_evidence(&guard.key, command)
            .unwrap()
            .unwrap()
    });
    let catalog_key = format!("desktop.conversations.v1.{project}");
    let stored_command = f
        .service
        .store
        .latest_command_id(&catalog_key)
        .unwrap()
        .unwrap();
    let original_selection = f
        .service
        .store
        .load_command_evidence(&catalog_key, &stored_command)
        .unwrap()
        .unwrap();
    assert_eq!(original_selection.projection["commandId"], command_id);
    let candidate = input(f);
    let program = script(f, "exit 0");
    let request = selection_request(f, &candidate, two_pins(f, &program), 0);
    let saved = select(f, &request);
    let inspected = f
        .service
        .integration_candidates()
        .inspect_required_check_selection(&f.session, &saved.binding)
        .unwrap();
    assert_eq!(value(&inspected.record), value(&saved.record));
    assert_eq!(inspected.binding, saved.binding);
    assert!(!inspected.record.execution_available);
    let switched = change_reader_conversation(
        &f.service,
        &f.session,
        project,
        ConversationOperation::Create {
            title: "Separate check conversation".into(),
            objective: "Independent selected work".into(),
            supervisor_provider: ProviderKind::Codex,
        },
    );
    assert_ne!(switched.conversation_id, selected.conversation_id);
    assert!(f
        .service
        .integration_candidates()
        .inspect_required_check_selection(&f.session, &saved.binding)
        .is_err());
    let mut fresh = request.clone();
    fresh.command_id = Uuid::new_v4();
    fresh.expected_selection_revision = saved.record.revision;
    assert!(f
        .service
        .integration_candidates()
        .select_required_checks_user(&f.session, &fresh)
        .is_err());
    let ack = select(f, &request);
    assert!(ack.duplicate);
    assert_eq!(value(&ack.record), value(&saved.record));
    assert_eq!(ack.binding, saved.binding);
    let history = f
        .service
        .integration_candidates()
        .required_check_selection_receipt(
            &f.session,
            project,
            candidate.record.candidate_id,
            request.command_id,
        )
        .unwrap()
        .unwrap();
    assert_eq!(value(&history.record), value(&saved.record));
    assert_eq!(history.binding, saved.binding);
    assert_eq!(value(&current(f, &request).record), value(&saved.record));
    assert_eq!(
        f.service
            .store
            .load_command_evidence(&catalog_key, &stored_command)
            .unwrap()
            .unwrap(),
        original_selection
    );
    assert_eq!(
        value(
            &f.service
                .integration_candidates()
                .receipt(&f.session, &candidate.record.request)
                .unwrap()
                .unwrap()
                .record
        ),
        value(&candidate.record)
    );
    assert_eq!(
        legacy_command.as_ref().map(|command| {
            f.service
                .store
                .load_command_evidence(&guard.key, command)
                .unwrap()
                .unwrap()
        }),
        legacy_proof
    );
}
#[test]
fn required_checks_accept_first_catalog_selection_and_fence_switch_without_rewriting_receipt() {
    let f = super::super::super::inventory_tests::catalog_reader_fixture();
    assert_required_checks_reader_conversation(&f, 1);
}
#[test]
fn required_checks_accept_reselected_migrated_legacy_and_preserve_original_receipt() {
    let f = super::super::super::inventory_tests::migrated_legacy_reader_fixture();
    assert_required_checks_reader_conversation(&f, 2);
}
