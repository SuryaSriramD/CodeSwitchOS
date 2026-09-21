//! Genuine encrypted service provenance and original temporary-checkout effects.
//! No native provider, production Apply admission or restored live owner.
use super::super::application as app;
use super::*;
use app::{ApplicationOwner, ApplicationRunOutcome, ApplicationStepIssue};
use codeswitch_storage::{InventoryDisposition, InventoryRecordKind};
use codeswitch_workspace::{ApplicationEffectKind, ApplicationProgress, ApplicationRecoveryKind};
use std::{cell::RefCell, rc::Rc, sync::mpsc, time::Duration};

struct Reset(super::HookReset);
impl Reset {
    fn new() -> Self {
        let reset = Self(super::HookReset);
        clear();
        reset
    }
}
fn clear() {
    app::hooks::FAIL_BEFORE_COMMIT.set(0);
    app::hooks::LOSE_ACK.set(0);
    app::hooks::FAIL_STOP_BEFORE_COMMIT.set(false);
    app::hooks::LOSE_STOP_ACK.set(false);
    app::hooks::STOP_IDS.with_borrow_mut(Vec::clear);
    app::hooks::EFFECT.with_borrow_mut(|v| *v = None);
    app::hooks::AFTER.with_borrow_mut(|v| *v = None);
    app::hooks::CLASSIFY_FINISH.with_borrow_mut(|v| *v = None);
}
impl Drop for Reset {
    fn drop(&mut self) {
        clear();
    }
}
fn original<'a>(f: &'a Fixture, r: &ApplicationReviewRequest) -> app::ApplicationInputs<'a> {
    app::fixture_inputs(
        &f.service,
        &f.session,
        r,
        &f.blobs,
        &VolumeOperationOptions::default(),
    )
    .unwrap()
}
fn history(f: &Fixture, r: &ApplicationReviewRequest) -> Option<ApplicationRunHistory> {
    f.service
        .integration_candidates()
        .application_run_history(&f.session, r)
        .unwrap()
}
fn reserve(p: &mut ApplicationOwner<'_, '_>, f: &Fixture, r: &ApplicationReviewRequest) {
    for _ in 0..16 {
        p.advance(&f.blobs).unwrap();
        if history(f, r).is_some() {
            return;
        }
    }
    panic!("bounded source publication/reservation did not finish");
}
fn complete(p: &mut ApplicationOwner<'_, '_>, f: &Fixture) {
    for _ in 0..32 {
        if p.advance(&f.blobs).unwrap() == ApplicationProgress::Complete {
            return;
        }
    }
    panic!("bounded original primitive did not complete");
}
fn pages(f: &Fixture, r: &ApplicationReviewRequest) -> ApplicationStepPage {
    f.service
        .integration_candidates()
        .application_run_steps(&f.session, r, 0, &VolumeOperationOptions::default())
        .unwrap()
}
fn effects() -> Rc<RefCell<Vec<(u64, ApplicationEffectKind, bool)>>> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let target = seen.clone();
    app::hooks::EFFECT.with_borrow_mut(|h| {
        *h = Some(Box::new(move |c, gate| {
            target.borrow_mut().push((c.sequence, c.kind, gate));
            Ok(())
        }))
    });
    seen
}
fn blob_path(f: &Fixture, reference: &BlobRef) -> PathBuf {
    f._temp
        .path()
        .join("blobs")
        .join(format!("{}.blob", reference.hash))
}
fn no_new_effect(f: &Fixture) {
    assert_eq!(
        fs::read(f.source.join("app.txt")).unwrap(),
        b"original captured bytes\n"
    );
    assert!(!f.source.join("new.bin").exists());
}

#[test]
fn journal_real_replace_and_add_preserve_unrelated_index_head_and_retained_original() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    fs::write(f.source.join("unrelated.txt"), "user staged content").unwrap();
    let repo = git2::Repository::open(&f.source).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("unrelated.txt")).unwrap();
    index.write().unwrap();
    fs::write(f.source.join("unrelated.txt"), "user unstaged content").unwrap();
    fs::write(f.source.join("untracked.txt"), "untracked").unwrap();
    let index = fs::read(f.source.join(".git/index")).unwrap();
    let head = fs::read(f.source.join(".git/HEAD")).unwrap();
    let mut inputs = original(&f, &r);
    let mut owner = inputs.prepare().unwrap();
    reserve(&mut owner, &f, &r);
    let seen = effects();
    complete(&mut owner, &f);
    let h = history(&f, &r).unwrap();
    assert_eq!(h.outcome, Some(ApplicationRunOutcome::PrimitiveComplete));
    assert_eq!((h.claim_count, h.observation_count, h.revision), (4, 4, 9));
    assert!(!h.can_resume && !h.production_authorized);
    assert_eq!(
        fs::read(f.source.join("app.txt")).unwrap(),
        b"review candidate content\n"
    );
    assert_eq!(fs::read(f.source.join("new.bin")).unwrap(), [0, 255, 10]);
    assert_eq!(fs::read(f.source.join(".git/index")).unwrap(), index);
    assert_eq!(fs::read(f.source.join(".git/HEAD")).unwrap(), head);
    assert_eq!(
        fs::read(f.source.join("unrelated.txt")).unwrap(),
        b"user unstaged content"
    );
    assert_eq!(
        fs::read(f.source.join("untracked.txt")).unwrap(),
        b"untracked"
    );
    let page = pages(&f, &r);
    assert_eq!(page.entries.len(), 4);
    assert!(page
        .entries
        .iter()
        .all(|e| e.issues.is_empty() && e.observation.is_some()));
    let retained = page.entries[1].claim.as_ref().unwrap()["retainedName"]
        .as_str()
        .unwrap();
    assert_eq!(
        fs::read(f.source.join(retained)).unwrap(),
        b"original captured bytes\n"
    );
    assert_eq!(
        seen.borrow()
            .iter()
            .map(|(_, k, g)| (*k, *g))
            .collect::<Vec<_>>(),
        vec![
            (ApplicationEffectKind::StageFile, false),
            (ApplicationEffectKind::Exchange, true),
            (ApplicationEffectKind::StageFile, false),
            (ApplicationEffectKind::Add, true)
        ]
    );
    let before = seen.borrow().clone();
    assert_eq!(
        owner.advance(&f.blobs).unwrap(),
        ApplicationProgress::Complete
    );
    assert_eq!(*seen.borrow(), before);
    let state = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    assert_eq!(
        state.application_runs[&r.command_id].lease.state,
        execution::LeaseState::Held
    );
    let classified = f
        .service
        .integration_candidates()
        .classify_application_run(&f.session, &r, &f.blobs, &VolumeOperationOptions::default())
        .unwrap();
    assert!(!classified.can_resume && !classified.proves_effect_execution);
    assert_eq!(
        classified
            .entries
            .iter()
            .find(|e| e.path == "new.bin")
            .unwrap()
            .kind,
        ApplicationRecoveryKind::After
    );
}

#[test]
fn journal_before_claim_failure_is_atomic_and_same_owner_retries_original_transaction() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    let before = f
        .service
        .store
        .project_deletion_inventory(&r.project_id.to_string())
        .unwrap();
    app::hooks::FAIL_BEFORE_COMMIT.set(2);
    let seen = effects();
    assert!(matches!(p.advance(&f.blobs), Err(Error::Persistence(_))));
    assert_eq!(history(&f, &r).unwrap().revision, 1);
    assert!(seen.borrow().is_empty());
    no_new_effect(&f);
    assert!(f
        .service
        .store
        .load_command_evidence(
            &format!("application.journal.v1.{}", r.command_id),
            &format!("application-journal:{}:000000002", r.command_id)
        )
        .unwrap()
        .is_none());
    let after = f
        .service
        .store
        .project_deletion_inventory(&r.project_id.to_string())
        .unwrap();
    assert_eq!(json(&before).unwrap(), json(&after).unwrap());
    complete(&mut p, &f);
    assert_eq!(seen.borrow().len(), 4);
}
#[test]
fn journal_lost_claim_ack_retries_once_without_replacing_or_replaying_token() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    let seen = effects();
    app::hooks::LOSE_ACK.set(2);
    assert!(matches!(p.advance(&f.blobs), Err(Error::Persistence(_))));
    assert_eq!(
        (
            history(&f, &r).unwrap().claim_count,
            history(&f, &r).unwrap().observation_count
        ),
        (1, 0)
    );
    assert!(seen.borrow().is_empty());
    no_new_effect(&f);
    let proof = f
        .service
        .store
        .load_command_evidence(
            &format!("application.journal.v1.{}", r.command_id),
            &format!("application-journal:{}:000000002", r.command_id),
        )
        .unwrap()
        .unwrap();
    complete(&mut p, &f);
    assert_eq!(seen.borrow().len(), 4);
    let again = f
        .service
        .store
        .load_command_evidence(
            &format!("application.journal.v1.{}", r.command_id),
            &format!("application-journal:{}:000000002", r.command_id),
        )
        .unwrap()
        .unwrap();
    assert_eq!(proof, again);
}
#[test]
fn journal_lost_namespace_observation_ack_after_stop_never_replays_entered_exchange() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    let seen = effects();
    p.advance(&f.blobs).unwrap();
    app::hooks::LOSE_ACK.set(5);
    assert!(matches!(p.advance(&f.blobs), Err(Error::Persistence(_))));
    assert_eq!(
        fs::read(f.source.join("app.txt")).unwrap(),
        b"review candidate content\n"
    );
    let before = pages(&f, &r);
    assert_eq!(before.entries.len(), 2);
    p.request_stop().unwrap();
    p.advance(&f.blobs).unwrap();
    assert_eq!(json(&pages(&f, &r)).unwrap(), json(&before).unwrap());
    assert_eq!(seen.borrow().len(), 2);
    assert!(p.advance(&f.blobs).is_err());
    assert_eq!(seen.borrow().len(), 2);
    assert!(!f.source.join("new.bin").exists());
    let h = history(&f, &r).unwrap();
    assert!(h.stop_requested && h.writer_reconciliation_required);
    assert_eq!(h.outcome, Some(ApplicationRunOutcome::Stopped));
}
#[test]
fn journal_lost_reservation_ack_precedes_stop_and_missing_source_blob() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    app::hooks::LOSE_ACK.set(1);
    for _ in 0..16 {
        if p.advance(&f.blobs).is_err() {
            break;
        }
    }
    assert_eq!(history(&f, &r).unwrap().revision, 1);
    let review = ledger::read(&f.service, &r).unwrap().unwrap();
    let path = blob_path(&f, &review.record.capture_chunks[0]);
    let bytes = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    p.stop_token().cancel();
    assert_eq!(p.advance(&f.blobs).unwrap(), ApplicationProgress::Prepared);
    assert!(p.advance(&f.blobs).is_err());
    no_new_effect(&f);
    assert_eq!(history(&f, &r).unwrap().claim_count, 0);
    fs::write(path, bytes).unwrap();
}
#[test]
fn journal_fresh_reservation_requires_all_original_source_and_planned_bytes() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    loop {
        p.advance(&f.blobs).unwrap();
        if ledger::read(&f.service, &r)
            .unwrap()
            .unwrap()
            .record
            .revision
            == 3
        {
            break;
        }
    }
    let review = ledger::read(&f.service, &r).unwrap().unwrap();
    let refs = [
        review.record.capture_chunks[0].clone(),
        review
            .record
            .plan
            .as_ref()
            .unwrap()
            .ordered_refs()
            .next()
            .unwrap()
            .clone(),
    ];
    for reference in refs {
        let path = blob_path(&f, &reference);
        let bytes = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(p.advance(&f.blobs).is_err());
        assert!(history(&f, &r).is_none());
        no_new_effect(&f);
        fs::write(path, bytes).unwrap();
    }
    reserve(&mut p, &f, &r);
    complete(&mut p, &f);
}
#[test]
fn journal_stop_before_new_claim_fences_writer_without_mutating_checkout() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    p.request_stop().unwrap();
    assert!(p.advance(&f.blobs).is_err());
    no_new_effect(&f);
    let h = history(&f, &r).unwrap();
    assert_eq!(h.claim_count, 0);
    assert!(h.stop_requested && h.writer_reconciliation_required);
}
#[test]
fn journal_stop_at_preentry_boundary_keeps_claim_unentered_and_unreleased() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    let stop = p.stop_token();
    app::hooks::EFFECT.with_borrow_mut(|h| {
        *h = Some(Box::new(move |_, gate| {
            assert!(!gate);
            stop.cancel();
            Ok(())
        }))
    });
    assert!(p.advance(&f.blobs).is_err());
    no_new_effect(&f);
    let h = history(&f, &r).unwrap();
    assert_eq!((h.claim_count, h.observation_count), (1, 0));
    assert_eq!(
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap()
            .application_runs[&r.command_id]
            .lease
            .state,
        execution::LeaseState::Held
    );
}
#[test]
fn journal_stop_transaction_retries_exact_identity_before_commit_and_after_lost_ack() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    app::hooks::FAIL_STOP_BEFORE_COMMIT.set(true);
    assert!(matches!(p.request_stop(), Err(Error::Persistence(_))));
    assert!(p.stop_token().is_cancelled());
    let ids = app::hooks::STOP_IDS.with_borrow(Clone::clone);
    assert_eq!(ids.len(), 1);
    assert!(f
        .service
        .store
        .load_projection("application.execution.stop.v1")
        .unwrap()
        .is_none());
    app::hooks::LOSE_STOP_ACK.set(true);
    assert!(matches!(p.request_stop(), Err(Error::Persistence(_))));
    let proof = f
        .service
        .store
        .load_command_evidence(
            "application.execution.stop.v1",
            &format!("application-stop:{}", ids[0]),
        )
        .unwrap()
        .unwrap();
    p.request_stop().unwrap();
    assert_eq!(app::hooks::STOP_IDS.with_borrow(Clone::clone), ids);
    let again = f
        .service
        .store
        .load_command_evidence(
            "application.execution.stop.v1",
            &format!("application-stop:{}", ids[0]),
        )
        .unwrap()
        .unwrap();
    assert_eq!(proof, again);
    assert!(history(&f, &r).unwrap().stop_requested);
    no_new_effect(&f);
}
#[test]
fn journal_stage_io_has_no_dispatch_lock_but_namespace_entry_retains_real_gate() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    // Opening a Store also acquires the gate. Complete that setup before the
    // callback so only the actual contender acquisition is inside the probe.
    let mut connections = (0..4)
        .map(|_| Store::open(&f.database, &KEY).unwrap())
        .collect::<std::collections::VecDeque<_>>();
    let threads = Rc::new(RefCell::new(Vec::new()));
    let pending = threads.clone();
    app::hooks::EFFECT.with_borrow_mut(|h| {
        *h = Some(Box::new(move |c, held| {
            let (started, ready) = mpsc::channel();
            let (done, finished) = mpsc::channel();
            let store = connections.pop_front().unwrap();
            let sequence = c.sequence;
            let task = std::thread::spawn(move || {
                started.send(()).unwrap();
                let gate = store.dispatch_guard().unwrap();
                store
                    .commit_with_updates_with_dispatch(
                        &gate,
                        &format!("journal-probe-{sequence}"),
                        0,
                        &format!("probe-{sequence}"),
                        &serde_json::json!({"probe":true}),
                        &[],
                        &[],
                        &[],
                    )
                    .unwrap();
                done.send(()).unwrap();
            });
            ready.recv_timeout(Duration::from_secs(5)).unwrap();
            if held {
                assert!(finished.recv_timeout(Duration::from_millis(25)).is_err());
                pending.borrow_mut().push((task, finished));
            } else {
                finished.recv_timeout(Duration::from_secs(5)).unwrap();
                task.join().unwrap();
            }
            Ok(())
        }))
    });
    complete(&mut p, &f);
    for (task, receiver) in threads.borrow_mut().drain(..) {
        receiver.recv_timeout(Duration::from_secs(5)).unwrap();
        task.join().unwrap();
    }
}
#[test]
fn journal_plan_revocation_after_staging_prevents_namespace_install() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    p.advance(&f.blobs).unwrap();
    assert_eq!(history(&f, &r).unwrap().observation_count, 1);
    stop_plan(&f, &r);
    assert!(p.advance(&f.blobs).is_err());
    no_new_effect(&f);
    assert_eq!(history(&f, &r).unwrap().claim_count, 1);
    let classified = f
        .service
        .integration_candidates()
        .classify_application_run(&f.session, &r, &f.blobs, &VolumeOperationOptions::default())
        .unwrap();
    assert!(classified
        .entries
        .iter()
        .any(|e| e.kind == ApplicationRecoveryKind::Staged));
}
#[test]
fn journal_original_destination_drift_never_overwrites_user_edit() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    p.advance(&f.blobs).unwrap();
    fs::write(f.source.join("app.txt"), b"later user edit").unwrap();
    assert!(p.advance(&f.blobs).is_err());
    assert_eq!(
        fs::read(f.source.join("app.txt")).unwrap(),
        b"later user edit"
    );
    assert!(!f.source.join("new.bin").exists());
    assert_eq!(history(&f, &r).unwrap().claim_count, 1);
}
#[test]
fn journal_entered_callback_uncertainty_persists_actual_observation_and_cannot_replay() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    let seen = effects();
    app::hooks::AFTER.with_borrow_mut(|h| {
        *h = Some(Box::new(|_, _| {
            Err(persist("actual post-entry fixture failure"))
        }))
    });
    assert!(matches!(p.advance(&f.blobs), Err(Error::Persistence(_))));
    let h = history(&f, &r).unwrap();
    assert_eq!((h.claim_count, h.observation_count), (1, 1));
    assert!(h.writer_reconciliation_required);
    assert_eq!(
        h.outcome,
        Some(ApplicationRunOutcome::ReconciliationRequired)
    );
    let observation = pages(&f, &r).entries[0].observation.clone().unwrap();
    assert_eq!(observation["entered"], true);
    assert_eq!(observation["completed"], false);
    app::hooks::AFTER.with_borrow_mut(|h| *h = None);
    assert!(p.advance(&f.blobs).is_err());
    assert_eq!(seen.borrow().len(), 1);
    no_new_effect(&f);
}
#[test]
fn journal_restart_after_actual_effect_has_history_only_and_retains_unknown_writer() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    p.advance(&f.blobs).unwrap();
    drop(p);
    drop(i);
    let reopened = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let core = reopened.begin_execution_lifecycle().unwrap();
    let h = reopened
        .integration_candidates()
        .application_run_history(&core, &r)
        .unwrap()
        .unwrap();
    assert_eq!((h.claim_count, h.observation_count), (1, 1));
    assert!(h.writer_reconciliation_required && h.stop_requested && !h.can_resume);
    assert_eq!(h.outcome, None);
    let inspection = reopened
        .integration_candidates()
        .inspect_application_run(&core, &r, &f.blobs, &VolumeOperationOptions::default())
        .unwrap();
    assert!(!inspection.owner_available && inspection.planned_streams_authenticated);
    assert!(app::fixture_inputs(
        &reopened,
        &core,
        &r,
        &f.blobs,
        &VolumeOperationOptions::default()
    )
    .is_err());
    no_new_effect(&f);
}
#[test]
fn journal_core_replacement_blocks_unentered_claim_after_original_ack_recovery() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    app::hooks::LOSE_ACK.set(2);
    assert!(p.advance(&f.blobs).is_err());
    let core = f.service.begin_execution_lifecycle().unwrap();
    assert!(p.advance(&f.blobs).is_err());
    no_new_effect(&f);
    let h = f
        .service
        .integration_candidates()
        .application_run_history(&core, &r)
        .unwrap()
        .unwrap();
    assert_eq!((h.claim_count, h.observation_count), (1, 0));
    assert!(h.writer_reconciliation_required);
}
#[test]
fn journal_tampered_older_step_is_explicit_while_head_and_later_receipts_remain() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    complete(&mut p, &f);
    let key = format!("application.step.v1.{}.{:08}.claim", r.command_id, 0);
    f.service
        .store
        .commit(
            &key,
            1,
            "tamper-old-claim",
            &serde_json::json!({"malformed":true}),
            &[],
        )
        .unwrap();
    let page = pages(&f, &r);
    assert!(page.entries[0].claim.is_none());
    assert!(page.entries[0].observation.is_none());
    assert_eq!(
        page.entries[0].issues,
        vec![
            ApplicationStepIssue::UnverifiableClaim,
            ApplicationStepIssue::UnverifiableObservation
        ]
    );
    assert!(page.entries[1..].iter().all(|e| e.issues.is_empty()));
    assert!(f
        .service
        .integration_candidates()
        .classify_application_run(&f.session, &r, &f.blobs, &VolumeOperationOptions::default())
        .is_err());
    assert!(f
        .service
        .integration_candidates()
        .application_run_steps(&f.session, &r, 5, &VolumeOperationOptions::default())
        .is_err());
}
#[test]
fn journal_origin_and_current_step_authentication_rejects_shaped_replacement() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    let key = format!("application.origin.v1.{}", r.command_id);
    let old = f.service.store.load_projection(&key).unwrap().unwrap();
    let mut fake = old.value;
    fake["manifestDigest"] = serde_json::json!("f".repeat(64));
    f.service
        .store
        .commit(&key, old.revision, "tamper-origin", &fake, &[])
        .unwrap();
    assert!(f
        .service
        .integration_candidates()
        .application_run_history(&f.session, &r)
        .is_err());
    assert!(p.advance(&f.blobs).is_err());
    no_new_effect(&f);
}
#[test]
fn journal_project_inventory_contains_direct_review_refs_but_global_writer_is_application_owned() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    p.advance(&f.blobs).unwrap();
    let v = f
        .service
        .store
        .project_deletion_inventory(&r.project_id.to_string())
        .unwrap();
    let head = format!("application.journal.v1.{}", r.command_id);
    let source = ledger::read(&f.service, &r).unwrap().unwrap();
    for id in [
        &head,
        &format!("application.origin.v1.{}", r.command_id),
        &format!("application.step.v1.{}.00000000.claim", r.command_id),
        &format!("application.step.v1.{}.00000000.observation", r.command_id),
    ] {
        let row = v
            .records
            .iter()
            .find(|x| x.kind == InventoryRecordKind::Projection && x.id == *id)
            .unwrap();
        assert_eq!(row.disposition, InventoryDisposition::ProjectExclusive);
    }
    let shared = v
        .records
        .iter()
        .find(|x| x.kind == InventoryRecordKind::Projection && x.id == execution::KEY)
        .unwrap();
    assert_eq!(shared.disposition, InventoryDisposition::Application);
    for b in source
        .record
        .capture_chunks
        .iter()
        .chain(std::iter::once(&source.record.candidate.frozen_record))
        .chain(source.record.plan.as_ref().unwrap().ordered_refs())
    {
        assert!(v
            .resources
            .iter()
            .any(|x| x.resource == codeswitch_storage::InventoryResource::blob(b)));
    }
    let proof = f
        .service
        .store
        .load_command_evidence(
            &head,
            &format!("application-journal:{}:000000002", r.command_id),
        )
        .unwrap()
        .unwrap();
    for event in proof.events {
        let row = v
            .records
            .iter()
            .find(|x| x.kind == InventoryRecordKind::Event && x.id == event.sequence.to_string())
            .unwrap();
        assert_eq!(
            row.disposition,
            if event.kind == "applicationClaimed" {
                InventoryDisposition::ProjectExclusive
            } else {
                InventoryDisposition::Application
            }
        );
    }
}

fn custom_candidate(f: &Fixture, remove: bool, added_path: &str) -> ApplicationReviewRequest {
    let artifacts: Vec<WorkerArtifactRecord> = (0..2)
        .map(|i| {
            let job = f.create(i);
            let fake = f.fake(job.job_id);
            let mut result = None;
            f.service
                .assignment_workspaces()
                .with_prepared_backends(
                    &f.session,
                    job.job_id,
                    &f.blobs,
                    &VolumeOperationOptions::default(),
                    (fake.clone(), fake.clone(), fake),
                    |workspace| {
                        if i == 0 {
                            if remove {
                                fs::remove_file(workspace.root().join("app.txt")).unwrap();
                            } else {
                                fs::write(
                                    workspace.root().join("app.txt"),
                                    b"review candidate content\n",
                                )
                                .unwrap();
                            }
                        } else {
                            let path = workspace.root().join(added_path);
                            fs::create_dir_all(path.parent().unwrap()).unwrap();
                            fs::write(path, [0, 255, 10]).unwrap();
                        }
                        let c = f.command(workspace, job.job_id, &format!("review-output-{i}"));
                        let mut owner = f.service.worker_artifacts().owner(
                            &f.session,
                            &c,
                            workspace,
                            &f.blobs,
                            &VolumeOperationOptions::default(),
                        )?;
                        result = Some(finish(&mut owner).record);
                        Ok(())
                    },
                )
                .unwrap();
            result.unwrap()
        })
        .collect();
    let team = PlanRegistry::new(&f.service.store)
        .snapshot(artifacts[0].source.job.team_id)
        .unwrap()
        .unwrap();
    let approved = team.approved.unwrap();
    let r = IntegrationCandidateRequest {
        command_id: Uuid::new_v4(),
        selection: f.requests[0].selection.clone(),
        expected_project_revision: f
            .service
            .project_catalog(&f.session)
            .unwrap()
            .project_revision,
        expected_team_revision: team.revision,
        approved_plan_revision: approved.revision,
        approved_plan_hash: approved.content_hash,
        artifacts: std::array::from_fn(|i| IntegrationArtifactPin {
            assignment_id: artifacts[i].source.job.request.assignment_id,
            assignment_generation: artifacts[i].source.job.request.assignment_generation,
            artifact: ArtifactCheckPin::from_record(&artifacts[i]),
        }),
    };
    let receipt = match f
        .service
        .integration_candidates()
        .prepare_user(&f.session, &r, &VolumeCancellation::default())
        .unwrap()
    {
        IntegrationCandidatePreparation::Prepared(mut p) => p.publish(&f.blobs).unwrap(),
        _ => panic!("fresh candidate"),
    };
    ApplicationReviewRequest {
        command_id: Uuid::new_v4(),
        project_id: r.selection.expected_project_id,
        candidate_id: r.command_id,
        expected_revision: 1,
        expected_merge_digest: receipt.record.merge_digest,
    }
}

#[test]
fn journal_real_parent_creation_and_displacement_retain_actual_before_content() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = custom_candidate(&f, true, "nested/deeper/new.bin");
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    let seen = effects();
    complete(&mut p, &f);
    assert!(!f.source.join("app.txt").exists());
    assert_eq!(
        fs::read(f.source.join("nested/deeper/new.bin")).unwrap(),
        [0, 255, 10]
    );
    let page = pages(&f, &r);
    assert_eq!(page.entries.len(), 5);
    let retained = page.entries[0].claim.as_ref().unwrap()["retainedName"]
        .as_str()
        .unwrap();
    assert_eq!(
        fs::read(f.source.join(retained)).unwrap(),
        b"original captured bytes\n"
    );
    assert_eq!(
        seen.borrow().iter().map(|(_, k, _)| *k).collect::<Vec<_>>(),
        vec![
            ApplicationEffectKind::Displace,
            ApplicationEffectKind::CreateParent,
            ApplicationEffectKind::CreateParent,
            ApplicationEffectKind::StageFile,
            ApplicationEffectKind::Add
        ]
    );
    for entry in page
        .entries
        .iter()
        .filter(|e| e.claim.as_ref().unwrap()["kind"] == "createParent")
    {
        let observation = entry.observation.as_ref().unwrap();
        assert_eq!(observation["namespaceReturnedSuccess"], true);
        assert_eq!(observation["directoryCreationIdentityProven"], false);
        assert!(!observation["openedDirectory"].is_null());
    }
    let classified = f
        .service
        .integration_candidates()
        .classify_application_run(&f.session, &r, &f.blobs, &VolumeOperationOptions::default())
        .unwrap();
    assert_eq!(
        classified
            .entries
            .iter()
            .find(|e| e.path == "nested/deeper/new.bin")
            .unwrap()
            .kind,
        ApplicationRecoveryKind::Unknown
    );
    assert!(!classified.can_resume && !classified.proves_effect_execution);
}
#[test]
fn journal_valid_quote_heavy_path_has_bounded_real_claim_and_observation_records() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let name = format!("{}file.bin", "\"".repeat(180));
    let r = custom_candidate(&f, false, &name);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    complete(&mut p, &f);
    assert_eq!(fs::read(f.source.join(&name)).unwrap(), [0, 255, 10]);
    let page = pages(&f, &r);
    assert!(page
        .entries
        .iter()
        .any(|e| e.claim.as_ref().unwrap()["path"] == name));
    for entry in page.entries {
        for value in [entry.claim, entry.observation].into_iter().flatten() {
            assert!(serde_json::to_vec(&value).unwrap().len() < 64 * 1024);
        }
    }
}
#[test]
fn journal_lost_intent_ack_cannot_admit_sample_after_plan_stop_or_restore_owner() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    hooks::SAMPLES.set(0);
    hooks::LOSE_ACK.set(1);
    assert!(matches!(i.prepare(), Err(Error::Persistence(_))));
    assert_eq!(hooks::SAMPLES.get(), 0);
    stop_plan(&f, &r);
    assert!(i.prepare().is_err());
    assert_eq!(hooks::SAMPLES.get(), 0);
    assert!(history(&f, &r).is_none());
    assert!(app::fixture_inputs(
        &f.service,
        &f.session,
        &r,
        &f.blobs,
        &VolumeOperationOptions::default()
    )
    .is_err());
    no_new_effect(&f);
}
#[test]
fn journal_read_only_inspection_reports_missing_data_without_restoring_effect_handles() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    drop(p);
    drop(i);
    let saved = ledger::read(&f.service, &r).unwrap().unwrap();
    let first = saved
        .record
        .plan
        .as_ref()
        .unwrap()
        .ordered_refs()
        .next()
        .unwrap();
    let path = blob_path(&f, first);
    let bytes = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    let inspection = f
        .service
        .integration_candidates()
        .inspect_application_run(&f.session, &r, &f.blobs, &VolumeOperationOptions::default())
        .unwrap();
    assert!(!inspection.owner_available && !inspection.planned_streams_authenticated);
    assert!(inspection
        .blobs
        .iter()
        .any(|b| b.status == ApplicationReviewBlobStatus::Missing));
    assert!(app::fixture_inputs(
        &f.service,
        &f.session,
        &r,
        &f.blobs,
        &VolumeOperationOptions::default()
    )
    .is_err());
    no_new_effect(&f);
    fs::write(path, bytes).unwrap();
}

#[test]
fn journal_uncommitted_actual_observation_after_same_owner_stop_keeps_exact_facts_once() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    let seen = effects();
    app::hooks::FAIL_BEFORE_COMMIT.set(3);
    assert!(matches!(p.advance(&f.blobs), Err(Error::Persistence(_))));
    assert_eq!(seen.borrow().len(), 1);
    let h = history(&f, &r).unwrap();
    assert_eq!((h.claim_count, h.observation_count), (1, 0));
    p.request_stop().unwrap();
    p.advance(&f.blobs).unwrap();
    assert_eq!(seen.borrow().len(), 1);
    let h = history(&f, &r).unwrap();
    assert_eq!((h.claim_count, h.observation_count), (1, 1));
    assert!(h.stop_requested && h.writer_reconciliation_required);
    let observation = pages(&f, &r).entries[0].observation.clone().unwrap();
    assert_eq!(observation["entered"], true);
    assert_eq!(observation["completed"], true);
    assert!(p.advance(&f.blobs).is_err());
    assert_eq!(seen.borrow().len(), 1);
    assert_eq!(
        pages(&f, &r).entries[0].observation.as_ref(),
        Some(&observation)
    );
    no_new_effect(&f);
}
#[test]
fn journal_uncommitted_observation_cannot_use_old_core_after_restart() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    let seen = effects();
    app::hooks::FAIL_BEFORE_COMMIT.set(3);
    assert!(matches!(p.advance(&f.blobs), Err(Error::Persistence(_))));
    let core = f.service.begin_execution_lifecycle().unwrap();
    assert!(matches!(p.advance(&f.blobs), Err(Error::InvalidState(_))));
    assert_eq!(seen.borrow().len(), 1);
    let h = f
        .service
        .integration_candidates()
        .application_run_history(&core, &r)
        .unwrap()
        .unwrap();
    assert_eq!((h.claim_count, h.observation_count), (1, 0));
    assert!(h.writer_reconciliation_required);
    no_new_effect(&f);
}
#[test]
fn journal_uncommitted_observation_survives_plan_revocation_without_new_input_authority() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut i = original(&f, &r);
    let mut p = i.prepare().unwrap();
    reserve(&mut p, &f, &r);
    let seen = effects();
    app::hooks::FAIL_BEFORE_COMMIT.set(3);
    assert!(matches!(p.advance(&f.blobs), Err(Error::Persistence(_))));
    stop_plan(&f, &r);
    p.advance(&f.blobs).unwrap();
    assert_eq!(history(&f, &r).unwrap().observation_count, 1);
    assert!(p.advance(&f.blobs).is_err());
    assert_eq!(seen.borrow().len(), 1);
    no_new_effect(&f);
}

#[test]
fn journal_added_file_staging_is_recognized_after_restart_without_resuming_or_writing() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut inputs = original(&f, &r);
    let mut owner = inputs.prepare().unwrap();
    reserve(&mut owner, &f, &r);
    for _ in 0..3 {
        owner.advance(&f.blobs).unwrap();
    }
    assert_eq!(history(&f, &r).unwrap().observation_count, 3);
    let staged_name = pages(&f, &r).entries[2].claim.as_ref().unwrap()["retainedName"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(!f.source.join("new.bin").exists());
    assert_eq!(fs::read(f.source.join(&staged_name)).unwrap(), [0, 255, 10]);
    drop(owner);
    drop(inputs);
    let reopened = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let session = reopened.begin_execution_lifecycle().unwrap();
    let before = json(&ExecutionAuthority::new(&reopened.store).snapshot().unwrap()).unwrap();
    let index = fs::read(f.source.join(".git/index")).ok();
    let head = fs::read(f.source.join(".git/HEAD")).unwrap();
    let classified = reopened
        .integration_candidates()
        .classify_application_run(&session, &r, &f.blobs, &VolumeOperationOptions::default())
        .unwrap();
    let added = classified
        .entries
        .iter()
        .find(|e| e.path == "new.bin")
        .unwrap();
    assert_eq!(added.kind, ApplicationRecoveryKind::Staged);
    assert!(added.target.is_none() && added.retained.is_some());
    assert!(!classified.can_resume && !classified.proves_effect_execution);
    assert_eq!(
        json(&ExecutionAuthority::new(&reopened.store).snapshot().unwrap()).unwrap(),
        before
    );
    assert_eq!(fs::read(f.source.join(".git/index")).ok(), index);
    assert_eq!(fs::read(f.source.join(".git/HEAD")).unwrap(), head);
    assert_eq!(fs::read(f.source.join(staged_name)).unwrap(), [0, 255, 10]);
    assert!(!f.source.join("new.bin").exists());
    let saved = reopened
        .integration_candidates()
        .application_run_history(&session, &r)
        .unwrap()
        .unwrap();
    assert_eq!((saved.claim_count, saved.observation_count), (3, 3));
    assert!(saved.writer_reconciliation_required && saved.stop_requested);
    assert!(!saved.can_resume && !saved.production_authorized);
}

#[test]
fn journal_added_file_same_bytes_on_replacement_inode_are_diverged_and_preserved() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut inputs = original(&f, &r);
    let mut owner = inputs.prepare().unwrap();
    reserve(&mut owner, &f, &r);
    complete(&mut owner, &f);
    let before = json(&history(&f, &r).unwrap()).unwrap();
    fs::rename(f.source.join("new.bin"), f.source.join("user-kept.bin")).unwrap();
    fs::write(f.source.join("new.bin"), [0, 255, 10]).unwrap();
    let classified = f
        .service
        .integration_candidates()
        .classify_application_run(&f.session, &r, &f.blobs, &VolumeOperationOptions::default())
        .unwrap();
    assert_eq!(
        classified
            .entries
            .iter()
            .find(|e| e.path == "new.bin")
            .unwrap()
            .kind,
        ApplicationRecoveryKind::Diverged
    );
    assert!(!classified.can_resume && !classified.proves_effect_execution);
    assert_eq!(json(&history(&f, &r).unwrap()).unwrap(), before);
    assert_eq!(fs::read(f.source.join("new.bin")).unwrap(), [0, 255, 10]);
    assert_eq!(
        fs::read(f.source.join("user-kept.bin")).unwrap(),
        [0, 255, 10]
    );
}

#[test]
fn journal_uncommitted_added_file_stage_observation_stays_unknown_until_exact_ack() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut inputs = original(&f, &r);
    let mut owner = inputs.prepare().unwrap();
    reserve(&mut owner, &f, &r);
    owner.advance(&f.blobs).unwrap();
    owner.advance(&f.blobs).unwrap();
    app::hooks::FAIL_BEFORE_COMMIT.set(7);
    assert!(owner.advance(&f.blobs).is_err());
    assert_eq!(
        (
            history(&f, &r).unwrap().claim_count,
            history(&f, &r).unwrap().observation_count
        ),
        (3, 2)
    );
    let classified = f
        .service
        .integration_candidates()
        .classify_application_run(&f.session, &r, &f.blobs, &VolumeOperationOptions::default())
        .unwrap();
    let added = classified
        .entries
        .iter()
        .find(|e| e.path == "new.bin")
        .unwrap();
    assert_eq!(added.kind, ApplicationRecoveryKind::Unknown);
    assert!(added.target.is_none() && added.retained.is_some());
    owner.advance(&f.blobs).unwrap();
    let classified = f
        .service
        .integration_candidates()
        .classify_application_run(&f.session, &r, &f.blobs, &VolumeOperationOptions::default())
        .unwrap();
    assert_eq!(
        classified
            .entries
            .iter()
            .find(|e| e.path == "new.bin")
            .unwrap()
            .kind,
        ApplicationRecoveryKind::Staged
    );
    assert_eq!(history(&f, &r).unwrap().claim_count, 3);
    assert!(!f.source.join("new.bin").exists());
}

#[test]
fn journal_uncommitted_add_observation_cannot_be_inferred_from_matching_target() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut inputs = original(&f, &r);
    let mut owner = inputs.prepare().unwrap();
    reserve(&mut owner, &f, &r);
    for _ in 0..3 {
        owner.advance(&f.blobs).unwrap();
    }
    app::hooks::FAIL_BEFORE_COMMIT.set(9);
    assert!(owner.advance(&f.blobs).is_err());
    assert_eq!(fs::read(f.source.join("new.bin")).unwrap(), [0, 255, 10]);
    let classified = f
        .service
        .integration_candidates()
        .classify_application_run(&f.session, &r, &f.blobs, &VolumeOperationOptions::default())
        .unwrap();
    assert_eq!(
        classified
            .entries
            .iter()
            .find(|e| e.path == "new.bin")
            .unwrap()
            .kind,
        ApplicationRecoveryKind::Unknown
    );
    owner.advance(&f.blobs).unwrap();
    let classified = f
        .service
        .integration_candidates()
        .classify_application_run(&f.session, &r, &f.blobs, &VolumeOperationOptions::default())
        .unwrap();
    assert_eq!(
        classified
            .entries
            .iter()
            .find(|e| e.path == "new.bin")
            .unwrap()
            .kind,
        ApplicationRecoveryKind::After
    );
    assert_eq!(
        (
            history(&f, &r).unwrap().claim_count,
            history(&f, &r).unwrap().observation_count
        ),
        (4, 4)
    );
}

#[test]
fn journal_classification_refuses_genuine_progress_after_its_filesystem_sample() {
    let _reset = Reset::new();
    let f = Fixture::new();
    let r = candidate(&f);
    let mut inputs = original(&f, &r);
    let mut owner = inputs.prepare().unwrap();
    reserve(&mut owner, &f, &r);
    for _ in 0..3 {
        owner.advance(&f.blobs).unwrap();
    }
    let (sampled_tx, sampled_rx) = mpsc::channel();
    let (continue_tx, continue_rx) = mpsc::channel();
    std::thread::scope(|threads| {
        let reader = threads.spawn(|| {
            let _reset = Reset::new();
            app::hooks::CLASSIFY_FINISH.with_borrow_mut(|hook| {
                *hook = Some(Box::new(move || {
                    sampled_tx.send(()).unwrap();
                    continue_rx.recv_timeout(Duration::from_secs(20)).unwrap();
                    Ok(())
                }));
            });
            f.service.integration_candidates().classify_application_run(
                &f.session,
                &r,
                &f.blobs,
                &VolumeOperationOptions::default(),
            )
        });
        sampled_rx.recv_timeout(Duration::from_secs(20)).unwrap();
        let advanced = owner.advance(&f.blobs);
        continue_tx.send(()).unwrap();
        advanced.unwrap();
        assert!(reader.join().unwrap().is_err());
    });
    assert_eq!(history(&f, &r).unwrap().observation_count, 4);
    assert_eq!(fs::read(f.source.join("new.bin")).unwrap(), [0, 255, 10]);
}

// Opt-in audit exporter; never a production mutation or restored-owner entry.
#[path = "integration_application_wire_tests.rs"]
mod wire_tests;
