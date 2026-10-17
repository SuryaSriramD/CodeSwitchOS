//! Actual encrypted plan/context/admission services; synthetic observations only.
//! No runner/provider is started and no persisted evidence creates a live owner.
use super::*;
use crate::{
    admission::{AdmissionSetting, AdmittedAttempt, ProjectAdmissionPolicy},
    plans::PlanOperation,
    service::{
        projects::{OpenProjectRequest, ProjectOpenOperation},
        CoordinatorService,
    },
    supervisor_instructions::tests::Fixture,
};
use codeswitch_providers::{ChargeExposure, ProviderKind};
use codeswitch_storage::{CommitInventory, InventoryDisposition, InventoryRecordKind};
use std::{cell::Cell, collections::BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Normal,
    Legacy,
    BeforeCall,
    LostAck,
    StaleGuard,
    InvalidInventory,
}
thread_local! { static MODE: Cell<Mode> = const { Cell::new(Mode::Normal) }; }
struct ScopedMode;
impl ScopedMode {
    fn new(mode: Mode) -> Self {
        assert!(MODE.replace(mode) == Mode::Normal);
        Self
    }
}
impl Drop for ScopedMode {
    fn drop(&mut self) {
        MODE.set(Mode::Normal);
    }
}
pub(super) fn legacy() -> bool {
    MODE.get() == Mode::Legacy
}
pub(super) fn before_commit(
    mut inventory: CommitInventory,
    mut guards: [ProjectionGuard; 1],
) -> Result<(CommitInventory, [ProjectionGuard; 1])> {
    match MODE.get() {
        Mode::BeforeCall => {
            return Err(Error::Persistence(
                "Injected before inventoried call".into(),
            ))
        }
        Mode::StaleGuard => guards[0].expected_revision += 1,
        Mode::InvalidInventory => inventory.events.clear(),
        _ => {}
    }
    Ok((inventory, guards))
}
pub(super) fn after_commit() -> Result<()> {
    if MODE.get() == Mode::LostAck {
        Err(Error::Persistence(
            "Injected lost inventoried acknowledgment".into(),
        ))
    } else {
        Ok(())
    }
}

struct Case {
    f: Fixture,
    request: AdmitRequest,
    admitted: AdmittedAttempt,
    initial: NativeDispatchRecord,
}
impl Case {
    fn new() -> Self {
        let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
        let service = CoordinatorService::new(Store::open(f.path(), &[97; 32]).unwrap());
        let opened = service
            .open_project_fixture(
                &f.session,
                &OpenProjectRequest {
                    command_id: "origin-project".into(),
                    expected_project_id: None,
                    expected_project_revision: 0,
                    expected_catalog_revision: 0,
                    operation: ProjectOpenOperation::Register {
                        name: "Native inventory original".into(),
                        root_path: f.directory.path().to_str().unwrap().into(),
                    },
                },
            )
            .unwrap();
        drop(service);
        // The real project registration used another Store allocation. Recheck
        // these original native sources before fixture policy setup, never in
        // revision() or after any test's deliberate corruption/legacy writes.
        assert!(f.admission().snapshot().is_err());
        f.refresh_current();
        f.project = opened.project_id;
        f.team = Uuid::new_v4();
        f.plan(PlanOperation::Register {
            project_id: f.project,
            conversation_id: f.conversation,
            supervisor_id: f.supervisor,
            supervisor_provider: ProviderKind::Codex,
            objective: "Authenticate original worker ownership".into(),
        });
        f.setting(AdmissionSetting::SetProjectPolicy(ProjectAdmissionPolicy {
            project_id: f.project,
            revision: 1,
            allowed_profiles: BTreeSet::from([
                f.worker_profile,
                f.second_worker_profile,
                f.supervisor_profile,
            ]),
            allow_unattended: true,
            max_active_attempts: 2,
            max_total_attempts: 20,
        }));
        let prepared = f.worker(0);
        let request = f.request(&prepared);
        let frame = f.frame(&prepared, &request);
        let intent = frame.binding().unwrap();
        let admitted = f.admission().admit(&f.session, &request, &frame).unwrap();
        assert!(!admitted.duplicate && admitted.permit.is_some());
        // Dropping the unconsumed real permit performs no transport write.
        let initial = NativeDispatchRecord {
            revision: 0,
            last_observation_digest: String::new(),
            project_id: f.project.to_string(),
            binding: RunnerBinding {
                core_instance: f.session.instance(),
                core_generation: f.session.generation(),
                run_id: request.subject.run_id(),
                action_id: request.subject.action_id(),
                dispatch_id: request.dispatch_id,
                runner_instance: prepared.runner,
                scope: RunnerScope::ProjectWriter {
                    generation: request.subject.generation(),
                },
                authority_digest: intent.authority_digest.clone(),
            },
            wire_digest: frame.digest(),
            input_digest: frame.input_digest().unwrap().into(),
            launch_digest: "e".repeat(64),
            input_written: false,
            provider_accepted: false,
            input_echoed: false,
            native_session_id: Some("synthetic-original-session".into()),
            native_turn_id: None,
            provider_status: None,
            stop_requested: false,
            fault: None,
            approval_request: None,
            terminal: None,
            effects: "unknown".into(),
        };
        Self {
            f,
            request,
            admitted: admitted.record,
            initial,
        }
    }
    fn origin(&self) -> inventory::Origin {
        inventory::Origin::admitted(&self.request, &self.admitted, &self.initial).unwrap()
    }
    fn key(&self) -> String {
        key(self.initial.binding.run_id, self.initial.binding.action_id)
    }
    fn command(&self, revision: u64) -> String {
        format!("native-observation.{}.{revision}", self.request.dispatch_id)
    }
    fn save(&self, record: NativeDispatchRecord) -> Result<NativeDispatchRecord> {
        commit(
            &self.f.store,
            &self.f.session,
            &self.origin(),
            record,
            "inventoryFixtureObserved",
            json!({"synthetic":true}),
        )
    }
    fn inventory(&self) -> Value {
        serde_json::to_value(
            self.f
                .store
                .project_deletion_inventory(&self.f.project.to_string())
                .unwrap(),
        )
        .unwrap()
    }
    fn assert_owned(&self, revision: u64) {
        let v = self
            .f
            .store
            .project_deletion_inventory(&self.f.project.to_string())
            .unwrap();
        let proof = self
            .f
            .store
            .load_command_evidence(&self.key(), &self.command(revision))
            .unwrap()
            .unwrap();
        for (kind, id) in [
            (InventoryRecordKind::Projection, self.key()),
            (InventoryRecordKind::Command, self.command(revision)),
            (
                InventoryRecordKind::Event,
                proof.events[0].sequence.to_string(),
            ),
        ] {
            let row = v
                .records
                .iter()
                .find(|r| r.kind == kind && r.id == id)
                .unwrap();
            assert_eq!(row.disposition, InventoryDisposition::ProjectExclusive);
            let owner = row.ownership.as_ref().unwrap();
            assert!(!owner.application);
            assert_eq!(owner.projects, vec![self.f.project.to_string()]);
        }
        let page = self
            .f
            .store
            .load_command_evidence(&self.key(), &self.command(revision))
            .unwrap()
            .unwrap();
        assert_eq!(page.events.len(), 1);
        assert_eq!(page.events[0].project_id, self.f.project.to_string());
        assert_eq!(page.events[0].payload["evidenceKind"], "observed");
    }
    fn assert_absent(&self, revision: u64) {
        assert!(self
            .f
            .store
            .load_command_projection(&self.key(), &self.command(revision))
            .unwrap()
            .is_none());
        assert!(!self
            .f
            .store
            .replay(&self.f.project.to_string(), 0, 1000)
            .unwrap()
            .iter()
            .any(|e| e.kind == "nativeDispatchObserved" && e.payload["revision"] == revision));
    }
}

#[test]
fn initial_and_successive_observations_attribute_actual_original_admission() {
    let c = Case::new();
    let original_resources =
        c.f.store
            .project_deletion_inventory(&c.f.project.to_string())
            .unwrap()
            .resources;
    let first = c.save(c.initial.clone()).unwrap();
    c.assert_owned(1);
    let mut next = first;
    next.input_written = true;
    let second = c.save(next).unwrap();
    c.assert_owned(2);
    assert_eq!(second.revision, 2);
    let v =
        c.f.store
            .project_deletion_inventory(&c.f.project.to_string())
            .unwrap();
    assert_eq!(v.resources, original_resources);
}

#[test]
fn later_observation_keeps_original_project_after_navigation_and_plan_stop() {
    let c = Case::new();
    let first = c.save(c.initial.clone()).unwrap();
    let service = CoordinatorService::new(Store::open(c.f.path(), &[97; 32]).unwrap());
    let catalog = service.project_catalog(&c.f.session).unwrap();
    let other = c.f.directory.path().join("other-project");
    std::fs::create_dir(&other).unwrap();
    let switched = service
        .open_project_fixture(
            &c.f.session,
            &OpenProjectRequest {
                command_id: "switch-original-project".into(),
                expected_project_id: catalog.selected_project_id,
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation: ProjectOpenOperation::Register {
                    name: "Other".into(),
                    root_path: other.to_str().unwrap().into(),
                },
            },
        )
        .unwrap();
    assert_ne!(switched.project_id, c.f.project);
    c.f.plan(PlanOperation::Stop);
    c.save(first).unwrap();
    c.assert_owned(2);
    let v =
        c.f.store
            .project_deletion_inventory(&switched.project_id.to_string())
            .unwrap();
    assert_eq!(
        v.records
            .iter()
            .find(|r| r.kind == InventoryRecordKind::Command && r.id == c.command(2))
            .unwrap()
            .disposition,
        InventoryDisposition::OtherProject
    );
}

#[test]
fn changed_origin_identity_is_rejected_without_native_rows() {
    let c = Case::new();
    let origin = c.origin();
    let before = c.inventory();
    for variant in 0..12 {
        let mut r = c.initial.clone();
        match variant {
            0 => r.project_id = Uuid::new_v4().to_string(),
            1 => r.binding.run_id = Uuid::new_v4(),
            2 => r.binding.action_id = Uuid::new_v4(),
            3 => r.binding.dispatch_id = Uuid::new_v4(),
            4 => r.binding.runner_instance = Uuid::new_v4(),
            5 => r.binding.core_instance = Uuid::new_v4(),
            6 => r.binding.core_generation += 1,
            7 => r.binding.scope = RunnerScope::ProjectWriter { generation: 99 },
            8 => r.wire_digest = "f".repeat(64),
            9 => r.input_digest = "f".repeat(64),
            10 => r.launch_digest = "f".repeat(64),
            _ => r.binding.authority_digest = "f".repeat(64),
        }
        assert!(
            matches!(
                commit(
                    &c.f.store,
                    &c.f.session,
                    &origin,
                    r,
                    "inventoryFixtureObserved",
                    json!({"synthetic":true})
                ),
                Err(Error::Permission(_))
            ),
            "variant {variant}"
        );
    }
    c.assert_absent(1);
    assert_eq!(before, c.inventory());
}

#[test]
fn missing_original_admission_blocks_fresh_commit_but_not_exact_saved_ack() {
    let c = Case::new();
    let mut wrong = c.request.clone();
    wrong.command_id = "missing-original-admission".into();
    let missing = inventory::Origin::admitted(&wrong, &c.admitted, &c.initial).unwrap();
    assert!(matches!(
        commit(
            &c.f.store,
            &c.f.session,
            &missing,
            c.initial.clone(),
            "inventoryFixtureObserved",
            json!({"synthetic":true})
        ),
        Err(Error::Permission(_))
    ));
    c.assert_absent(1);
    let original = c.save(c.initial.clone()).unwrap();
    let before = c.inventory();
    let recovered = commit(
        &c.f.store,
        &c.f.session,
        &missing,
        c.initial.clone(),
        "inventoryFixtureObserved",
        json!({"synthetic":true}),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(original).unwrap(),
        serde_json::to_value(recovered).unwrap()
    );
    assert_eq!(before, c.inventory());
}

#[test]
fn admission_projection_or_event_tamper_is_rejected_from_encrypted_source() {
    let c = Case::new();
    let original =
        c.f.store
            .load_command_evidence(crate::admission::KEY, &c.request.command_id)
            .unwrap()
            .unwrap();
    for variant in 0..6 {
        let source = tempfile::tempdir().unwrap();
        let store = Store::open(source.path().join("tampered.db"), &[91; 32]).unwrap();
        for r in 0..c.request.expected_revision {
            store
                .commit(
                    crate::admission::KEY,
                    r,
                    &format!("source-prefix-{r}"),
                    &json!({"syntheticPrefix":r}),
                    &[],
                )
                .unwrap();
        }
        let mut projection = original.projection.clone();
        let mut events = original
            .events
            .iter()
            .map(|e| NewEvent::new(&e.project_id, &e.kind, e.payload.clone()))
            .collect::<Vec<_>>();
        match variant {
            0 => {
                projection["attempts"][c.request.dispatch_id.to_string()]["projectId"] =
                    json!(Uuid::new_v4())
            }
            1 => projection["lastCommandDigest"] = json!("f".repeat(64)),
            2 => events[1].project_id = Uuid::new_v4().to_string(),
            3 => events[0].payload["operation"]["dispatchId"] = json!(Uuid::new_v4()),
            4 => events[1].payload["contextHash"] = json!("f".repeat(64)),
            _ => {
                events.pop();
            }
        }
        store
            .commit(
                crate::admission::KEY,
                c.request.expected_revision,
                &c.request.command_id,
                &projection,
                &events,
            )
            .unwrap();
        let mut staged = c.initial.clone();
        staged.revision = 1;
        assert!(
            matches!(
                inventory::for_commit(&store, &c.origin(), &staged, ""),
                Err(Error::Permission(_))
            ),
            "variant {variant}"
        );
        assert!(store.load_projection(&c.key()).unwrap().is_none());
    }
}

#[test]
fn mutable_later_admission_does_not_replace_original_provenance() {
    let c = Case::new();
    let first = c.save(c.initial.clone()).unwrap();
    let current =
        c.f.store
            .load_projection(crate::admission::KEY)
            .unwrap()
            .unwrap();
    let mut changed = current.value;
    changed["attempts"][c.request.dispatch_id.to_string()]["projectId"] = json!(Uuid::new_v4());
    c.f.store
        .commit(
            crate::admission::KEY,
            current.revision,
            "changed-advisory-admission",
            &changed,
            &[],
        )
        .unwrap();
    c.save(first).unwrap();
    c.assert_owned(2);
}

#[test]
fn native_head_replacement_and_wrong_predecessor_digest_prevent_fresh_write() {
    let c = Case::new();
    let first = c.save(c.initial.clone()).unwrap();
    let mut wrong = first.clone();
    wrong.last_observation_digest = "f".repeat(64);
    assert!(matches!(c.save(wrong), Err(Error::Permission(_))));
    c.assert_absent(2);
    let head = c.f.store.load_projection(&c.key()).unwrap().unwrap();
    c.f.store
        .commit(
            &c.key(),
            head.revision,
            "replaced-native-head",
            &json!({"revision":2,"untrusted":true}),
            &[],
        )
        .unwrap();
    assert!(matches!(c.save(first), Err(Error::Permission(_))));
    c.assert_absent(2);
}

#[test]
fn prior_native_event_or_digest_mismatch_is_rejected_without_extending_history() {
    for event_tamper in [false, true] {
        let c = Case::new();
        let mut record = c.initial.clone();
        record.revision = 1;
        let payload = json!({"synthetic":true});
        record.last_observation_digest =
            digest(&serde_json::to_vec(&("inventoryFixtureObserved", &payload, &record)).unwrap());
        let mut event = json!({"dispatchId":record.binding.dispatch_id,"runId":record.binding.run_id,
            "actionId":record.binding.action_id,"revision":1,"kind":"inventoryFixtureObserved",
            "evidenceKind":"observed","simulation":false,"payload":payload});
        if event_tamper {
            event["payload"] = json!({"changed":true});
        } else {
            record.last_observation_digest = "f".repeat(64);
        }
        c.f.store
            .commit(
                &c.key(),
                0,
                &c.command(1),
                &serde_json::to_value(&record).unwrap(),
                &[NewEvent::new(
                    &record.project_id,
                    "nativeDispatchObserved",
                    event,
                )],
            )
            .unwrap();
        assert!(matches!(c.save(record), Err(Error::Permission(_))));
        c.assert_absent(2);
    }
}

#[test]
fn before_call_failure_leaves_all_native_rows_absent_and_exact_retry_succeeds() {
    let c = Case::new();
    let before = c.inventory();
    {
        let _mode = ScopedMode::new(Mode::BeforeCall);
        assert!(matches!(
            c.save(c.initial.clone()),
            Err(Error::Persistence(_))
        ));
    }
    c.assert_absent(1);
    assert!(c.f.store.load_projection(&c.key()).unwrap().is_none());
    assert_eq!(before, c.inventory());
    c.save(c.initial.clone()).unwrap();
    c.assert_owned(1);
}

#[test]
fn stale_execution_guard_refuses_inventoried_transaction_atomically() {
    let c = Case::new();
    let first = c.save(c.initial.clone()).unwrap();
    let before = c.inventory();
    let head = c.f.store.load_projection(&c.key()).unwrap();
    {
        let _mode = ScopedMode::new(Mode::StaleGuard);
        assert!(matches!(c.save(first.clone()), Err(Error::Persistence(_))));
    }
    assert_eq!(head, c.f.store.load_projection(&c.key()).unwrap());
    c.assert_absent(2);
    assert_eq!(before, c.inventory());
    c.save(first).unwrap();
    c.assert_owned(2);
}

#[test]
fn malformed_inventory_is_rejected_without_projection_event_or_command() {
    let c = Case::new();
    let before = c.inventory();
    {
        let _mode = ScopedMode::new(Mode::InvalidInventory);
        assert!(matches!(
            c.save(c.initial.clone()),
            Err(Error::Persistence(_))
        ));
    }
    c.assert_absent(1);
    assert!(c.f.store.load_projection(&c.key()).unwrap().is_none());
    assert_eq!(before, c.inventory());
}

#[test]
fn lost_ack_and_reopen_preserve_exact_receipt_and_inventory_without_replay() {
    let c = Case::new();
    {
        let _mode = ScopedMode::new(Mode::LostAck);
        assert!(matches!(
            c.save(c.initial.clone()),
            Err(Error::Persistence(_))
        ));
    }
    c.assert_owned(1);
    let before = c.inventory();
    let proof =
        c.f.store
            .load_command_evidence(&c.key(), &c.command(1))
            .unwrap()
            .unwrap();
    let reopened = Store::open(c.f.path(), &[97; 32]).unwrap();
    let saved = commit(
        &reopened,
        &c.f.session,
        &c.origin(),
        c.initial.clone(),
        "inventoryFixtureObserved",
        json!({"synthetic":true}),
    )
    .unwrap();
    assert_eq!(proof.projection, serde_json::to_value(saved).unwrap());
    assert_eq!(
        proof,
        reopened
            .load_command_evidence(&c.key(), &c.command(1))
            .unwrap()
            .unwrap()
    );
    assert_eq!(before, c.inventory());
}

#[test]
fn changed_duplicate_payload_and_superseded_ack_keep_original_receipts() {
    let c = Case::new();
    let first = c.save(c.initial.clone()).unwrap();
    let proof =
        c.f.store
            .load_command_evidence(&c.key(), &c.command(1))
            .unwrap();
    assert!(matches!(
        commit(
            &c.f.store,
            &c.f.session,
            &c.origin(),
            c.initial.clone(),
            "inventoryFixtureObserved",
            json!({"synthetic":false})
        ),
        Err(Error::Permission(_))
    ));
    c.save(first).unwrap();
    assert!(matches!(
        c.save(c.initial.clone()),
        Err(Error::Permission(_))
    ));
    assert_eq!(
        proof,
        c.f.store
            .load_command_evidence(&c.key(), &c.command(1))
            .unwrap()
    );
}

#[test]
fn legacy_exact_ack_omits_inventory_and_fresh_successor_maps_only_new_rows() {
    let c = Case::new();
    let first = {
        let _mode = ScopedMode::new(Mode::Legacy);
        c.save(c.initial.clone()).unwrap()
    };
    let proof =
        c.f.store
            .load_command_evidence(&c.key(), &c.command(1))
            .unwrap();
    let before = c.inventory();
    let mut request = c.request.clone();
    request.command_id = "unavailable-new-proof".into();
    let missing = inventory::Origin::admitted(&request, &c.admitted, &c.initial).unwrap();
    commit(
        &c.f.store,
        &c.f.session,
        &missing,
        c.initial.clone(),
        "inventoryFixtureObserved",
        json!({"synthetic":true}),
    )
    .unwrap();
    assert_eq!(before, c.inventory());
    assert_eq!(
        proof,
        c.f.store
            .load_command_evidence(&c.key(), &c.command(1))
            .unwrap()
    );
    assert!(matches!(
        commit(
            &c.f.store,
            &c.f.session,
            &missing,
            first.clone(),
            "inventoryFixtureObserved",
            json!({"synthetic":true})
        ),
        Err(Error::Permission(_))
    ));
    c.save(first).unwrap();
    c.assert_owned(2);
    let v =
        c.f.store
            .project_deletion_inventory(&c.f.project.to_string())
            .unwrap();
    assert_eq!(
        v.records
            .iter()
            .find(|r| r.kind == InventoryRecordKind::Command && r.id == c.command(1))
            .unwrap()
            .disposition,
        InventoryDisposition::Unmapped
    );
}

#[test]
fn new_core_still_rejects_old_observer_even_for_saved_ack() {
    let c = Case::new();
    c.save(c.initial.clone()).unwrap();
    let before = c.inventory();
    let authority = ExecutionAuthority::new(&c.f.store);
    authority
        .begin_core("replacement-core", authority.snapshot().unwrap().revision)
        .unwrap();
    assert!(matches!(
        c.save(c.initial.clone()),
        Err(Error::Permission(_))
    ));
    // New core bookkeeping may change application rows; native rows remain exact.
    let after = c.inventory();
    for id in [c.key(), c.command(1)] {
        let find = |v: &Value| {
            v["records"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == id)
                .cloned()
        };
        assert_eq!(find(&before), find(&after));
    }
}

#[test]
fn restored_old_native_payload_cannot_hide_later_immutable_receipts() {
    let c = Case::new();
    let first = c.save(c.initial.clone()).unwrap();
    let second = c.save(first.clone()).unwrap();
    let later =
        c.f.store
            .load_command_evidence(&c.key(), &c.command(2))
            .unwrap();
    // Public Store API restores old payload bytes at a newer SQL revision;
    // this is a real advisory-head overwrite, not a claimed physical SQL rollback.
    c.f.store
        .commit(
            &c.key(),
            2,
            "restored-old-native-payload",
            &serde_json::to_value(&first).unwrap(),
            &[],
        )
        .unwrap();
    assert!(matches!(c.save(first), Err(Error::Permission(_))));
    assert!(matches!(c.save(second), Err(Error::Permission(_))));
    assert_eq!(
        later,
        c.f.store
            .load_command_evidence(&c.key(), &c.command(2))
            .unwrap()
    );
    c.assert_absent(3);
}
