//! Original encrypted capture/artifact/merge/preparation followed by actual
//! fixed child commands. Mount/qualification are explicitly synthetic.
use super::*;
#[path = "integration_checks_census_tests.rs"]
mod census_tests;
#[path = "integration_check_evidence_tests.rs"]
mod evidence_tests;
use crate::{
    integration_checks::*,
    project_checks::{artifact_requests::ApprovedCheckPin, *},
    QualifiedCheckRuntime,
};
use std::{collections::BTreeMap, os::unix::fs::PermissionsExt, time::Instant};

fn helper() -> PathBuf {
    std::env::var_os("CODESWITCH_RUNNER_TEST_HELPER")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("codeswitch-runner")
        })
        .canonicalize()
        .expect("build private runner before scoped tests")
}
fn script(f: &Fixture, body: &str) -> PathBuf {
    let p = f._temp.path().join(format!("check-{}", Uuid::new_v4()));
    fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
    p.canonicalize().unwrap()
}
fn catalog(f: &Fixture) -> ProjectCheckCatalogView {
    let project = f.service.project_catalog(&f.session).unwrap();
    f.service
        .project_check_catalog(
            &f.session,
            &ProjectCheckCatalogRequest {
                expected_project_id: f.requests[0].selection.expected_project_id,
                expected_project_revision: project.project_revision,
            },
        )
        .unwrap()
}
fn change(f: &Fixture, operation: ProjectCheckOperation) -> ProjectCheckReceipt {
    let c = catalog(f);
    f.service
        .change_project_check_catalog(
            &f.session,
            &ProjectCheckMutationRequest {
                command_id: Uuid::new_v4(),
                expected_project_id: c.project_id,
                expected_project_revision: c.project_revision,
                expected_catalog_revision: c.catalog_revision,
                operation,
            },
        )
        .unwrap()
}
fn approve(
    f: &Fixture,
    p: &Path,
    timeout: u64,
    args: Vec<String>,
    env: Vec<String>,
) -> ApprovedCheckPin {
    let id = Uuid::new_v4();
    let proposed = change(
        f,
        ProjectCheckOperation::Propose {
            check_id: id,
            expected_definition_revision: 0,
            definition: CheckDefinition {
                title: "Actual merged input check".into(),
                purpose: "Read both exact candidate files".into(),
                kind: CheckKind::Test,
                program: p.to_str().unwrap().into(),
                args,
                relative_cwd: ".".into(),
                timeout_ms: timeout,
                target: CheckTarget::Integration,
                required_environment_names: env,
                network: CheckNetwork::Denied,
            },
        },
    );
    let approved = change(
        f,
        ProjectCheckOperation::Approve {
            check_id: id,
            definition_revision: proposed.definition_revision,
            definition_hash: proposed.definition_hash,
        },
    );
    ApprovedCheckPin {
        check_id: id,
        catalog_revision: approved.catalog_revision,
        definition_revision: approved.definition_revision,
        definition_hash: approved.definition_hash,
        authorization_generation: approved.authorization_generation,
    }
}
fn check_request(
    r: &IntegrationWorkspaceRecord,
    pins: Vec<ApprovedCheckPin>,
) -> BeginIntegrationChecks {
    BeginIntegrationChecks {
        command_id: Uuid::new_v4(),
        expected_preparation_revision: 5,
        expected_candidate_revision: 1,
        expected_merge_digest: r.command.expected_merge_digest.clone(),
        checks: pins,
        expected_resource_policy_revision: 1,
    }
}
fn drive(owner: &mut IntegrationCheckOwner<'_, '_, '_, Mount>) -> IntegrationCheckRecord {
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        let progress = owner.advance().unwrap_or_else(|error| {
            panic!(
                "check advance failed: {error:?}; phase={:?}; process_retained={}; pending={}",
                owner.progress().record.map(|r| r.phase),
                owner.progress().process_retained,
                owner.progress().persistence_pending
            )
        });
        if let Some(r) = progress.record {
            if r.phase == IntegrationCheckPhase::Finished {
                return r;
            }
        }
        assert!(Instant::now() < until, "check fixture deadline");
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn stored(f: &Fixture, c: &BeginIntegrationChecks) -> IntegrationCheckRecord {
    f.service
        .integration_check_receipt(&f.session, f.requests[0].selection.expected_project_id, c)
        .unwrap()
        .unwrap()
        .record
}
struct Ack;
impl Ack {
    fn lose(revision: u64) -> Self {
        crate::integration_checks::hooks::ACK.set(Some(revision));
        Self
    }
}
impl Drop for Ack {
    fn drop(&mut self) {
        crate::integration_checks::hooks::ACK.set(None);
    }
}
struct LaunchHook;
impl Drop for LaunchHook {
    fn drop(&mut self) {
        crate::integration_checks::hooks::LAUNCH.with_borrow_mut(|v| *v = None);
    }
}

#[test]
fn final_launch_guard_excludes_second_connection_revocation_until_child_is_retained() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let program = script(&f, "while :; do /bin/sleep 0.01; done");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let catalog = catalog(&f);
    let revoke = ProjectCheckMutationRequest {
        command_id: Uuid::new_v4(),
        expected_project_id: catalog.project_id,
        expected_project_revision: catalog.project_revision,
        expected_catalog_revision: catalog.catalog_revision,
        operation: ProjectCheckOperation::Disable {
            check_id: pin.check_id,
            definition_revision: pin.definition_revision,
            definition_hash: pin.definition_hash.clone(),
        },
    };
    let other = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let session = f.session.clone();
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    checks.advance().unwrap();
    checks.advance().unwrap();
    let (start_tx, start_rx) = std::sync::mpsc::sync_channel(1);
    let (trying_tx, trying_rx) = std::sync::mpsc::sync_channel(1);
    let (done_tx, done_rx) = std::sync::mpsc::sync_channel(1);
    let points = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = points.clone();
    let _hook = LaunchHook;
    crate::integration_checks::hooks::LAUNCH.with_borrow_mut(|v| {
        *v = Some(Box::new(move |returned| {
            if !returned {
                start_tx.send(()).unwrap();
                trying_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                assert!(matches!(
                    done_rx.recv_timeout(Duration::from_millis(50)),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                ));
            } else {
                assert!(matches!(
                    done_rx.try_recv(),
                    Err(std::sync::mpsc::TryRecvError::Empty)
                ));
            }
            seen.set(seen.get() + 1);
        }));
    });
    std::thread::scope(|scope| {
        let competing = scope.spawn(move || {
            start_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            trying_tx.send(()).unwrap();
            let receipt = other
                .change_project_check_catalog(&session, &revoke)
                .unwrap();
            done_tx.send(()).unwrap();
            receipt
        });
        let launched = checks.advance().unwrap();
        assert!(launched.process_retained);
        competing.join().unwrap();
    });
    assert_eq!(points.get(), 2);
    crate::integration_checks::hooks::LAUNCH.with_borrow_mut(|v| *v = None);
    let result = drive(&mut checks);
    assert_eq!(result.results.len(), 1);
    assert!(!result.results[0].current_inputs);
    assert_eq!(
        result.lease.state,
        crate::execution::LeaseState::ReconciliationRequired
    );
}

#[test]
fn lost_claim_ack_then_result_ack_retries_launch_exactly_one_actual_child() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let marker = f._temp.path().join("check-invocations");
    let program = script(&f, "printf x >> \"$1\"; printf 'one actual invocation'");
    let pin = approve(
        &f,
        &program,
        10000,
        vec![marker.to_str().unwrap().into()],
        vec![],
    );
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    checks.advance().unwrap();
    let _claim_ack = Ack::lose(2);
    assert!(matches!(checks.advance(), Err(Error::Persistence(_))));
    assert!(!marker.exists());
    assert!(checks.progress().persistence_pending);
    assert_eq!(checks.advance().unwrap().record.unwrap().revision, 2);
    let _result_ack = Ack::lose(3);
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        match checks.advance() {
            Err(Error::Persistence(_)) => break,
            Ok(_) => {}
            other => panic!("unexpected check outcome: {other:?}"),
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(fs::read(&marker).unwrap(), b"x");
    assert!(checks.progress().persistence_pending);
    let result = drive(&mut checks);
    assert_eq!(result.results[0].outcome, CheckCommandOutcome::ExitZero);
    for _ in 0..3 {
        assert_eq!(
            checks.advance().unwrap().record.unwrap().revision,
            result.revision
        );
    }
    assert_eq!(fs::read(&marker).unwrap(), b"x");
    assert_eq!(
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap()
            .check_runs[&request.command_id]
            .claim_count,
        1
    );
}

#[test]
fn actual_check_reads_exact_merged_tree_and_persists_output_without_validation_or_release() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program=script(&f,"test \"$(/bin/cat app.txt)\" = 'left changes' || exit 11; test \"$(/usr/bin/wc -c < right.bin)\" -eq 3 || exit 12; printf 'actual combined bytes checked'");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let result = {
        let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
        drive(&mut checks)
    };
    assert_eq!(result.results.len(), 1);
    let check = &result.results[0];
    assert_eq!(check.outcome, CheckCommandOutcome::ExitZero);
    assert_eq!(check.exit_code, Some(0));
    assert!(check.tree_unchanged && check.current_inputs && check.output_complete);
    let log = f.blobs.get(check.output.as_ref().unwrap()).unwrap();
    assert!(String::from_utf8(log)
        .unwrap()
        .contains("actual combined bytes checked"));
    assert!(
        !check.candidate_validated
            && !check.descendant_quiescence_verified
            && !check.workspace_reconciled
    );
    assert_eq!(
        result.lease.state,
        crate::execution::LeaseState::ReconciliationRequired
    );
    assert_eq!(
        stored(&f, &request).results[0].raw_output_digest,
        check.raw_output_digest
    );
    assert!(prepared.prepared().is_err());
    assert!(prepared.begin_checks_user(&request, &runtime).is_err());
}
#[test]
fn actual_nonzero_command_does_not_run_next_approved_check() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let first = script(&f, "printf 'first'; exit 9");
    let second = script(&f, "printf 'must-not-run'");
    let mut a = approve(&f, &first, 10000, vec![], vec![]);
    let b = approve(&f, &second, 10000, vec![], vec![]);
    a.catalog_revision = b.catalog_revision;
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&first, &second], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![a, b]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    let record = drive(&mut checks);
    assert_eq!(record.results.len(), 1);
    assert_eq!(record.results[0].outcome, CheckCommandOutcome::ExitNonzero);
    assert_eq!(record.results[0].exit_code, Some(9));
    let execution = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    assert_eq!(execution.check_runs[&request.command_id].claim_count, 1);
}
#[test]
fn old_preparation_deadline_does_not_cancel_separate_one_hour_check_budget() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(&f, "printf 'separate budget'");
    let pin = approve(&f, &program, 3_600_000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let options = VolumeOperationOptions::default();
    let stop = options.cancellation.clone();
    let mut prepared = owner(&f, &c, &v, options);
    let r = finish_integration(&mut prepared);
    prepared
        .shorten_preparation_for_test(Duration::from_secs(5))
        .unwrap();
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    std::thread::sleep(Duration::from_millis(5200));
    assert!(!stop.is_cancelled());
    let r = drive(&mut checks);
    assert_eq!(r.execution_budget_ms, 3_630_000);
    assert_eq!(r.results[0].exit_code, Some(0));
}
#[test]
fn original_stop_before_handoff_cannot_be_cleared_with_new_request() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 1000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let opts = VolumeOperationOptions::default();
    let stop = opts.cancellation.clone();
    let mut prepared = owner(&f, &c, &v, opts);
    let r = finish_integration(&mut prepared);
    stop.cancel();
    assert!(prepared
        .begin_checks_user(&check_request(&r, vec![pin]), &runtime)
        .is_err());
    assert!(ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap()
        .check_runs
        .is_empty());
}
#[test]
fn catalog_withdrawal_after_reservation_blocks_launch_but_preserves_receipt() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin.clone()]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    checks.advance().unwrap();
    change(
        &f,
        ProjectCheckOperation::Disable {
            check_id: pin.check_id,
            definition_revision: pin.definition_revision,
            definition_hash: pin.definition_hash,
        },
    );
    assert!(checks.advance().is_err());
    assert!(!checks.progress().process_retained);
    assert_eq!(stored(&f, &request).phase, IntegrationCheckPhase::Reserved);
}
#[test]
fn exact_claim_ack_recovers_after_stop_without_launch() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    checks.advance().unwrap();
    let _fault = Ack::lose(2);
    assert!(matches!(checks.advance(), Err(Error::Persistence(_))));
    assert!(checks.progress().persistence_pending);
    checks.request_stop();
    checks.advance().unwrap();
    assert!(!checks.progress().persistence_pending);
    assert!(checks.advance().is_err());
    assert!(!checks.progress().process_retained);
    assert_eq!(
        stored(&f, &request).phase,
        IntegrationCheckPhase::LaunchClaimed
    );
}
#[test]
fn committed_result_ack_retry_preserves_exact_bytes_after_stop() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(&f, "printf 'frozen observed result'");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    let _fault = Ack::lose(3);
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        match checks.advance() {
            Err(Error::Persistence(_)) => break,
            Ok(_) => {}
            Err(e) => panic!("{e}"),
        }
        assert!(Instant::now() < until);
    }
    let before = stored(&f, &request);
    checks.request_stop();
    checks.advance().unwrap();
    assert_eq!(
        serde_json::to_value(checks.progress().record.unwrap()).unwrap(),
        serde_json::to_value(&before).unwrap()
    );
    assert_eq!(before.results[0].exit_code, Some(0));
    assert!(checks.progress().process_retained);
}
#[test]
fn source_mutation_by_real_child_is_not_eligible_check_evidence() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(&f, "printf changed > app.txt; exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    let timing = crate::integration_checks::hooks::timing::begin();
    let record = if let Some(timing) = timing {
        let driven = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drive(&mut checks)));
        let measured = timing.finish();
        let progress = checks.progress();
        eprintln!(
            "source mutation check diagnostic: {}",
            serde_json::json!({
                "schemaVersion":1,
                "sourceTest":"source_mutation_by_real_child_is_not_eligible_check_evidence",
                "timing":measured,
                "ownerRecord":progress.record,
                "persistencePending":progress.persistence_pending,
                "processRetained":progress.process_retained,
                "ownerLive":progress.owner_live,
                "fixturePanicked":driven.is_err(),
            })
        );
        match driven {
            Ok(record) => record,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    } else {
        drive(&mut checks)
    };
    assert_eq!(
        record.results[0].exit_code,
        Some(0),
        "actual original check result: {:?}",
        record.results[0]
    );
    assert!(!record.results[0].tree_unchanged);
    assert!(!record.results[0].candidate_validated);
    assert_eq!(fs::read(child(&r).join("app.txt")).unwrap(), b"changed");
}
#[test]
fn actual_child_gets_literal_arguments_and_only_explicit_environment() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program=script(&f,"test \"$1\" = 'literal $(no expansion)' || exit 8; test \"$CHECK_VALUE\" = 'fixed fixture' || exit 9; test -z \"$CODESWITCH_UNRELATED\" || exit 10; printf 'literal environment'");
    let pin = approve(
        &f,
        &program,
        10000,
        vec!["literal $(no expansion)".into()],
        vec!["CHECK_VALUE".into()],
    );
    let runtime = QualifiedCheckRuntime::fixture(
        &helper(),
        &[&program],
        BTreeMap::from([("CHECK_VALUE".into(), "fixed fixture".into())]),
    );
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    assert_eq!(drive(&mut checks).results[0].exit_code, Some(0));
}
#[test]
fn missing_environment_or_runtime_revocation_never_hands_off() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec!["MISSING".into()]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    assert!(prepared.begin_checks_user(&request, &runtime).is_err());
    assert!(prepared.prepared().is_ok());
    runtime.revoke();
    assert!(prepared.begin_checks_user(&request, &runtime).is_err());
}
#[test]
fn silent_child_is_stopped_on_approval_revocation_and_writer_stays_reserved() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(&f, "exec /bin/sleep 10");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin.clone()]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    for _ in 0..3 {
        checks.advance().unwrap();
    }
    assert!(checks.progress().process_retained);
    change(
        &f,
        ProjectCheckOperation::Disable {
            check_id: pin.check_id,
            definition_revision: pin.definition_revision,
            definition_hash: pin.definition_hash,
        },
    );
    let record = drive(&mut checks);
    assert!(record.stop_requested);
    assert!(!record.results[0].current_inputs);
    assert_ne!(record.results[0].outcome, CheckCommandOutcome::ExitZero);
    assert_ne!(record.lease.state, crate::execution::LeaseState::Released);
}
#[test]
fn restarted_core_fences_check_reservation_without_recreating_owner() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    checks.advance().unwrap();
    let authority = ExecutionAuthority::new(&f.service.store);
    let before = authority.snapshot().unwrap();
    let next = authority
        .begin_core("check-core-restart", before.revision)
        .unwrap();
    assert!(checks.advance().is_err());
    let run = &next.receipt.snapshot.check_runs[&request.command_id];
    assert_eq!(
        run.lease.state,
        crate::execution::LeaseState::ReconciliationRequired
    );
    assert!(run.unknown);
    assert!(
        f.service
            .integration_check_history(
                &next.session,
                f.requests[0].selection.expected_project_id,
                request.command_id
            )
            .unwrap()
            .unwrap()
            .history_only
    );
}
#[test]
fn changed_duplicate_request_and_wrong_project_cannot_read_receipt() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let mut request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    checks.advance().unwrap();
    assert!(f
        .service
        .integration_check_receipt(&f.session, Uuid::new_v4(), &request)
        .is_err());
    request.expected_merge_digest = "a".repeat(64);
    assert!(f
        .service
        .integration_check_receipt(
            &f.session,
            f.requests[0].selection.expected_project_id,
            &request
        )
        .is_err());
}

#[test]
fn reserved_check_excludes_real_lifecycle_and_overlapping_legacy_writer() {
    use crate::execution::{ConnectionBinding, ExecutionCommand, ExecutionOperation, RunBindings};
    use crate::workspace_lifecycle::{LifecycleKind, LifecycleRequest, LifecycleTarget};
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    checks.advance().unwrap();
    let lifecycle = WorkspaceLifecycleService::new(&f.service.store);
    let before = lifecycle.snapshot().unwrap();
    let denied = lifecycle.begin(
        &f.session,
        &LifecycleRequest {
            command_id: "check-exclusion-detach".into(),
            expected_revision: before.revision,
            target: LifecycleTarget::Volume {
                volume_id: r.destination_volume.volume_id,
            },
            kind: LifecycleKind::Detach,
            operation_digest: "a".repeat(64),
        },
    );
    assert!(
        matches!(denied,Err(Error::Permission(message))if message.contains("unreleased writer"))
    );
    let execution = ExecutionAuthority::new(&f.service.store);
    let before = execution.snapshot().unwrap();
    let result = execution.execute(
        &f.session,
        &ExecutionCommand {
            command_id: "check-exclusion-worker".into(),
            expected_revision: before.revision,
            operation: ExecutionOperation::ReserveWriter {
                run_id: Uuid::new_v4(),
                root: child(&r),
                bindings: RunBindings {
                    assignment_id: Uuid::new_v4(),
                    assignment_generation: 1,
                    connection: ConnectionBinding {
                        id: Uuid::new_v4(),
                        generation: 1,
                        provider: codeswitch_providers::ProviderKind::Codex,
                        account_fingerprint: "a".repeat(64),
                        runtime_version: "synthetic-negative-worker".into(),
                        configuration_digest: "b".repeat(64),
                    },
                    supervisor: None,
                    policy_revision: 1,
                    runner_instance: Uuid::new_v4(),
                },
            },
        },
    );
    assert!(
        matches!(result,Err(Error::Permission(message))if message.contains("overlapping physical workspace"))
    );
    assert_eq!(execution.snapshot().unwrap().revision, before.revision);
}
#[test]
fn removing_check_family_from_current_execution_cannot_erase_durable_exclusion() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    checks.advance().unwrap();
    let key = crate::execution::KEY;
    let p = f.service.store.load_projection(key).unwrap().unwrap();
    let mut altered = p.value.clone();
    altered["snapshot"]["checkRuns"] = serde_json::json!({});
    altered["snapshot"]["revision"] = serde_json::json!(p.revision + 1);
    f.service
        .store
        .commit(key, p.revision, "corrupt-check-reservations", &altered, &[])
        .unwrap();
    assert!(ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .is_err());
    assert!(checks.advance().is_err());
    assert!(!checks.progress().process_retained);
}
#[test]
fn immutable_claim_history_rejects_rolled_back_batch_projection() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    checks.advance().unwrap();
    let old = stored(&f, &request);
    checks.advance().unwrap();
    let key = format!("integration.check.batch.v1.{}", request.command_id);
    let p = f.service.store.load_projection(&key).unwrap().unwrap();
    f.service
        .store
        .commit(
            &key,
            p.revision,
            "rollback-check-batch",
            &serde_json::to_value(old).unwrap(),
            &[],
        )
        .unwrap();
    assert!(f
        .service
        .integration_check_history(
            &f.session,
            r.command.selection.expected_project_id,
            request.command_id
        )
        .is_err());
    assert!(checks.advance().is_err());
    assert!(!checks.progress().process_retained);
}
#[test]
fn current_batch_reuses_one_journal_read_and_reauthenticates_each_guard() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    prepared.advance().unwrap();
    let workspace = prepared.progress().record.unwrap().workspace_id;
    let journal_key = format!("integration.workspace.v1.{workspace}");
    let early = f.service.store.load_projection(&journal_key).unwrap();
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    checks.advance().unwrap();
    assert_eq!(
        checks.progress().record.unwrap().phase,
        IntegrationCheckPhase::Reserved
    );

    let companion_key = format!(
        "integration.workspace.candidate.v1.{}.{}",
        c.selection.expected_project_id, c.candidate_id
    );
    let mut conflicting = f
        .service
        .store
        .load_projection(&companion_key)
        .unwrap()
        .unwrap();
    conflicting.value["commandId"] = serde_json::json!(Uuid::new_v4());
    let expected_guards = {
        let gate = f.service.store.dispatch_guard().unwrap();
        let reads = JournalReads::begin();
        let guards = checks.current_for_test(&gate).unwrap();
        assert_eq!(reads.count(), 1);
        guards
    };
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        let reads = JournalReads::begin();
        let (reused, full) = checks
            .ledger_reads_for_test(&gate, &f.service.store, &gate)
            .unwrap();
        assert_eq!(
            reads.count(),
            2,
            "one preparation read plus the standalone history read"
        );
        assert!(full.is_some());
        assert_eq!(
            serde_json::to_value(reused).unwrap(),
            serde_json::to_value(full).unwrap()
        );
    }
    // Every later gate authenticates current history again. An earlier valid
    // pass cannot hide a missing companion, lost head, rollback or substitution.
    for (key, replacement) in [
        (companion_key.clone(), None),
        (journal_key.clone(), None),
        (journal_key, early),
        (companion_key, Some(conflicting)),
    ] {
        {
            let _changed = ProjectionOverride::set(key, replacement);
            let gate = f.service.store.dispatch_guard().unwrap();
            assert!(checks.current_for_test(&gate).is_err());
        }
        let gate = f.service.store.dispatch_guard().unwrap();
        let reads = JournalReads::begin();
        let guards = checks.current_for_test(&gate).unwrap();
        assert_eq!(reads.count(), 1);
        assert_eq!(guards, expected_guards);
    }
    assert!(!checks.progress().process_retained);
}

#[test]
fn prepared_journal_rejects_foreign_store_and_guard_before_batch_lookup() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    let reopened = Store::open(&f.database, &KEY).unwrap();
    let other = Store::open(f._temp.path().join("other-check-store.sqlite"), &KEY).unwrap();
    let gate = f.service.store.dispatch_guard().unwrap();
    let foreign_gate = other.dispatch_guard().unwrap();
    assert!(checks.current_for_test(&foreign_gate).is_err());
    assert!(checks
        .ledger_reads_for_test(&gate, &reopened, &gate)
        .is_err());
    assert!(checks
        .ledger_reads_for_test(&gate, &other, &foreign_gate)
        .is_err());
    let scope = (
        c.selection.expected_project_id,
        c.candidate_id,
        r.workspace_id,
    );
    for wrong in [
        (Uuid::new_v4(), scope.1, scope.2),
        (scope.0, Uuid::new_v4(), scope.2),
        (scope.0, scope.1, Uuid::new_v4()),
    ] {
        let reads = JournalReads::begin();
        assert!(checks.prepared_scope_for_test(&gate, wrong).is_err());
        assert_eq!(
            reads.count(),
            1,
            "a mismatched proof cannot fall back to another read"
        );
    }
    checks.prepared_scope_for_test(&gate, scope).unwrap();
    // The batch is deliberately absent: even that fast path cannot accept a
    // proof from another Store or guard, and the valid path remains read-only.
    let (reused, full) = checks
        .ledger_reads_for_test(&gate, &f.service.store, &gate)
        .unwrap();
    assert!(reused.is_none() && full.is_none());
    assert!(checks.progress().record.is_none());
    assert!(!checks.progress().process_retained);
}

#[test]
fn actual_execution_timeout_records_interruption_without_rearming() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(&f, "exec /bin/sleep 10");
    let pin = approve(&f, &program, 1000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    let timing = crate::integration_checks::hooks::timing::begin_for_test();
    let start = Instant::now();
    let record = drive(&mut checks);
    let elapsed = start.elapsed();
    let timing = timing.finish();
    assert!(
        elapsed < Duration::from_secs(8),
        "elapsed_ms={}; outcome={:?}; reason={:?}; timing={}",
        elapsed.as_millis(),
        record.results.first().map(|result| &result.outcome),
        record
            .results
            .first()
            .and_then(|result| result.reason.as_ref()),
        serde_json::to_string(&timing).expect("serialize bounded timing report")
    );
    assert_eq!(record.claim.as_ref().unwrap().max_runtime_ms, 1000);
    assert_eq!(
        record.results[0].reason,
        Some(codeswitch_runner::StopReason::RuntimeExpired)
    );
    assert_eq!(record.results[0].outcome, CheckCommandOutcome::Interrupted);
    assert!(record.stop_requested);
    assert_ne!(record.lease.state, crate::execution::LeaseState::Released);
}
fn expired_admission(after_claim_ack_loss: bool) {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let marker = f._temp.path().join("expired-setup-must-not-launch");
    let program = script(&f, "printf x > \"$1\"");
    let pin = approve(
        &f,
        &program,
        1000,
        vec![marker.to_str().unwrap().into()],
        vec![],
    );
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    let _ack = if after_claim_ack_loss {
        checks.advance().unwrap();
        let ack = Ack::lose(2);
        assert!(matches!(checks.advance(), Err(Error::Persistence(_))));
        Some(ack)
    } else {
        None
    };
    checks
        .shorten_admission_for_test(Duration::from_millis(100))
        .unwrap();
    std::thread::sleep(Duration::from_millis(150));
    if after_claim_ack_loss {
        assert_eq!(checks.advance().unwrap().record.unwrap().revision, 2);
        assert_eq!(stored(&f, &request).claim.unwrap().max_runtime_ms, 1000);
    }
    assert!(checks.advance().is_err());
    assert!(checks.advance().is_err());
    assert!(!checks.progress().process_retained);
    assert!(!marker.exists());
    let snapshot = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    if after_claim_ack_loss {
        assert_eq!(snapshot.check_runs[&request.command_id].claim_count, 1);
        assert_ne!(
            snapshot.check_runs[&request.command_id].lease.state,
            crate::execution::LeaseState::Released
        );
    } else {
        assert!(!snapshot.check_runs.contains_key(&request.command_id));
    }
}
#[test]
fn admission_expiry_prevents_any_command_spawn() {
    expired_admission(false);
}
#[test]
fn exact_claim_ack_after_admission_expiry_does_not_rearm_or_launch() {
    expired_admission(true);
}
#[test]
fn actual_output_over_cap_keeps_discard_counts_and_no_validation() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(
        &f,
        "i=0; while [ $i -lt 7000 ]; do printf '0123456789'; i=$((i+1)); done",
    );
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    let record = drive(&mut checks);
    assert!(record.results[0].discarded_bytes > 0);
    assert!(!record.results[0].output_complete);
    assert!(!record.results[0].candidate_validated);
}
#[test]
fn actual_control_byte_capture_roundtrips_at_json_expansion_bound() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let program = script(&f, "i=0; while [ $i -lt 8192 ]; do printf '\\000\\000\\000\\000\\000\\000\\000\\000'; i=$((i+1)); done");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let result = drive(&mut prepared.begin_checks_user(&request, &runtime).unwrap());
    assert_eq!(result.results[0].outcome, CheckCommandOutcome::ExitZero);
    assert!(result.results[0].output_complete);
    assert_eq!(result.results[0].discarded_bytes, 0);
    let bytes = f
        .service
        .integration_check_output(
            &f.session,
            f.requests[0].selection.expected_project_id,
            request.command_id,
            0,
            &f.blobs,
        )
        .unwrap()
        .unwrap();
    let envelope = b"{\"stdout\":\"\",\"stderr\":\"\",\"lossyUtf8\":false}".len();
    assert_eq!(
        bytes.len(),
        6 * codeswitch_runner::MAX_CAPTURE_BYTES + envelope
    );
    let output: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        output["stdout"].as_str().unwrap().as_bytes(),
        vec![0u8; codeswitch_runner::MAX_CAPTURE_BYTES]
    );
    assert_eq!(output["stderr"], "");
    assert_eq!(output["lossyUtf8"], false);
    assert_eq!(
        stored(&f, &request).results[0].output,
        result.results[0].output
    );
}
#[test]
fn changed_executable_seal_before_claim_prevents_real_launch() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    checks.advance().unwrap();
    fs::write(&program, b"#!/bin/sh\nexit 9\n").unwrap();
    assert!(checks.advance().is_err());
    assert!(!checks.progress().process_retained);
}
#[test]
fn equal_length_executable_edit_with_restored_mtime_rejects_old_byte_evidence() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let before = fs::metadata(&program).unwrap();
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let request = check_request(&r, vec![pin]);
    let mut checks = prepared.begin_checks_user(&request, &runtime).unwrap();
    checks.advance().unwrap();
    fs::write(&program, b"#!/bin/sh\nexit 9\n").unwrap();
    fs::File::open(&program)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(before.modified().unwrap()))
        .unwrap();
    let after = fs::metadata(&program).unwrap();
    assert_eq!(after.len(), before.len());
    assert_eq!(after.modified().unwrap(), before.modified().unwrap());
    assert!(checks.advance().is_err());
    assert!(!checks.progress().process_retained);
    assert_eq!(stored(&f, &request).phase, IntegrationCheckPhase::Reserved);
    assert_eq!(
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap()
            .check_runs[&request.command_id]
            .claim_count,
        0
    );
}
#[test]
fn oversized_or_mismatched_request_is_rejected_before_phase_handoff() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let program = script(&f, "exit 0");
    let pin = approve(&f, &program, 10000, vec![], vec![]);
    let runtime = QualifiedCheckRuntime::fixture(&helper(), &[&program], BTreeMap::new());
    let mut prepared = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut prepared);
    let mut request = check_request(&r, vec![pin]);
    request.expected_merge_digest = "a".repeat(65536);
    assert!(prepared.begin_checks_user(&request, &runtime).is_err());
    assert!(prepared.prepared().is_ok());
}

#[path = "integration_check_selection_tests.rs"]
mod selection;

#[path = "team_check_inbox_tests.rs"]
mod check_inbox;

#[path = "integration_check_inventory_tests.rs"]
mod inventory;
