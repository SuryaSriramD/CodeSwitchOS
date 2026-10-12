//! Real encrypted originals and source cuts; these metadata fixtures do not
//! create an evaluated candidate, promoted context, or provider permission.
use super::*;
use serde_json::json;
struct Fixture {
    _directory: tempfile::TempDir,
    store: Store,
    record: NativeMemoryControlRecord,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("state.db"), &[204; 32]).unwrap();
        let project = Uuid::new_v4();
        let proposal = Uuid::new_v4();
        let candidate = NativeMemoryCandidate {
            project_id: project,
            proposal_id: proposal,
            version: 1,
            candidate_digest: hash(b"metadata fixture"),
        };
        let metadata = BlobRef {
            hash: candidate.candidate_digest.clone(),
            size: 16,
        };
        let a = app();
        store
            .commit_with_inventory(
                CORE,
                0,
                "memory-fixture-core",
                &json!({"revision":1}),
                &[],
                &[],
                &[],
                &CommitInventory {
                    primary: a.clone(),
                    command: a,
                    events: vec![],
                    companions: Default::default(),
                },
            )
            .unwrap();
        let eval = json!({"revision":1,"records":[],"active":null,"previous":[]});
        store
            .commit_with_inventory(
                &evaluation_key(project),
                0,
                "memory-fixture-evaluation",
                &eval,
                &[],
                &[],
                &[],
                &CommitInventory::project(&project.to_string(), 0),
            )
            .unwrap();
        let stage_id = Uuid::new_v4();
        let stage_command = format!("learning-command:{project}:{proposal}:{stage_id}");
        let value = json!({"request":{"reference":candidate,"commandId":stage_id},"metadata":metadata,"resources":[metadata]});
        let mut attribution = InventoryAttribution::project(project.to_string());
        attribution
            .resources
            .push(InventoryResource::blob(&metadata));
        let immutable = format!("learning-version:{project}:{proposal}:1");
        let event = NewEvent::new(
            proposal_key(project, proposal),
            "learningProposalStaged",
            value.clone(),
        );
        let committed = store
            .commit_with_inventory(
                &proposal_key(project, proposal),
                0,
                &stage_command,
                &value,
                &[event],
                &[ProjectionUpdate {
                    key: immutable.clone(),
                    expected_revision: 0,
                    value,
                }],
                &[],
                &CommitInventory {
                    primary: attribution.clone(),
                    command: attribution.clone(),
                    events: vec![attribution.clone()],
                    companions: [(immutable, attribution)].into(),
                },
            )
            .unwrap();
        let event_id = store
            .load_command_evidence(&proposal_key(project, proposal), &stage_command)
            .unwrap()
            .unwrap()
            .events[0]
            .id
            .clone();
        let mut guards = vec![
            ProjectionGuard {
                key: CORE.into(),
                expected_revision: 1,
            },
            ProjectionGuard {
                key: evaluation_key(project),
                expected_revision: 1,
            },
            ProjectionGuard {
                key: proposal_key(project, proposal),
                expected_revision: 1,
            },
            ProjectionGuard {
                key: lifecycle_key(project),
                expected_revision: 0,
            },
        ];
        guards.sort_by(|a, b| a.key.cmp(&b.key));
        let record = NativeMemoryControlRecord {
            format: 1,
            revision: 1,
            original: Uuid::new_v4(),
            project,
            proposal,
            candidate,
            stage: NativeMemoryStage {
                command_id: stage_command,
                event_id,
                event_sequence: committed.first_sequence.unwrap(),
                revision: 1,
            },
            metadata: metadata.clone(),
            resources: vec![metadata],
            selection_revision: 1,
            selection_digest: hash(&serde_json::to_vec(&eval).unwrap()),
            lifecycle_generation: 0,
            lifecycle_revision: 0,
            operation: NativeMemoryOperation::Disable,
            state: NativeMemoryState {
                status: NativeMemoryStatus::Disabled,
                pinned: false,
                superseded_by: None,
            },
            previous_digest: None,
            guards,
        };
        let f = Self {
            _directory: directory,
            store,
            record,
        };
        f.warm(NativeNamespaceSelection::LearningProposal { project, proposal });
        f.warm(NativeNamespaceSelection::LearningEvaluation { project });
        f
    }
    fn warm(&self, selection: NativeNamespaceSelection) {
        let gate = self.store.dispatch_guard().unwrap();
        let mut current = self
            .store
            .prepare_native_namespace_current_with_dispatch(&gate, selection)
            .unwrap()
            .unwrap();
        for _ in 0..1000 {
            if current.progress().complete {
                return;
            }
            self.store
                .advance_native_namespace_current_with_dispatch(&gate, &mut current)
                .unwrap();
        }
        panic!("fixed fixture source scan did not finish");
    }
    fn census(&self) -> NativeNamespaceCensus {
        let gate = self.store.dispatch_guard().unwrap();
        let mut owner = self
            .store
            .begin_native_namespace_census_with_dispatch(
                &gate,
                selection(self.record.project, self.record.proposal),
                self.record.original,
            )
            .unwrap();
        for _ in 0..1000 {
            if owner.progress().unwrap().complete {
                return owner;
            }
            self.store
                .advance_native_namespace_census_with_dispatch(&gate, &mut owner)
                .unwrap();
        }
        panic!("fixed fixture absence scan did not finish");
    }
    fn initialize(&self) {
        let mut owner = self.census();
        let gate = self.store.dispatch_guard().unwrap();
        self.store
            .initialize_learning_memory_control_with_dispatch(&gate, &mut owner, &self.record)
            .unwrap();
        assert!(self
            .store
            .initialize_learning_memory_control_with_dispatch(&gate, &mut owner, &self.record)
            .is_err());
    }
    fn next(
        &self,
        previous: &NativeMemoryControlRecord,
        operation: NativeMemoryOperation,
    ) -> NativeMemoryControlRecord {
        let mut next = previous.clone();
        next.original = Uuid::new_v4();
        next.revision += 1;
        next.previous_digest = Some(previous.digest().unwrap());
        next.state =
            learning_memory_next_state(&operation, &next.candidate, Some(previous), None).unwrap();
        next.operation = operation;
        next
    }
    fn counts(&self) -> (u64, u64, u64) {
        self.store.lock().unwrap().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM projections)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
    }
}
#[test]
fn fixed_memory_original_versions_and_duplicate_are_metadata_only() {
    let f = Fixture::new();
    f.initialize();
    let next = f.next(&f.record, NativeMemoryOperation::Reject);
    let gate = f.store.dispatch_guard().unwrap();
    f.store
        .commit_learning_memory_control_with_dispatch(&gate, &next)
        .unwrap();
    let counts = f.counts();
    assert!(
        f.store
            .commit_learning_memory_control_with_dispatch(&gate, &next)
            .unwrap()
            .result
            .duplicate
    );
    assert_eq!(
        f.store
            .read_learning_memory_control_version_with_dispatch(
                &gate,
                next.project,
                next.proposal,
                1
            )
            .unwrap(),
        f.record
    );
    assert_eq!(
        f.store
            .read_learning_memory_control_original_with_dispatch(
                &gate,
                next.project,
                next.proposal,
                next.original
            )
            .unwrap(),
        Some(next)
    );
    assert_eq!(f.counts(), counts);
    let current = f
        .store
        .read_native_namespace_current(selection(f.record.project, f.record.proposal))
        .unwrap()
        .unwrap();
    assert_eq!(current.revision, 2);
}
#[test]
fn memory_initialization_binds_exact_stage_selection_and_complete_absence() {
    for field in ["stage", "selection", "resources"] {
        let f = Fixture::new();
        let mut owner = f.census();
        let mut changed = f.record.clone();
        match field {
            "stage" => changed.stage.event_id = Uuid::new_v4().to_string(),
            "selection" => changed.selection_digest = "a".repeat(64),
            _ => changed.resources.push(BlobRef {
                hash: "f".repeat(64),
                size: 1,
            }),
        }
        let before = f.counts();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(
            f.store
                .initialize_learning_memory_control_with_dispatch(&gate, &mut owner, &changed)
                .is_err(),
            "{field}"
        );
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn protected_original_survives_public_head_loss_without_reinitialization() {
    let f = Fixture::new();
    f.initialize();
    let name = selection(f.record.project, f.record.proposal)
        .selected()
        .unwrap();
    let command = selection(f.record.project, f.record.proposal)
        .command(f.record.original)
        .unwrap();
    let c = f.store.lock().unwrap();
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c.execute("DELETE FROM commands WHERE command_id=?1", [&command])
        .unwrap();
    c.execute("DELETE FROM projections WHERE projection_key=?1", [&name])
        .unwrap();
    drop(c);
    let before = f.counts();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .read_learning_memory_control_original_with_dispatch(
            &gate,
            f.record.project,
            f.record.proposal,
            f.record.original
        )
        .is_err());
    assert!(f
        .store
        .read_learning_memory_control_version_with_dispatch(
            &gate,
            f.record.project,
            f.record.proposal,
            1
        )
        .is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn immutable_control_version_cannot_be_replaced_or_rolled_back_across_candidate_versions() {
    let f = Fixture::new();
    f.initialize();
    let target = f.next(&f.record, NativeMemoryOperation::Expire);
    let gate = f.store.dispatch_guard().unwrap();
    f.store
        .commit_learning_memory_control_with_dispatch(&gate, &target)
        .unwrap();
    let mut rollback = target.clone();
    rollback.original = Uuid::new_v4();
    rollback.revision = 3;
    rollback.previous_digest = Some(target.digest().unwrap());
    rollback.operation = NativeMemoryOperation::Rollback { revision: 1 };
    rollback.state = f.record.state.clone();
    f.store
        .commit_learning_memory_control_with_dispatch(&gate, &rollback)
        .unwrap();
    let mut other = rollback.candidate.clone();
    other.version = 2;
    assert!(learning_memory_next_state(
        &NativeMemoryOperation::Rollback { revision: 1 },
        &other,
        Some(&rollback),
        Some(&f.record)
    )
    .is_err());
    let c = f.store.lock().unwrap();
    c.execute(
        "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
        [version(f.record.project, f.record.proposal, 1)],
    )
    .unwrap();
    drop(c);
    assert!(f
        .store
        .read_learning_memory_control_version_with_dispatch(
            &gate,
            f.record.project,
            f.record.proposal,
            1
        )
        .is_err());
}
