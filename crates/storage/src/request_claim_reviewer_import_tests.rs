use super::*;
use serde_json::json;
const KEY: [u8; 32] = [176; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    project: Uuid,
    jobs: Vec<Uuid>,
}
fn value(project: Uuid, job: Uuid, digest: &str) -> Value {
    json!({"format":1,"original":job,"project":project,"revision":1,"sequence":0,
        "lifecycleGeneration":0,"settingsRevision":1,"queuedAtMs":1,"evidenceDigest":digest,
        "evidence":{"redactedContext":"bounded native source fixture"},"phase":"queued","attempts":0,
        "deadlineSeconds":120,"executionAvailable":false})
}
fn queue_id(project: Uuid, digest: &str) -> Uuid {
    let mut h = Sha256::new();
    h.update(b"CodeSwitchOS/automatic-review/evidence-request/v1\0");
    h.update(project.as_bytes());
    h.update(digest.as_bytes());
    let hash = h.finalize();
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    bytes[6] = (bytes[6] & 15) | 0x80;
    bytes[8] = (bytes[8] & 63) | 0x80;
    Uuid::from_bytes(bytes)
}
impl Fixture {
    fn new(count: usize) -> Self {
        Self::at(tempfile::tempdir().unwrap(), count)
    }
    fn at(dir: tempfile::TempDir, count: usize) -> Self {
        let store = Store::open(dir.path().join("import.db"), &KEY).unwrap();
        // Test-only root seeding is existing storage fixture setup; production
        // namespace import still requires the actual authenticated root owner.
        super::super::super::tests::seed_empty_fixture(&store, Uuid::new_v4());
        let project = Uuid::new_v4();
        store
            .commit_with_inventory(
                &format!("learning.review.settings.v1.{project}"),
                0,
                &Uuid::new_v4().to_string(),
                &json!({"format":1,"project":project,"revision":1,"enabled":true}),
                &[],
                &[],
                &[],
                &CommitInventory::project(&project.to_string(), 0),
            )
            .unwrap();
        let mut jobs = vec![];
        for i in 0..count {
            let digest = format!("{:064x}", i + 1);
            let job = queue_id(project, &digest);
            store
                .commit_with_inventory(
                    &format!("learning.review.job.v1.{job}"),
                    0,
                    &job.to_string(),
                    &value(project, job, &digest),
                    &[],
                    &[],
                    &[],
                    &CommitInventory::project(&project.to_string(), 0),
                )
                .unwrap();
            jobs.push(job);
        }
        store
            .commit_with_inventory(
                "review-import-tail",
                0,
                &Uuid::new_v4().to_string(),
                &json!({"tail":true}),
                &[],
                &[],
                &[],
                &CommitInventory::project(&project.to_string(), 0),
            )
            .unwrap();
        Self {
            dir,
            store,
            project,
            jobs,
        }
    }
    fn census(&self) -> ReviewerNamespaceCensus {
        let gate = self.store.dispatch_guard().unwrap();
        let mut run = self
            .store
            .begin_reviewer_namespace_census_with_dispatch(&gate)
            .unwrap();
        for _ in 0..2048 {
            if run.progress().unwrap().complete {
                return run;
            }
            self.store
                .advance_reviewer_namespace_census_with_dispatch(&gate, &mut run)
                .unwrap();
        }
        panic!("bounded fixture failed to finish physical namespace census")
    }
    fn step(&self, run: &mut ReviewerNamespaceCensus) -> Result<ReviewerBackfillProgress> {
        let gate = self.store.dispatch_guard()?;
        self.store
            .advance_reviewer_namespace_backfill_with_dispatch(&gate, run)
    }
    fn first(&self, run: &mut ReviewerNamespaceCensus) -> ReviewerBackfillProgress {
        for _ in 0..64 {
            let p = self.step(run).unwrap();
            if p.format_two_published {
                return p;
            }
        }
        panic!("bounded fixture never published first typed identity")
    }
    fn finish(&self, run: &mut ReviewerNamespaceCensus) -> ReviewerBackfillProgress {
        for _ in 0..256 {
            let p = self.step(run).unwrap();
            if p.historical_iteration_complete {
                return p;
            }
        }
        panic!("bounded fixture did not finish historical import")
    }
    fn counts(&self) -> (u64, u64, u64) {
        self.store.lock().unwrap().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM request_claim_roots)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
    }
}
#[test]
fn first_typed_identity_control_root_and_format_are_atomic_and_partial_blocks_fresh() {
    let f = Fixture::new(2);
    let mut run = f.census();
    let first = f.first(&mut run);
    assert_eq!(first.imported_identities, 1);
    assert!(!first.namespace_ready && !first.historical_iteration_complete);
    let before = f.counts();
    let c = f.store.lock().unwrap();
    assert_eq!(
        c.query_row(
            "SELECT version FROM storage_format_versions WHERE format='request_claim_archive'",
            [],
            |r| r.get::<_, u64>(0)
        )
        .unwrap(),
        2
    );
    verify_activated(&c, &KEY).unwrap();
    let saved = read(&c, &KEY, &mut Budget::new()).unwrap().unwrap();
    assert!(
        authenticate_root_anchor(&c, &KEY, saved.epoch, saved.root_revision, saved.command)
            .is_err(),
        "a reviewer control original is not an ordinary migration original"
    );
    assert!(require_ready(&c, &KEY).is_err());
    let root = census_point::authenticated_root(&c, &KEY, &mut |_| Ok(())).unwrap();
    assert!(census_range::capture(
        &c,
        &KEY,
        census_point::RootBinding {
            epoch: uuid(&root.commit.body.epoch).unwrap(),
            revision: root.commit.body.revision,
            command: &root.commit.body.command_id
        },
        &mut |_| Ok(())
    )
    .is_err());
    assert!(domain_census::occupied_domain_identities(&c, &KEY, &mut |_| Ok(())).is_err());
    drop(c);
    assert!(f
        .store
        .inspect_request_claim(f.project, Uuid::new_v4())
        .is_err());
    assert!(matches!(
        f.store.inspect_request_claim(f.project, f.jobs[0]),
        Err(Error::IdempotencyConflict)
    ));
    let gate = f.store.dispatch_guard().unwrap();
    assert!(matches!(
        f.store
            .inspect_reviewer_request_with_dispatch(&gate, f.project, f.jobs[0])
            .unwrap(),
        ReviewerRequestInspection::Occupied {
            receipt: CommitResult {
                duplicate: true,
                ..
            },
            ..
        }
    ));
    drop(gate);
    assert_eq!(f.counts(), before);
    let complete = f.finish(&mut run);
    assert!(complete.namespace_ready && complete.historical_iteration_complete);
    assert_eq!(complete.imported_identities, 2);
    assert!(matches!(
        f.store
            .inspect_request_claim(f.project, Uuid::new_v4())
            .unwrap(),
        RequestClaimInspection::UnusedAtRoot { .. }
    ));
    let before = f.counts();
    assert_eq!(f.step(&mut run).unwrap(), complete);
    assert_eq!(f.counts(), before);
}
#[test]
fn absent_current_job_head_imports_protected_original_without_recreating_content() {
    let f = Fixture::new(1);
    let name = format!("learning.review.job.v1.{}", f.jobs[0]);
    {
        let c = f.store.lock().unwrap();
        // Deliberate disk-corruption fixture: retain protected original witnesses
        // while removing public lookup rows, including their indexed parent.
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute("DELETE FROM projections WHERE projection_key=?1", [&name])
            .unwrap();
        c.execute(
            "DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",
            [&name],
        )
        .unwrap();
        c.execute(
            "DELETE FROM data_inventory_references WHERE record_kind='projection' AND record_id=?1",
            [&name],
        )
        .unwrap();
    }
    let mut run = f.census();
    assert!(f.finish(&mut run).namespace_ready);
    assert!(f.store.load_projection(&name).unwrap().is_none());
    let gate = f.store.dispatch_guard().unwrap();
    assert!(matches!(
        f.store
            .inspect_reviewer_request_with_dispatch(&gate, f.project, f.jobs[0])
            .unwrap(),
        ReviewerRequestInspection::Occupied { .. }
    ));
}
#[test]
fn restart_partial_import_requires_new_native_coverage_and_never_replays_a_dispatch() {
    let f = Fixture::new(2);
    let mut run = f.census();
    f.first(&mut run);
    let path = f.dir.path().join("import.db");
    drop(run);
    let reopened = Store::open(&path, &KEY).unwrap();
    assert!(reopened
        .inspect_request_claim(f.project, Uuid::new_v4())
        .is_err());
    let gate = reopened.dispatch_guard().unwrap();
    let mut resumed = reopened
        .begin_reviewer_namespace_census_with_dispatch(&gate)
        .unwrap();
    assert!(reopened
        .advance_reviewer_namespace_backfill_with_dispatch(&gate, &mut resumed)
        .is_err());
    for _ in 0..4096 {
        if resumed.progress().unwrap().complete {
            break;
        }
        reopened
            .advance_reviewer_namespace_census_with_dispatch(&gate, &mut resumed)
            .unwrap();
    }
    assert!(resumed.progress().unwrap().complete);
    for _ in 0..256 {
        let progress = reopened
            .advance_reviewer_namespace_backfill_with_dispatch(&gate, &mut resumed)
            .unwrap();
        if progress.namespace_ready {
            return;
        }
    }
    panic!("rescan failed to complete retained original import")
}
#[test]
fn missing_control_witness_or_header_downgrade_never_opens_activated_store() {
    for damage in 0..4 {
        let f = Fixture::new(1);
        let mut run = f.census();
        f.finish(&mut run);
        let c = f.store.lock().unwrap();
        let record = read(&c, &KEY, &mut Budget::new()).unwrap().unwrap();
        // Each deliberate missing witness must reach the authenticated reader;
        // SQLite parent constraints are not the corruption oracle under test.
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        match damage {
            0 => {
                c.execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [NAMESPACE],
                )
                .unwrap();
            }
            1 => {
                let q = format!(
                    "execution-continuity:receipt:v1:{}",
                    hex::encode(Sha256::digest(record.command.to_string().as_bytes()))
                );
                c.execute("DELETE FROM commands WHERE command_id=?1", [q])
                    .unwrap();
            }
            2 => {
                let private = format!(
                    "execution-continuity:footprint:v1:{}",
                    hex::encode(Sha256::digest(record.command.to_string().as_bytes()))
                );
                c.execute("DELETE FROM commands WHERE command_id=?1", [private])
                    .unwrap();
            }
            _ => {
                c.execute("UPDATE storage_format_versions SET version=1 WHERE format='request_claim_archive'",[]).unwrap();
            }
        }
        assert!(
            super::super::super::verify_schema(&c, &KEY).is_err(),
            "damaged activation {damage} accepted"
        );
    }
}
#[test]
fn new_format_two_job_and_global_leaf_commit_together_and_generic_bypass_refuses() {
    let f = Fixture::new(1);
    let mut run = f.census();
    f.finish(&mut run);
    let digest = "b".repeat(64);
    let job = queue_id(f.project, &digest);
    let name = format!("learning.review.job.v1.{job}");
    let body = value(f.project, job, &digest);
    let owner = CommitInventory::project(&f.project.to_string(), 0);
    let guards = [
        ProjectionGuard {
            key: format!("project.lifecycle.v1.{}", f.project),
            expected_revision: 0,
        },
        ProjectionGuard {
            key: format!("learning.review.settings.v1.{}", f.project),
            expected_revision: 1,
        },
    ];
    let before = f.counts();
    assert!(f
        .store
        .commit_with_inventory(&name, 0, &job.to_string(), &body, &[], &[], &guards, &owner)
        .is_err());
    assert_eq!(f.counts(), before);
    warm_native_current(
        &f.store,
        crate::NativeNamespaceSelection::LearningReviewSettings { project: f.project },
    );
    let gate = f.store.dispatch_guard().unwrap();
    let first = f
        .store
        .commit_reviewer_job_controlled_with_dispatch(
            &gate,
            crate::ReviewerJobWrite {
                project: f.project,
                name: &name,
                revision: 0,
                command: job,
                value: &body,
                updates: &[],
                guards: &guards,
                inventory: &owner,
            },
            &crate::ReviewerEnqueueControl::new(
                &std::sync::atomic::AtomicBool::new(false),
                std::time::Instant::now() + std::time::Duration::from_secs(120),
            ),
        )
        .unwrap();
    assert!(!first.duplicate);
    let before = f.counts();
    let duplicate = f
        .store
        .commit_reviewer_job_controlled_with_dispatch(
            &gate,
            crate::ReviewerJobWrite {
                project: f.project,
                name: &name,
                revision: 0,
                command: job,
                value: &body,
                updates: &[],
                guards: &guards,
                inventory: &owner,
            },
            &crate::ReviewerEnqueueControl::new(
                &std::sync::atomic::AtomicBool::new(false),
                std::time::Instant::now() + std::time::Duration::from_secs(120),
            ),
        )
        .unwrap();
    assert!(duplicate.duplicate);
    assert_eq!(first.revision, duplicate.revision);
    assert_eq!(f.counts(), before);
    assert!(matches!(
        f.store
            .inspect_reviewer_request_with_dispatch(&gate, f.project, job)
            .unwrap(),
        ReviewerRequestInspection::Occupied { .. }
    ));
    let mut cancelled = body.clone();
    cancelled["phase"] = json!("cancelled");
    cancelled["revision"] = json!(2);
    f.store
        .commit_reviewer_job_controlled_with_dispatch(
            &gate,
            crate::ReviewerJobWrite {
                project: f.project,
                name: &name,
                revision: 1,
                command: Uuid::new_v4(),
                value: &cancelled,
                updates: &[],
                guards: &guards,
                inventory: &owner,
            },
            &crate::ReviewerEnqueueControl::new(
                &std::sync::atomic::AtomicBool::new(false),
                std::time::Instant::now() + std::time::Duration::from_secs(120),
            ),
        )
        .unwrap();
    let before = f.counts();
    assert!(f
        .store
        .commit_reviewer_job_controlled_with_dispatch(
            &gate,
            crate::ReviewerJobWrite {
                project: f.project,
                name: &name,
                revision: 1,
                command: Uuid::new_v4(),
                value: &cancelled,
                updates: &[],
                guards: &guards,
                inventory: &owner
            },
            &crate::ReviewerEnqueueControl::new(
                &std::sync::atomic::AtomicBool::new(false),
                std::time::Instant::now() + std::time::Duration::from_secs(120)
            ),
        )
        .is_err());
    assert_eq!(f.counts(), before);
    drop(gate);
    assert!(matches!(
        f.store.inspect_request_claim(f.project, job),
        Err(Error::IdempotencyConflict)
    ));
}
#[test]
fn empty_coverage_cannot_activate_by_header_or_counts_alone() {
    let f = Fixture::new(0);
    let mut run = f.census();
    let p = f.finish(&mut run);
    assert!(p.historical_iteration_complete);
    assert!(!p.namespace_ready && !p.format_two_published);
    let c = f.store.lock().unwrap();
    assert_eq!(
        c.query_row(
            "SELECT version FROM storage_format_versions WHERE format='request_claim_archive'",
            [],
            |r| r.get::<_, u64>(0)
        )
        .unwrap(),
        1
    );
    assert!(read(&c, &KEY, &mut Budget::new()).unwrap().is_none());
}
#[test]
fn failure_after_domain_apply_rolls_back_control_root_nodes_and_format_atomically() {
    let f = Fixture::new(1);
    f.store.lock().unwrap().execute_batch("CREATE TRIGGER reviewer_fixture_root_failure BEFORE INSERT ON request_claim_roots WHEN NEW.revision > 1 BEGIN SELECT RAISE(ABORT,'fixture root persistence fault'); END;").unwrap();
    let mut run = f.census();
    let before = f.counts();
    let mut failed = false;
    for _ in 0..64 {
        match f.step(&mut run) {
            Ok(p) => assert!(!p.format_two_published),
            Err(_) => {
                failed = true;
                break;
            }
        }
    }
    assert!(failed);
    assert!(run.progress().unwrap().interrupted);
    assert_eq!(f.counts(), before);
    let c = f.store.lock().unwrap();
    assert!(read(&c, &KEY, &mut Budget::new()).unwrap().is_none());
    assert_eq!(
        c.query_row(
            "SELECT version FROM storage_format_versions WHERE format='request_claim_archive'",
            [],
            |r| r.get::<_, u64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        c.query_row("SELECT count(*) FROM request_claim_nodes", [], |r| r
            .get::<_, u64>(0))
            .unwrap(),
        0
    );
    drop(c);
    assert!(f.step(&mut run).is_err());
}
#[test]
fn ordinary_claims_preserve_existing_leaf_bytes_after_typed_cutover() {
    let f = Fixture::new(1);
    let mut run = f.census();
    f.finish(&mut run);
    let root = {
        let c = f.store.lock().unwrap();
        census_point::authenticated_root(&c, &KEY, &mut |_| Ok(())).unwrap()
    };
    let digest = "c".repeat(64);
    let request = queue_id(f.project, &digest);
    let spec = RequestClaimSpec {
        epoch: uuid(&root.commit.body.epoch).unwrap(),
        expected_root_revision: root.commit.body.revision,
        request_id: request,
        project_id: f.project,
        conversation_id: Uuid::new_v4(),
        turn_id: Uuid::new_v4(),
        descriptor_digest: "d".repeat(64),
        lifecycle_guard: ProjectionGuard {
            key: format!("project.lifecycle.v1.{}", f.project),
            expected_revision: 0,
        },
    };
    let gate = f.store.dispatch_guard().unwrap();
    let owner = CommitInventory::project(&f.project.to_string(), 0);
    let result = f
        .store
        .commit_with_request_claim_with_dispatch(
            &gate,
            &spec,
            &format!("turn.{}", spec.turn_id),
            0,
            &json!({"ordinary":"preserved"}),
            &[],
            &[],
            &[],
            &owner,
        )
        .unwrap();
    assert!(matches!(result, RequestClaimCommit::Fresh { .. }));
    let before = f.counts();
    let name = format!("learning.review.job.v1.{request}");
    assert!(f
        .store
        .commit_reviewer_job_controlled_with_dispatch(
            &gate,
            crate::ReviewerJobWrite {
                project: f.project,
                name: &name,
                revision: 0,
                command: request,
                value: &value(f.project, request, &digest),
                updates: &[],
                guards: &[],
                inventory: &owner
            },
            &crate::ReviewerEnqueueControl::new(
                &std::sync::atomic::AtomicBool::new(false),
                std::time::Instant::now() + std::time::Duration::from_secs(120)
            ),
        )
        .is_err());
    assert_eq!(f.counts(), before);
    let c = f.store.lock().unwrap();
    let root = current_root(&c, &KEY).unwrap().unwrap();
    assert_eq!(root.commit.body.version, 2);
    let proof = prove(&c, &root.commit.body.root_hash, request).unwrap();
    let Some(ClaimLeaf::Ordinary(leaf)) = proof.leaf else {
        panic!("ordinary claim was reinterpreted")
    };
    let node = Node::Leaf { value: leaf };
    let bytes = serde_json::to_value(&node).unwrap();
    assert!(bytes["value"].get("receiptCommandId").is_none());
    let mut hash = Sha256::new();
    hash.update(b"codeswitch.request-claim.node.v1\0");
    hash.update(serde_json::to_vec(&canonical_value(&bytes)).unwrap());
    assert_eq!(node_hash(&node).unwrap(), hex::encode(hash.finalize()));
}
#[test]
fn scheduler_genesis_is_exact_cutover_companion_and_does_not_adopt_missing_heads() {
    let f = Fixture::new(1);
    let mut run = f.census();
    f.finish(&mut run);
    let c = f.store.lock().unwrap();
    let original = read(&c, &KEY, &mut Budget::new())
        .unwrap()
        .unwrap()
        .scheduler_origin
        .unwrap();
    let (revision, bytes): (u64, String) = c
        .query_row(
            "SELECT revision,value_json FROM projections WHERE projection_key=?1",
            [SCHEDULER],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(revision, 1);
    assert_eq!(
        serde_json::from_str::<Value>(&bytes).unwrap(),
        initial_scheduler(original)
    );
    original_companion::authenticate(
        &c,
        &KEY,
        NAMESPACE,
        &original.to_string(),
        SCHEDULER,
        &Projection {
            revision,
            value: initial_scheduler(original),
        },
        &mut |_| Ok(()),
    )
    .unwrap();
    drop(c);
    for missing_head in [false, true] {
        let f = Fixture::new(1);
        let original = Uuid::new_v4();
        let application = InventoryAttribution {
            ownership: InventoryOwnership {
                application: true,
                projects: vec![],
            },
            resources: vec![],
        };
        f.store
            .commit_with_inventory(
                SCHEDULER,
                0,
                &original.to_string(),
                &initial_scheduler(original),
                &[],
                &[],
                &[],
                &CommitInventory {
                    primary: application.clone(),
                    command: application,
                    events: vec![],
                    companions: Default::default(),
                },
            )
            .unwrap();
        if missing_head {
            let c = f.store.lock().unwrap();
            // The protected original survives a deliberately missing head.
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            c.execute(
                "DELETE FROM projections WHERE projection_key=?1",
                [SCHEDULER],
            )
            .unwrap();
            c.execute("DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[SCHEDULER]).unwrap();
        }
        let mut run = f.census();
        let before = f.counts();
        let mut refused = false;
        for _ in 0..64 {
            if f.step(&mut run).is_err() {
                refused = true;
                break;
            }
        }
        assert!(refused, "pre-existing scheduler was adopted");
        assert_eq!(f.counts(), before);
    }
}

fn reservable() -> (Fixture, ReviewerReservationSpec) {
    reservable_at(tempfile::tempdir().unwrap())
}
fn reservable_at(dir: tempfile::TempDir) -> (Fixture, ReviewerReservationSpec) {
    let f = Fixture::at(dir, 2);
    let application = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    let inventory = CommitInventory {
        primary: application.clone(),
        command: application,
        events: vec![],
        companions: Default::default(),
    };
    for key in ["execution.authority.v1", "execution.admission.v1"] {
        f.store
            .commit_with_inventory(
                key,
                0,
                &Uuid::new_v4().to_string(),
                &json!({"revision":1}),
                &[],
                &[],
                &[],
                &inventory,
            )
            .unwrap();
    }
    f.store.commit_with_inventory(&format!("learning.review.quota.v1.{}",f.project),0,&Uuid::new_v4().to_string(),&json!({"format":1,"project":f.project,"revision":1,"clockHighWaterMs":0,"reservations":[]}),&[],&[],&[],&CommitInventory::project(&f.project.to_string(),0)).unwrap();
    let mut run = f.census();
    assert!(f.finish(&mut run).namespace_ready);
    let spec = ReviewerReservationSpec {
        project: f.project,
        job: f.jobs[0],
        expected_job_revision: 1,
        expected_settings_revision: 1,
        policy_digest: format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&json!({"fixture":"no runtime authority"})).unwrap())
        ),
        admission_binding: json!({"fixture":"no runtime authority"}),
        core_guard: ProjectionGuard {
            key: "execution.authority.v1".into(),
            expected_revision: 1,
        },
        lifecycle_guard: ProjectionGuard {
            key: format!("project.lifecycle.v1.{}", f.project),
            expected_revision: 0,
        },
        guards: vec![],
        admission_update: ProjectionUpdate {
            key: "execution.admission.v1".into(),
            expected_revision: 1,
            value: json!({"revision":2,"reviewerCapacity":{"bounded-fixture":{"active":1,"total":1}}}),
        },
    };
    warm_reviewer_current(&f.store, f.project, &f.jobs);
    (f, spec)
}
fn warm_reviewer_current(store: &Store, project: Uuid, jobs: &[Uuid]) {
    use crate::NativeNamespaceSelection as Selection;
    for selection in [
        Selection::Admission,
        Selection::LearningReviewSettings { project },
        Selection::LearningReviewQuota { project },
        Selection::LearningReviewScheduler,
    ] {
        warm_native_current(store, selection);
    }
    for &job in jobs {
        warm_native_current(store, Selection::LearningReviewJob { project, job });
    }
}
fn warm_native_current(store: &Store, selection: crate::NativeNamespaceSelection) {
    if let crate::NativeNamespaceSelection::LearningReviewSettings { project } = selection {
        let gate = store.dispatch_guard().unwrap();
        let mut owner = store
            .prepare_native_project_lifecycle_inspection_with_dispatch(&gate, project)
            .unwrap();
        for _ in 0..1000 {
            if owner.progress().complete {
                break;
            }
            store
                .advance_native_project_lifecycle_inspection_with_dispatch(&gate, &mut owner)
                .unwrap();
        }
        assert!(owner.progress().complete);
    }

    let gate = store.dispatch_guard().unwrap();
    let mut current = store
        .prepare_native_namespace_current_with_dispatch(&gate, selection)
        .unwrap()
        .expect("fixture selected head must exist");
    for _ in 0..4096 {
        if current.progress().complete {
            return;
        }
        store
            .advance_native_namespace_current_with_dispatch(&gate, &mut current)
            .unwrap();
    }
    panic!("bounded fixture did not complete the protected current proof")
}
fn current_admission(store: &Store) -> Projection {
    store
        .read_native_namespace_current(crate::NativeNamespaceSelection::Admission)
        .unwrap()
        .unwrap()
}

#[test]
fn reviewer_attempt_reserves_one_uuid_quota_global_slot_and_admission_atomically_and_recovers_only_history(
) {
    let (f, spec) = reservable();
    warm_native_current(&f.store, crate::NativeNamespaceSelection::Admission);
    assert_eq!(current_admission(&f.store).revision, 1);
    let gate = f.store.dispatch_guard().unwrap();
    let ReviewerAttemptReservation::Fresh {
        claim,
        job,
        receipt,
    } = f
        .store
        .reserve_reviewer_attempt_with_dispatch(&gate, &spec)
        .unwrap()
    else {
        panic!("first reservation was not fresh")
    };
    assert!(!receipt.duplicate);
    let identity = claim.into_identity();
    assert_ne!(identity.request_id, spec.job);
    assert_eq!(identity.domain, ReviewerRequestDomain::ReviewAttempt);
    assert_eq!(job["attempt"]["original"], json!(identity.request_id));
    assert_eq!(job["attempts"], 1);
    for name in [
        format!("learning.review.quota.v1.{}", f.project),
        "learning.review.scheduler.v1".into(),
        "execution.admission.v1".into(),
    ] {
        assert_eq!(f.store.load_projection(&name).unwrap().unwrap().revision, 2);
    }
    for selection in [
        crate::NativeNamespaceSelection::LearningReviewJob {
            project: f.project,
            job: spec.job,
        },
        crate::NativeNamespaceSelection::LearningReviewQuota { project: f.project },
        crate::NativeNamespaceSelection::LearningReviewScheduler,
    ] {
        assert_eq!(
            f.store
                .read_native_namespace_current_with_dispatch(&gate, selection)
                .unwrap()
                .unwrap()
                .revision,
            2
        );
    }
    assert_eq!(current_admission(&f.store).revision, 2);
    assert_eq!(
        current_admission(&f.store).value,
        spec.admission_update.value
    );
    let before = f.counts();
    assert!(matches!(
        f.store
            .reserve_reviewer_attempt_with_dispatch(&gate, &spec)
            .unwrap(),
        ReviewerAttemptReservation::Existing { .. }
    ));
    assert_eq!(current_admission(&f.store).revision, 2);
    assert_eq!(f.counts(), before);
    drop(gate);
    let reopened = Store::open(f.dir.path().join("import.db"), &KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    assert!(
        reopened
            .reserve_reviewer_attempt_with_dispatch(&gate, &spec)
            .is_err(),
        "a cold original read does not reconstruct current proof"
    );
    assert_eq!(f.counts(), before);
    drop(gate);
    warm_reviewer_current(&reopened, f.project, &f.jobs);
    let gate = reopened.dispatch_guard().unwrap();
    let ReviewerAttemptReservation::Existing {
        identity: old,
        receipt,
        ..
    } = reopened
        .reserve_reviewer_attempt_with_dispatch(&gate, &spec)
        .unwrap()
    else {
        panic!("cold original replay reconstructed freshness")
    };
    assert!(receipt.duplicate);
    assert_eq!(old, identity);
    assert_eq!(f.counts(), before);
    assert!(matches!(
        reopened.inspect_request_claim(f.project, identity.request_id),
        Err(Error::IdempotencyConflict)
    ));
    let mut second = spec;
    second.job = f.jobs[1];
    second.admission_update.expected_revision = 2;
    second.admission_update.value["revision"] = json!(3);
    assert!(reopened
        .reserve_reviewer_attempt_with_dispatch(&gate, &second)
        .is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn reviewer_reservation_refuses_disabled_stale_core_or_missing_protected_source_without_writes() {
    for cause in 0..5 {
        let (f, mut spec) = reservable();
        match cause {
            0 => spec.core_guard.expected_revision += 1,
            1 => spec.expected_settings_revision += 1,
            2 => {
                let name = format!("learning.review.settings.v1.{}", f.project);
                f.store
                    .commit_with_inventory(
                        &name,
                        1,
                        &Uuid::new_v4().to_string(),
                        &json!({"format":1,"project":f.project,"revision":2,"enabled":false}),
                        &[],
                        &[],
                        &[],
                        &CommitInventory::project(&f.project.to_string(), 0),
                    )
                    .unwrap();
                spec.expected_settings_revision = 2;
            }
            3 => {
                let c = f.store.lock().unwrap();
                c.execute(
                    "DELETE FROM projections WHERE projection_key='learning.review.scheduler.v1'",
                    [],
                )
                .unwrap();
            }
            _ => {
                let c = f.store.lock().unwrap();
                c.execute("UPDATE projections SET value_json=?1 WHERE projection_key='execution.admission.v1'",[json!({"revision":1,"altered":true}).to_string()]).unwrap();
            }
        }
        let before = f.counts();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(
            f.store
                .reserve_reviewer_attempt_with_dispatch(&gate, &spec)
                .is_err(),
            "cause {cause}"
        );
        assert_eq!(f.counts(), before);
        assert_eq!(
            f.store
                .load_projection(&format!("learning.review.job.v1.{}", spec.job))
                .unwrap()
                .unwrap()
                .revision,
            1
        );
    }
}
#[test]
fn reviewer_reservation_root_failure_rolls_back_job_quota_scheduler_and_capacity() {
    let (f, spec) = reservable();
    let names = [
        format!("learning.review.job.v1.{}", spec.job),
        format!("learning.review.quota.v1.{}", spec.project),
        "learning.review.scheduler.v1".into(),
        "execution.admission.v1".into(),
    ];
    let before: Vec<_> = names
        .iter()
        .map(|n| f.store.load_projection(n).unwrap().unwrap().value)
        .collect();
    let counts = f.counts();
    f.store.lock().unwrap().execute_batch("CREATE TEMP TRIGGER reviewer_reservation_root_fault BEFORE INSERT ON request_claim_roots BEGIN SELECT RAISE(ABORT,'retained fixture root fault'); END;").unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .reserve_reviewer_attempt_with_dispatch(&gate, &spec)
        .is_err());
    assert_eq!(f.counts(), counts);
    for (name, expected) in names.iter().zip(before) {
        assert_eq!(
            f.store.load_projection(name).unwrap().unwrap().value,
            expected
        );
    }
}

#[test]
fn reviewer_queue_native_commits_and_original_duplicates_preserve_completed_current_proofs() {
    for typed in [false, true] {
        let f = Fixture::new(1);
        if typed {
            let mut run = f.census();
            assert!(f.finish(&mut run).namespace_ready);
        }
        let connection = Uuid::new_v4();
        let selection = crate::NativeNamespaceSelection::ExternalReadGrant {
            project: f.project,
            connection,
        };
        let selected = format!("project.external.grant.v1.{}.{}", f.project, connection);
        let original = Uuid::new_v4().to_string();
        let selected_body =
            json!({"revision":1,"fixture":"historical protected grant metadata only"});
        let inventory = CommitInventory::project(&f.project.to_string(), 0);
        f.store
            .commit_with_inventory(
                &selected,
                0,
                &original,
                &selected_body,
                &[],
                &[],
                &[],
                &inventory,
            )
            .unwrap();
        warm_native_current(&f.store, selection.clone());
        warm_native_current(
            &f.store,
            crate::NativeNamespaceSelection::LearningReviewSettings { project: f.project },
        );
        let digest = "d".repeat(64);
        let job = queue_id(f.project, &digest);
        let name = format!("learning.review.job.v1.{job}");
        let body = value(f.project, job, &digest);
        let guards = [
            ProjectionGuard {
                key: format!("project.lifecycle.v1.{}", f.project),
                expected_revision: 0,
            },
            ProjectionGuard {
                key: format!("learning.review.settings.v1.{}", f.project),
                expected_revision: 1,
            },
        ];
        let gate = f.store.dispatch_guard().unwrap();
        for duplicate in [false, true] {
            let receipt = f
                .store
                .commit_reviewer_job_controlled_with_dispatch(
                    &gate,
                    crate::ReviewerJobWrite {
                        project: f.project,
                        name: &name,
                        revision: 0,
                        command: job,
                        value: &body,
                        updates: &[],
                        guards: &guards,
                        inventory: &inventory,
                    },
                    &crate::ReviewerEnqueueControl::new(
                        &std::sync::atomic::AtomicBool::new(false),
                        std::time::Instant::now() + std::time::Duration::from_secs(120),
                    ),
                )
                .unwrap();
            assert_eq!(receipt.duplicate, duplicate);
            let current = f
                .store
                .read_native_namespace_current_with_dispatch(&gate, selection.clone())
                .unwrap()
                .unwrap();
            assert_eq!(current.revision, 1);
            assert_eq!(current.value, selected_body);
        }
        let mut cancelled = body;
        cancelled["revision"] = json!(2);
        cancelled["phase"] = json!("cancelled");
        f.store
            .commit_reviewer_job_controlled_with_dispatch(
                &gate,
                crate::ReviewerJobWrite {
                    project: f.project,
                    name: &name,
                    revision: 1,
                    command: Uuid::new_v4(),
                    value: &cancelled,
                    updates: &[],
                    guards: &guards,
                    inventory: &inventory,
                },
                &crate::ReviewerEnqueueControl::new(
                    &std::sync::atomic::AtomicBool::new(false),
                    std::time::Instant::now() + std::time::Duration::from_secs(120),
                ),
            )
            .unwrap();
        assert_eq!(
            f.store
                .read_native_namespace_current_with_dispatch(&gate, selection)
                .unwrap()
                .unwrap()
                .value,
            selected_body
        );
    }
}

#[test]
fn reviewer_reservation_requires_full_recollection_after_raw_or_outside_source_changes() {
    for external in [false, true] {
        let (f, spec) = reservable();
        warm_native_current(&f.store, crate::NativeNamespaceSelection::Admission);
        if external {
            let outside = Store::open(f.dir.path().join("import.db"), &KEY).unwrap();
            outside
                .commit_with_inventory(
                    "reviewer-outside-tail",
                    0,
                    &Uuid::new_v4().to_string(),
                    &json!({"outside":true}),
                    &[],
                    &[],
                    &[],
                    &CommitInventory::project(&f.project.to_string(), 0),
                )
                .unwrap();
        } else {
            f.store.lock().unwrap().execute("UPDATE projections SET value_json=value_json WHERE projection_key='execution.authority.v1'", []).unwrap();
        }
        let gate = f.store.dispatch_guard().unwrap();
        let before = f.counts();
        // Even metadata reservation cannot use the older completed proof after
        // an unobserved source mutation. No attempt or counter is published.
        assert!(f
            .store
            .reserve_reviewer_attempt_with_dispatch(&gate, &spec)
            .is_err());
        assert_eq!(f.counts(), before);
        assert!(f
            .store
            .read_native_namespace_current_with_dispatch(
                &gate,
                crate::NativeNamespaceSelection::Admission
            )
            .is_err());
        drop(gate);
        warm_reviewer_current(&f.store, f.project, &f.jobs);
        assert_eq!(current_admission(&f.store).revision, 1);
        let gate = f.store.dispatch_guard().unwrap();
        assert!(matches!(
            f.store
                .reserve_reviewer_attempt_with_dispatch(&gate, &spec)
                .unwrap(),
            ReviewerAttemptReservation::Fresh { .. }
        ));
        assert_eq!(current_admission(&f.store).revision, 2);
    }
}

// Deliberately restore an intact older public projection and its locator. The
// newer protected original, private footprint and typed attempt remain intact.
fn reviewer_saved_head(store: &Store, name: &str) -> (u64, String, String, String, String) {
    store.lock().unwrap().query_row("SELECT p.revision,p.value_json,i.origin_command_id,i.content_hash,i.ownership_json FROM projections p JOIN data_inventory_records i ON i.record_kind='projection' AND i.record_id=p.projection_key WHERE p.projection_key=?1",[name],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap()
}
fn reviewer_restore_head(store: &Store, name: &str, saved: &(u64, String, String, String, String)) {
    let c = store.lock().unwrap();
    c.execute(
        "UPDATE projections SET revision=?1,value_json=?2 WHERE projection_key=?3",
        params![saved.0, saved.1, name],
    )
    .unwrap();
    c.execute("UPDATE data_inventory_records SET origin_command_id=?1,content_hash=?2,ownership_json=?3 WHERE record_kind='projection' AND record_id=?4", params![saved.2,saved.3,saved.4,name]).unwrap();
}
#[test]
fn protected_reviewer_attempt_cannot_be_reset_by_older_valid_public_job_or_scheduler() {
    use crate::NativeNamespaceSelection as Selection;
    for scheduler in [false, true] {
        let (f, mut spec) = reservable();
        let selection = if scheduler {
            Selection::LearningReviewScheduler
        } else {
            Selection::LearningReviewJob {
                project: f.project,
                job: spec.job,
            }
        };
        let name = if scheduler {
            "learning.review.scheduler.v1".to_owned()
        } else {
            format!("learning.review.job.v1.{}", spec.job)
        };
        let old = reviewer_saved_head(&f.store, &name);
        let gate = f.store.dispatch_guard().unwrap();
        let ReviewerAttemptReservation::Fresh { claim, .. } = f
            .store
            .reserve_reviewer_attempt_with_dispatch(&gate, &spec)
            .unwrap()
        else {
            panic!("fixture did not reserve its genuine first attempt")
        };
        let first = claim.into_identity();
        assert!(
            f.store
                .read_native_namespace_current_with_dispatch(&gate, selection.clone())
                .unwrap()
                .unwrap()
                .revision
                > old.0
        );
        drop(gate);
        reviewer_restore_head(&f.store, &name, &old);
        if scheduler {
            // A different queued job must not consume a publicly reset slot.
            spec.job = f.jobs[1];
            spec.admission_update.expected_revision = 2;
            spec.admission_update.value["revision"] = json!(3);
        }
        let before = f.counts();
        assert!(f
            .store
            .read_native_namespace_current(selection.clone())
            .is_err());
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .reserve_reviewer_attempt_with_dispatch(&gate, &spec)
            .is_err());
        let mut refused = false;
        match f
            .store
            .prepare_native_namespace_current_with_dispatch(&gate, selection)
        {
            Err(Error::IntegrityFailed) => refused = true,
            Err(error) => panic!("unexpected recollection error: {error:?}"),
            Ok(None) => panic!("intact old positive record was treated as absent"),
            Ok(Some(mut owner)) => {
                for _ in 0..4096 {
                    assert!(!owner.progress().complete);
                    match f
                        .store
                        .advance_native_namespace_current_with_dispatch(&gate, &mut owner)
                    {
                        Err(Error::IntegrityFailed) => {
                            refused = true;
                            assert!(owner.progress().interrupted);
                            break;
                        }
                        Err(error) => panic!("unexpected recollection error: {error:?}"),
                        Ok(_) => {}
                    }
                }
            }
        }
        assert!(
            refused,
            "full protected scan accepted a rolled-back reviewer head"
        );
        assert_eq!(f.counts(), before);
        assert!(matches!(
            f.store.inspect_request_claim(f.project, first.request_id),
            Err(Error::IdempotencyConflict)
        ));
    }
}

#[path = "request_claim_reviewer_crash_tests.rs"]
mod reservation_campaign;

#[test]
fn format_two_current_disable_refuses_new_job_but_preserves_exact_old_queue_ack() {
    let f = Fixture::new(1);
    let mut namespace = f.census();
    assert!(f.finish(&mut namespace).namespace_ready);
    let settings = format!("learning.review.settings.v1.{}", f.project);
    let selection = crate::NativeNamespaceSelection::LearningReviewSettings { project: f.project };
    warm_native_current(&f.store, selection.clone());
    let digest = "e".repeat(64);
    let job = queue_id(f.project, &digest);
    let name = format!("learning.review.job.v1.{job}");
    let body = value(f.project, job, &digest);
    let guards = [
        ProjectionGuard {
            key: format!("project.lifecycle.v1.{}", f.project),
            expected_revision: 0,
        },
        ProjectionGuard {
            key: settings.clone(),
            expected_revision: 1,
        },
    ];
    let inventory = CommitInventory::project(&f.project.to_string(), 0);
    let gate = f.store.dispatch_guard().unwrap();
    let first = f
        .store
        .commit_reviewer_job_controlled_with_dispatch(
            &gate,
            crate::ReviewerJobWrite {
                project: f.project,
                name: &name,
                revision: 0,
                command: job,
                value: &body,
                updates: &[],
                guards: &guards,
                inventory: &inventory,
            },
            &crate::ReviewerEnqueueControl::new(
                &std::sync::atomic::AtomicBool::new(false),
                std::time::Instant::now() + std::time::Duration::from_secs(120),
            ),
        )
        .unwrap();
    assert!(!first.duplicate);
    drop(gate);
    f.store
        .commit_with_inventory(
            &settings,
            1,
            &Uuid::new_v4().to_string(),
            &json!({"format":1,"project":f.project,"revision":2,"enabled":false}),
            &[],
            &[],
            &[],
            &inventory,
        )
        .unwrap();
    warm_native_current(&f.store, selection);
    let other_digest = "f".repeat(64);
    let other_job = queue_id(f.project, &other_digest);
    let mut other = value(f.project, other_job, &other_digest);
    other["settingsRevision"] = json!(2);
    let mut current_guards = guards.clone();
    current_guards[1].expected_revision = 2;
    let before = f.counts();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .commit_reviewer_job_controlled_with_dispatch(
            &gate,
            crate::ReviewerJobWrite {
                project: f.project,
                name: &format!("learning.review.job.v1.{other_job}"),
                revision: 0,
                command: other_job,
                value: &other,
                updates: &[],
                guards: &current_guards,
                inventory: &inventory
            },
            &crate::ReviewerEnqueueControl::new(
                &std::sync::atomic::AtomicBool::new(false),
                std::time::Instant::now() + std::time::Duration::from_secs(120)
            ),
        )
        .is_err());
    assert_eq!(f.counts(), before);
    let original = f
        .store
        .commit_reviewer_job_controlled_with_dispatch(
            &gate,
            crate::ReviewerJobWrite {
                project: f.project,
                name: &name,
                revision: 0,
                command: job,
                value: &body,
                updates: &[],
                guards: &guards,
                inventory: &inventory,
            },
            &crate::ReviewerEnqueueControl::new(
                &std::sync::atomic::AtomicBool::new(false),
                std::time::Instant::now() + std::time::Duration::from_secs(120),
            ),
        )
        .unwrap();
    assert!(original.duplicate);
    assert_eq!(original.revision, first.revision);
    assert_eq!(f.counts(), before);
}
