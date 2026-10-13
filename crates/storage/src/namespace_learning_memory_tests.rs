//! Real encrypted originals and source cuts; these metadata fixtures do not
//! create an evaluated candidate, promoted context, or provider permission.
use super::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
const KEY: [u8; 32] = [204; 32];
struct Fixture {
    _directory: tempfile::TempDir,
    store: Store,
    record: NativeMemoryControlRecord,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let store = Store::open(directory.path().join("projects.db"), &KEY).unwrap();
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
                    value: value.clone(),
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
        drop(gate);
        self.warm(NativeNamespaceSelection::LearningProposal {
            project: self.record.project,
            proposal: self.record.proposal,
        });
        self.warm(NativeNamespaceSelection::LearningEvaluation {
            project: self.record.project,
        });
        self.warm(selection(self.record.project, self.record.proposal));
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
    let before = f.counts();
    // The existing mutable head is not this new request's original witness.
    assert!(f
        .store
        .read_learning_memory_control_original_with_dispatch(
            &gate,
            next.project,
            next.proposal,
            next.original
        )
        .unwrap()
        .is_none());
    assert_eq!(f.counts(), before);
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
    let count = f.counts();
    // Exact historical reads retain their original recipe after a later head.
    assert_eq!(
        f.store
            .read_learning_memory_control_original_with_dispatch(
                &gate,
                target.project,
                target.proposal,
                target.original
            )
            .unwrap(),
        Some(target.clone())
    );
    assert!(
        f.store
            .commit_learning_memory_control_with_dispatch(&gate, &target)
            .unwrap()
            .result
            .duplicate
    );
    assert_eq!(f.counts(), count);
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

#[test]
fn first_control_activates_old_reader_refusal_and_missing_original_or_downgrade_is_rejected() {
    for damage in 0..3 {
        let f = Fixture::new();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(!f
            .store
            .learning_memory_controls_activated_with_dispatch(&gate)
            .unwrap());
        drop(gate);
        f.initialize();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .learning_memory_controls_activated_with_dispatch(&gate)
            .unwrap());
        let c = f.store.lock().unwrap();
        assert_eq!(
            c.query_row(
                "SELECT version FROM storage_format_versions WHERE format='conversation_admission'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            2
        );
        crate::verify_schema(&c, &KEY).unwrap();
        match damage {
            0 => {
                c.execute("UPDATE storage_format_versions SET version=1 WHERE format='conversation_admission'", []).unwrap();
            }
            1 => {
                // Deliberate missing-public-head damage retains protected
                // original witnesses; foreign-key enforcement is not the oracle.
                c.pragma_update(None, "foreign_keys", "OFF").unwrap();
                c.execute("DELETE FROM projections WHERE projection_key='learning.memory.controls-activation.v1'", []).unwrap();
            }
            _ => {
                c.pragma_update(None, "foreign_keys", "OFF").unwrap();
                c.execute("DELETE FROM commands WHERE command_id='learning-memory-controls:v1:activation'", []).unwrap();
            }
        }
        assert!(crate::verify_schema(&c, &KEY).is_err());
    }
}
#[test]
fn unsupported_memory_marker_or_generic_activation_write_cannot_activate() {
    let f = Fixture::new();
    assert!(f
        .store
        .commit_with_inventory(
            "learning.memory.controls-activation.v1",
            0,
            "learning-memory-controls:v1:activation",
            &serde_json::json!({"format":1}),
            &[],
            &[],
            &[],
            &CommitInventory {
                primary: app(),
                command: app(),
                companions: Default::default(),
                events: vec![]
            }
        )
        .is_err());
    let c = f.store.lock().unwrap();
    c.execute(
        "UPDATE storage_format_versions SET version=2 WHERE format='conversation_admission'",
        [],
    )
    .unwrap();
    assert!(crate::verify_schema(&c, &KEY).is_err());
}

#[test]
fn first_memory_activation_crashes_are_atomic_and_lost_reply_recovers_only_original() {
    for failure in [
        "firstProjection",
        "secondProjection",
        "beforeCommit",
        "committed",
    ] {
        let f = Fixture::new();
        let mut run = f.census();
        let before = f.counts();
        let gate = f.store.dispatch_guard().unwrap();
        f.store
            .validate_learning_memory_sources(&gate, &f.record)
            .unwrap();
        let mut projections = 0;
        let result = f.store.initialize_native_namespace(
            &gate,
            &mut run,
            &serde_json::to_value(&f.record).unwrap(),
            &f.record.guards,
            &mut |boundary| {
                use crate::observation::CommitBoundary;
                if boundary == CommitBoundary::ProjectionStaged {
                    projections += 1;
                }
                let fail = match failure {
                    "firstProjection" => projections == 1,
                    "secondProjection" => projections == 2,
                    "beforeCommit" => boundary == CommitBoundary::BeforeCommit,
                    "committed" => boundary == CommitBoundary::Committed,
                    _ => unreachable!(),
                };
                if fail {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            },
        );
        assert!(result.is_err());
        assert!(f
            .store
            .initialize_learning_memory_control_with_dispatch(&gate, &mut run, &f.record)
            .is_err());
        let original = f
            .store
            .read_learning_memory_control_original_with_dispatch(
                &gate,
                f.record.project,
                f.record.proposal,
                f.record.original,
            )
            .unwrap();
        if failure == "committed" {
            assert_eq!(original, Some(f.record.clone()));
            assert!(f
                .store
                .learning_memory_controls_activated_with_dispatch(&gate)
                .unwrap());
            assert!(f.counts().0 > before.0);
        } else {
            assert!(original.is_none());
            assert!(!f
                .store
                .learning_memory_controls_activated_with_dispatch(&gate)
                .unwrap());
            assert_eq!(f.counts(), before);
        }
        let counts = f.counts();
        assert_eq!(
            f.store
                .read_learning_memory_control_original_with_dispatch(
                    &gate,
                    f.record.project,
                    f.record.proposal,
                    f.record.original
                )
                .unwrap(),
            original
        );
        assert_eq!(f.counts(), counts);
    }
}

#[test]
fn activated_memory_format_is_verified_in_the_actual_keyed_upgrade_package() {
    let f = Fixture::new();
    let blobs = crate::BlobStore::open(f._directory.path().join("blobs"), &KEY).unwrap();
    assert_eq!(blobs.put(b"metadata fixture").unwrap(), f.record.metadata);
    f.initialize();
    let canonical_root = f._directory.path().canonicalize().unwrap();
    let lock = crate::RetainedApplicationLock::acquire(&canonical_root).unwrap();
    let output = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let destination =
        crate::BackupDestination::open_existing_parent(output.path().join("package")).unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    let mut owner = f
        .store
        .prepare_upgrade_backup(
            &gate,
            crate::UpgradeBackupLocks {
                base: &lock,
                selected: None,
            },
            Uuid::new_v4(),
            &destination,
            crate::BackupOptions::default(),
            || Ok(()),
        )
        .unwrap();
    let verified = owner.create_verified().unwrap();
    assert_eq!(verified.conversation_admission_format(), Some(2));
    assert!(!verified.summary().execution_available);
    verified.revalidate_with_dispatch(&f.store, &gate).unwrap();
    assert_eq!(
        crate::SUPPORTED_CONVERSATION_ADMISSION_FORMATS,
        (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4)
    );
}
#[test]
fn provider_and_memory_activation_orders_authenticate_both_witnesses_and_format_four() {
    for memory_first in [false, true] {
        let f = Fixture::new();
        let blobs = crate::BlobStore::open(f._directory.path().join("blobs"), &KEY).unwrap();
        assert_eq!(blobs.put(b"metadata fixture").unwrap(), f.record.metadata);
        if memory_first {
            f.initialize();
        }
        let lock = crate::RetainedApplicationLock::acquire(f._directory.path()).unwrap();
        let output = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let destination =
            crate::BackupDestination::open_existing_parent(output.path().join("package")).unwrap();
        let gate = f.store.dispatch_guard().unwrap();
        let mut census = f
            .store
            .begin_native_namespace_census_with_dispatch(
                &gate,
                NativeNamespaceSelection::ProviderConnections,
                Uuid::new_v4(),
            )
            .unwrap();
        for _ in 0..1000 {
            if census.progress().unwrap().complete {
                break;
            }
            f.store
                .advance_native_namespace_census_with_dispatch(&gate, &mut census)
                .unwrap();
        }
        assert!(census.progress().unwrap().complete);
        let mut owner = f
            .store
            .prepare_upgrade_backup(
                &gate,
                crate::UpgradeBackupLocks {
                    base: &lock,
                    selected: None,
                },
                Uuid::new_v4(),
                &destination,
                crate::BackupOptions::default(),
                || Ok(()),
            )
            .unwrap();
        let verified = owner.create_verified().unwrap();
        assert_eq!(
            verified.conversation_admission_format(),
            Some(if memory_first { 2 } else { 1 })
        );
        f.store
            .initialize_empty_provider_connections_with_backup_with_dispatch(
                &gate,
                &mut census,
                &verified,
                &[ProjectionGuard {
                    key: CORE.into(),
                    expected_revision: 1,
                }],
            )
            .unwrap();
        drop(owner);
        drop(gate);
        if !memory_first {
            f.warm(NativeNamespaceSelection::LearningProposal {
                project: f.record.project,
                proposal: f.record.proposal,
            });
            f.warm(NativeNamespaceSelection::LearningEvaluation {
                project: f.record.project,
            });
            f.initialize();
        }
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .learning_memory_controls_activated_with_dispatch(&gate)
            .unwrap());
        assert!(f
            .store
            .provider_connections_current_activated_with_dispatch(&gate)
            .unwrap());
        let c = f.store.lock().unwrap();
        assert_eq!(
            c.query_row(
                "SELECT version FROM storage_format_versions WHERE format='conversation_admission'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            4
        );
        crate::verify_schema(&c, &KEY).unwrap();
        for downgrade in [1, 2, 3] {
            c.execute("UPDATE storage_format_versions SET version=?1 WHERE format='conversation_admission'",[downgrade]).unwrap();
            assert!(crate::verify_schema(&c, &KEY).is_err());
        }
    }
}
#[test]
fn memory_publication_cannot_promote_a_provider_bit_without_its_protected_activation() {
    let f = Fixture::new();
    f.store
        .lock()
        .unwrap()
        .execute(
            "UPDATE storage_format_versions SET version=3 WHERE format='conversation_admission'",
            [],
        )
        .unwrap();
    f.warm(NativeNamespaceSelection::LearningProposal {
        project: f.record.project,
        proposal: f.record.proposal,
    });
    f.warm(NativeNamespaceSelection::LearningEvaluation {
        project: f.record.project,
    });
    let mut run = f.census();
    let gate = f.store.dispatch_guard().unwrap();
    let before = f.counts();
    assert!(f
        .store
        .initialize_learning_memory_control_with_dispatch(&gate, &mut run, &f.record)
        .is_err());
    assert_eq!(f.counts(), before);
    assert_eq!(
        f.store
            .lock()
            .unwrap()
            .query_row(
                "SELECT version FROM storage_format_versions WHERE format='conversation_admission'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        3
    );
    assert!(f
        .store
        .provider_connections_current_activated_with_dispatch(&gate)
        .is_err());
}

#[test]
fn first_memory_activation_preserves_completed_sources_and_seeds_only_the_inspected_namespace() {
    for lose_commit_reply in [false, true] {
        let f = Fixture::new();
        let selections = [
            NativeNamespaceSelection::LearningProposal {
                project: f.record.project,
                proposal: f.record.proposal,
            },
            NativeNamespaceSelection::LearningEvaluation {
                project: f.record.project,
            },
        ];
        let prior: Vec<_> = selections
            .iter()
            .map(|selected| {
                f.store
                    .read_native_namespace_current(selected.clone())
                    .unwrap()
                    .unwrap()
            })
            .collect();
        let mut owner = f.census();
        let before = f.counts();
        let gate = f.store.dispatch_guard().unwrap();
        let outcome = f.store.initialize_native_namespace(
            &gate,
            &mut owner,
            &serde_json::to_value(&f.record).unwrap(),
            &f.record.guards,
            &mut |boundary| {
                if lose_commit_reply && boundary == observation::CommitBoundary::Committed {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(outcome.is_err(), lose_commit_reply);
        assert!(owner.consumed);
        assert!(f
            .store
            .learning_memory_controls_activated_with_dispatch(&gate)
            .unwrap());
        assert_eq!(
            f.counts().0,
            before.0 + 6,
            "each public original also retains its private footprint and ordered proof"
        );
        let control_command = selection(f.record.project, f.record.proposal)
            .command(f.record.original)
            .unwrap();
        let public_originals: u64 = f
            .store
            .lock()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM commands WHERE command_id IN (?1,?2)",
                [
                    control_command.as_str(),
                    super::super::memory_activation::COMMAND,
                ],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            public_originals, 2,
            "both exact public originals exist once"
        );
        for (selected, expected) in selections.iter().zip(&prior) {
            assert_eq!(
                f.store
                    .read_native_namespace_current_with_dispatch(&gate, selected.clone())
                    .unwrap()
                    .as_ref(),
                Some(expected),
                "the completed source proof survives without a new scan"
            );
        }
        let selected = selection(f.record.project, f.record.proposal);
        assert_eq!(
            f.store
                .read_native_namespace_current_with_dispatch(&gate, selected.clone())
                .unwrap()
                .unwrap()
                .value,
            serde_json::to_value(&f.record).unwrap()
        );
        let settled_counts = f.counts();
        assert!(f
            .store
            .initialize_learning_memory_control_with_dispatch(&gate, &mut owner, &f.record)
            .is_err());
        assert_eq!(
            f.store
                .read_learning_memory_control_original_with_dispatch(
                    &gate,
                    f.record.project,
                    f.record.proposal,
                    f.record.original
                )
                .unwrap(),
            Some(f.record.clone())
        );
        assert_eq!(f.counts(), settled_counts);
        drop(gate);
        // Neither opening retained history nor a positive original receipt can
        // reconstruct the consumed census or its private current proof.
        let cold = Store::open(f._directory.path().join("projects.db"), &KEY).unwrap();
        let cold_gate = cold.dispatch_guard().unwrap();
        assert_eq!(
            cold.read_learning_memory_control_original_with_dispatch(
                &cold_gate,
                f.record.project,
                f.record.proposal,
                f.record.original
            )
            .unwrap(),
            Some(f.record.clone())
        );
        assert!(matches!(
            cold.read_native_namespace_current_with_dispatch(&cold_gate, selected),
            Err(Error::RequestClaimArchiveUnavailable)
        ));
    }
}
