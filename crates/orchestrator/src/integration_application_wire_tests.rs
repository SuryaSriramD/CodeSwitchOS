//! Audit-only actual Rust wire producer. No production effect constructor.
use super::*;
use serde::Serialize;
use std::{fs::OpenOptions, io::Write, os::unix::fs::OpenOptionsExt};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Provenance {
    kind: &'static str,
    production_apply_available: bool,
    restores_owner: bool,
    claims_checks_consent_or_quiescence: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    schema_version: u32,
    provenance: Provenance,
    cases: Vec<Case>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: &'static str,
    request: ApplicationReviewRequest,
    receipt: ApplicationReviewReceipt,
    history: Option<ApplicationRunHistory>,
    steps: Option<ApplicationStepPage>,
    inspection: Option<ApplicationReviewInspection>,
    classification: Option<ApplicationRecovery>,
}
// These are fixture sampling choices, not production authorization flags.
fn read(
    service: &CoordinatorService,
    core: &CoreSession,
    blobs: &BlobStore,
    request: &ApplicationReviewRequest,
    name: &'static str,
    inspect: bool,
    classify: bool,
) -> Case {
    let api = service.integration_candidates();
    let receipt = api
        .application_review_receipt(core, request)
        .unwrap()
        .unwrap();
    assert_eq!(receipt.request, *request);
    assert!(!receipt.application_available);
    let history = api.application_run_history(core, request).unwrap();
    let steps = history.as_ref().map(|history| {
        assert_eq!(history.request, *request);
        assert_eq!(
            Some(&history.manifest_digest),
            receipt.manifest_digest.as_ref()
        );
        assert!(!history.can_resume && !history.production_authorized);
        assert_eq!(
            history.revision,
            1 + history.claim_count + history.observation_count
        );
        let page = api
            .application_run_steps(core, request, 0, &VolumeOperationOptions::default())
            .unwrap();
        assert_eq!(page.run_id, request.command_id);
        assert_eq!(page.head_revision, history.revision);
        assert_eq!(page.claimed_steps, history.claim_count);
        assert_eq!(page.entries.len() as u64, history.claim_count);
        assert!(page.next_after.is_none() && !page.can_resume);
        page
    });
    let inspection = inspect.then(|| {
        let value = api
            .inspect_application_run(core, request, blobs, &VolumeOperationOptions::default())
            .unwrap();
        assert_eq!(value.receipt.request, *request);
        assert!(!value.owner_available);
        value
    });
    let classification = classify.then(|| {
        let value = api
            .classify_application_run(core, request, blobs, &VolumeOperationOptions::default())
            .unwrap();
        assert_eq!(
            Some(&value.manifest_digest),
            receipt.manifest_digest.as_ref()
        );
        assert!(!value.can_resume && !value.proves_effect_execution);
        value
    });
    Case {
        name,
        request: request.clone(),
        receipt,
        history,
        steps,
        inspection,
        classification,
    }
}
fn sample_case(
    f: &Fixture,
    request: &ApplicationReviewRequest,
    name: &'static str,
    inspect: bool,
    classify: bool,
) -> Case {
    read(
        &f.service, &f.session, &f.blobs, request, name, inspect, classify,
    )
}

fn pending_stop_restart() -> Vec<Case> {
    let _reset = Reset::new();
    let f = Fixture::new();
    let request = candidate(&f);
    let mut inputs = original(&f, &request);
    let mut owner = inputs.prepare().unwrap();
    for _ in 0..16 {
        owner.advance(&f.blobs).unwrap();
        if f.service
            .integration_candidates()
            .application_review_receipt(&f.session, &request)
            .unwrap()
            .unwrap()
            .phase
            == ApplicationReviewPhase::Ready
        {
            break;
        }
    }
    let no_run = sample_case(&f, &request, "readyNoRun", false, false);
    assert_eq!(no_run.receipt.phase, ApplicationReviewPhase::Ready);
    assert!(no_run.history.is_none() && no_run.steps.is_none());
    let mut cases = vec![no_run];
    reserve(&mut owner, &f, &request);
    let reserved = sample_case(&f, &request, "reservedNoClaims", true, true);
    assert_eq!(reserved.history.as_ref().unwrap().claim_count, 0);
    cases.push(reserved);
    let seen = effects();
    app::hooks::LOSE_ACK.set(2);
    assert!(matches!(
        owner.advance(&f.blobs),
        Err(Error::Persistence(_))
    ));
    assert!(seen.borrow().is_empty());
    no_new_effect(&f);
    let pending_claim = sample_case(&f, &request, "claimSavedBeforeTokenEntry", false, true);
    let row = &pending_claim.steps.as_ref().unwrap().entries[0];
    assert!(row.claim.is_some() && row.observation.is_none() && row.observation_pending);
    cases.push(pending_claim);
    app::hooks::FAIL_BEFORE_COMMIT.set(3);
    assert!(matches!(
        owner.advance(&f.blobs),
        Err(Error::Persistence(_))
    ));
    assert_eq!(seen.borrow().len(), 1);
    let pending_observation = sample_case(
        &f,
        &request,
        "actualStageObservationNotCommitted",
        false,
        true,
    );
    assert!(pending_observation.steps.as_ref().unwrap().entries[0].observation_pending);
    assert_eq!(
        pending_observation
            .history
            .as_ref()
            .unwrap()
            .observation_count,
        0
    );
    assert!(pending_observation
        .classification
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .any(|e| e.kind == ApplicationRecoveryKind::Staged));
    cases.push(pending_observation);
    owner.request_stop().unwrap();
    owner.advance(&f.blobs).unwrap();
    assert!(owner.advance(&f.blobs).is_err());
    assert_eq!(seen.borrow().len(), 1);
    let stopped = sample_case(
        &f,
        &request,
        "stoppedActualObservationPersisted",
        true,
        true,
    );
    let h = stopped.history.as_ref().unwrap();
    assert_eq!(h.outcome, Some(ApplicationRunOutcome::Stopped));
    assert!(h.stop_requested && h.writer_reconciliation_required);
    let row = &stopped.steps.as_ref().unwrap().entries[0];
    assert!(!row.observation_pending);
    assert_eq!(row.observation.as_ref().unwrap()["entered"], true);
    assert_eq!(row.observation.as_ref().unwrap()["completed"], true);
    cases.push(stopped);
    let saved = ledger::read(&f.service, &request).unwrap().unwrap();
    let first = saved
        .record
        .plan
        .as_ref()
        .unwrap()
        .ordered_refs()
        .next()
        .unwrap();
    let path = blob_path(&f, first);
    let original = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    let missing = sample_case(&f, &request, "missingRetainedMetadataBlob", true, false);
    let inspection = missing.inspection.as_ref().unwrap();
    assert!(!inspection.planned_streams_authenticated);
    assert!(inspection
        .blobs
        .iter()
        .any(|b| b.status == ApplicationReviewBlobStatus::Missing));
    fs::write(path, original).unwrap();
    cases.push(missing);
    drop(owner);
    drop(inputs);
    let reopened = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let core = reopened.begin_execution_lifecycle().unwrap();
    let restarted = read(
        &reopened,
        &core,
        &f.blobs,
        &request,
        "restartedDataOnlyHistory",
        true,
        true,
    );
    assert!(
        restarted
            .history
            .as_ref()
            .unwrap()
            .writer_reconciliation_required
    );
    assert!(app::fixture_inputs(
        &reopened,
        &core,
        &request,
        &f.blobs,
        &VolumeOperationOptions::default()
    )
    .is_err());
    cases.push(restarted);
    cases
}

fn completed_and_unverifiable() -> Vec<Case> {
    let _reset = Reset::new();
    let f = Fixture::new();
    let request = candidate(&f);
    let mut inputs = original(&f, &request);
    let mut owner = inputs.prepare().unwrap();
    reserve(&mut owner, &f, &request);
    complete(&mut owner, &f);
    assert_eq!(
        fs::read(f.source.join("app.txt")).unwrap(),
        b"review candidate content\n"
    );
    assert_eq!(fs::read(f.source.join("new.bin")).unwrap(), [0, 255, 10]);
    let done = sample_case(&f, &request, "completedExchangeAndAdd", true, true);
    assert_eq!(
        done.history.as_ref().unwrap().outcome,
        Some(ApplicationRunOutcome::PrimitiveComplete)
    );
    let kinds = done
        .steps
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .map(|e| e.claim.as_ref().unwrap()["kind"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(kinds, vec!["stageFile", "exchange", "stageFile", "add"]);
    assert_eq!(
        done.classification
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .find(|e| e.path == "new.bin")
            .unwrap()
            .kind,
        ApplicationRecoveryKind::After
    );
    assert_eq!(
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap()
            .application_runs[&request.command_id]
            .lease
            .state,
        execution::LeaseState::Held
    );
    let key = format!("application.step.v1.{}.00000000.claim", request.command_id);
    f.service
        .store
        .commit(
            &key,
            1,
            "wire-old-claim-unverifiable",
            &serde_json::json!({"unverifiableFixture":true}),
            &[],
        )
        .unwrap();
    let broken = sample_case(&f, &request, "olderUnverifiableSlot", false, false);
    let first = &broken.steps.as_ref().unwrap().entries[0];
    assert_eq!(
        first.issues,
        vec![
            ApplicationStepIssue::UnverifiableClaim,
            ApplicationStepIssue::UnverifiableObservation
        ]
    );
    assert!(first.claim.is_none() && first.observation.is_none() && !first.observation_pending);
    assert!(broken.steps.as_ref().unwrap().entries[1..]
        .iter()
        .all(|e| e.issues.is_empty()));
    vec![done, broken]
}
fn completed_parent_displacement() -> Case {
    let _reset = Reset::new();
    let f = Fixture::new();
    let request = custom_candidate(&f, true, "nested/deeper/new.bin");
    let mut inputs = original(&f, &request);
    let mut owner = inputs.prepare().unwrap();
    reserve(&mut owner, &f, &request);
    complete(&mut owner, &f);
    assert!(!f.source.join("app.txt").exists());
    assert_eq!(
        fs::read(f.source.join("nested/deeper/new.bin")).unwrap(),
        [0, 255, 10]
    );
    let result = sample_case(&f, &request, "completedDisplaceAndParents", true, true);
    let rows = &result.steps.as_ref().unwrap().entries;
    assert_eq!(
        rows.iter()
            .map(|e| e.claim.as_ref().unwrap()["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec![
            "displace",
            "createParent",
            "createParent",
            "stageFile",
            "add"
        ]
    );
    for row in rows
        .iter()
        .filter(|e| e.claim.as_ref().unwrap()["kind"] == "createParent")
    {
        let o = row.observation.as_ref().unwrap();
        assert_eq!(o["namespaceReturnedSuccess"], true);
        assert!(!o["openedDirectoryMetadata"].is_null());
        assert_eq!(o["directoryCreationIdentityProven"], false);
    }
    assert_eq!(
        result
            .classification
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .find(|e| e.path == "nested/deeper/new.bin")
            .unwrap()
            .kind,
        ApplicationRecoveryKind::Unknown
    );
    result
}
fn actual_entered_uncertainty() -> Case {
    let _reset = Reset::new();
    let f = Fixture::new();
    let request = candidate(&f);
    let mut inputs = original(&f, &request);
    let mut owner = inputs.prepare().unwrap();
    reserve(&mut owner, &f, &request);
    let seen = effects();
    app::hooks::AFTER.with_borrow_mut(|h| {
        *h = Some(Box::new(|_, _| {
            Err(persist("wire actual post-entry callback failure"))
        }))
    });
    assert!(matches!(
        owner.advance(&f.blobs),
        Err(Error::Persistence(_))
    ));
    app::hooks::AFTER.with_borrow_mut(|h| *h = None);
    assert!(owner.advance(&f.blobs).is_err());
    assert_eq!(seen.borrow().len(), 1);
    let result = sample_case(&f, &request, "enteredCallbackUncertainty", true, true);
    assert_eq!(
        result.history.as_ref().unwrap().outcome,
        Some(ApplicationRunOutcome::ReconciliationRequired)
    );
    assert!(
        result
            .history
            .as_ref()
            .unwrap()
            .writer_reconciliation_required
    );
    let observation = result.steps.as_ref().unwrap().entries[0]
        .observation
        .as_ref()
        .unwrap();
    assert_eq!(observation["entered"], true);
    assert_eq!(observation["completed"], false);
    assert_eq!(observation["callbackReturnedSuccess"], false);
    no_new_effect(&f);
    result
}
#[test]
fn export_actual_private_application_run_core_wire_opt_in() {
    let Some(output) = std::env::var_os("CODESWITCH_APPLICATION_RUN_WIRE_OUTPUT") else {
        return;
    };
    let output = PathBuf::from(output);
    assert!(matches!(
        output.parent().and_then(Path::to_str),
        Some("/tmp" | "/private/tmp")
    ));
    assert!(!output.exists());
    let mut cases = pending_stop_restart();
    cases.extend(completed_and_unverifiable());
    cases.push(completed_parent_displacement());
    cases.push(actual_entered_uncertainty());
    assert_eq!(cases.len(), 11);
    let names = cases
        .iter()
        .map(|c| c.name)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(names.len(), cases.len());
    let envelope = Envelope {
        schema_version: 1,
        provenance: Provenance {
            kind: "privateEncryptedTemporaryCheckout",
            production_apply_available: false,
            restores_owner: false,
            claims_checks_consent_or_quiescence: false,
        },
        cases,
    };
    let mut bytes = serde_json::to_vec_pretty(&envelope).unwrap();
    bytes.push(b'\n');
    assert!(bytes.len() < 2 * 1024 * 1024);
    // Only after every scenario/schema/bound assertion succeeds: one create-new
    // output, actual Rust serde bytes, never replacing an earlier fixture.
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(output)
        .unwrap();
    file.write_all(&bytes).unwrap();
    file.sync_all().unwrap();
}
