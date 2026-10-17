use super::*;
use serde_json::json;
struct Fixture {
    directory: tempfile::TempDir,
    store: Store,
    project: Uuid,
    stopped: AtomicBool,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("selection.db"), &[246; 32]).unwrap();
        store
            .commit_with_inventory(
                "execution.authority.v1",
                0,
                "core",
                &json!({"generation":1}),
                &[],
                &[],
                &[],
                &CommitInventory {
                    primary: InventoryAttribution {
                        ownership: InventoryOwnership {
                            application: true,
                            projects: vec![],
                        },
                        resources: vec![],
                    },
                    command: InventoryAttribution {
                        ownership: InventoryOwnership {
                            application: true,
                            projects: vec![],
                        },
                        resources: vec![],
                    },
                    companions: Default::default(),
                    events: vec![],
                },
            )
            .unwrap();
        Self {
            directory,
            store,
            project: Uuid::new_v4(),
            stopped: AtomicBool::new(false),
        }
    }
    fn owner(&self, archives: bool) -> NativeDesktopSelectionInspection {
        let gate = self.store.dispatch_guard().unwrap();
        let mut owner = self
            .store
            .prepare_native_desktop_selection_inspection_with_dispatch(&gate)
            .unwrap();
        self.finish(&gate, &mut owner);
        if archives {
            self.store
                .prepare_native_desktop_selection_archives_with_dispatch(
                    &gate,
                    &mut owner,
                    self.project,
                )
                .unwrap();
            self.finish(&gate, &mut owner);
        }
        owner
    }
    fn finish(&self, gate: &DispatchGuard<'_>, owner: &mut NativeDesktopSelectionInspection) {
        for _ in 0..2000 {
            if owner.progress().complete {
                return;
            }
            self.store
                .advance_native_desktop_selection_inspection_with_dispatch(gate, owner)
                .unwrap();
        }
        panic!(
            "bounded selection fixture did not complete: {:?}",
            owner.progress()
        );
    }
    fn lifecycle(&self) -> NativeProjectLifecycleRead {
        let gate = self.store.dispatch_guard().unwrap();
        let mut owner = self
            .store
            .prepare_native_project_lifecycle_inspection_with_dispatch(&gate, self.project)
            .unwrap();
        for _ in 0..2000 {
            if owner.progress().complete {
                return self
                    .store
                    .read_native_project_lifecycle_owner_with_dispatch(&gate, &owner)
                    .unwrap();
            }
            self.store
                .advance_native_project_lifecycle_inspection_with_dispatch(&gate, &mut owner)
                .unwrap();
        }
        panic!("lifecycle did not complete");
    }
    fn project(&self) -> Value {
        json!({"id":self.project,"name":"Native selection","rootPath":"/tmp/native-selection","createdAt":"2026-10-15T00:00:00Z"})
    }
    fn recipe(
        &self,
        command: &str,
    ) -> (
        Value,
        Vec<NewEvent>,
        Vec<ProjectionUpdate>,
        Vec<ProjectionGuard>,
        CommitInventory,
    ) {
        let project = self.project();
        let receipt = json!({"commandId":command,"projectId":self.project,"projectRevision":1,"catalogRevision":1,"duplicate":false,"executionAvailable":false});
        let digest = Value::from("b".repeat(64));
        let value = json!({"revision":1,"commandId":command,"requestDigest":digest,"projects":{self.project.to_string():project},"receipt":receipt,"archivedDigest":null});
        let mut updates = vec![ProjectionUpdate {
            key: ACTIVE.into(),
            expected_revision: 0,
            value: fresh_state(&self.project(), 1, &digest),
        }];
        updates.extend(
            learning(self.project)
                .into_iter()
                .map(|(key, value)| ProjectionUpdate {
                    key,
                    expected_revision: 0,
                    value,
                }),
        );
        let mut companions = BTreeMap::new();
        for update in &updates {
            companions.insert(
                update.key.clone(),
                if update.key == ACTIVE {
                    attribution(&self.project()).unwrap()
                } else {
                    InventoryAttribution::project(self.project.to_string())
                },
            );
        }
        let inventory = CommitInventory {
            primary: catalog_attribution(&value).unwrap(),
            command: catalog_attribution(&value).unwrap(),
            companions,
            events: vec![attribution(&self.project()).unwrap()],
        };
        (
            value,
            vec![NewEvent::new(
                "application:projects",
                "localProjectSelected",
                receipt,
            )],
            updates,
            vec![ProjectionGuard {
                key: "execution.authority.v1".into(),
                expected_revision: 1,
            }],
            inventory,
        )
    }
    fn publish(
        &self,
        owner: &NativeDesktopSelectionInspection,
        lifecycle: &[NativeProjectLifecycleRead],
        command: &str,
    ) -> Result<CommitResult> {
        let (value, events, updates, guards, inventory) = self.recipe(command);
        let gate = self.store.dispatch_guard()?;
        self.store.commit_native_desktop_selection_with_dispatch(
            &gate,
            NativeDesktopSelectionTransition {
                source: owner,
                command,
                value: &value,
                events: &events,
                updates: &updates,
                guards: &guards,
                inventory: &inventory,
                lifecycles: lifecycle,
                stopped: &self.stopped,
                deadline: Instant::now() + Duration::from_secs(5),
            },
        )
    }
    fn counts(&self) -> (u64, u64, u64) {
        self.store.lock().unwrap().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM projections),(SELECT count(*) FROM events)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
    }
}
#[test]
fn empty_heads_are_unavailable_until_actual_two_source_scan_completes() {
    let f = Fixture::new();
    let before = f.counts();
    let gate = f.store.dispatch_guard().unwrap();
    let mut owner = f
        .store
        .prepare_native_desktop_selection_inspection_with_dispatch(&gate)
        .unwrap();
    assert!(!owner.progress().complete);
    assert!(f
        .store
        .read_native_desktop_selection_inspection_with_dispatch(&gate, &owner)
        .is_err());
    f.finish(&gate, &mut owner);
    let read = f
        .store
        .read_native_desktop_selection_inspection_with_dispatch(&gate, &owner)
        .unwrap();
    assert!(read.active.is_none() && read.catalog.is_none() && read.archives.is_empty());
    assert_eq!(before, f.counts());
}
#[test]
fn fixed_birth_requires_archive_phase_and_actual_lifecycle_absence() {
    let f = Fixture::new();
    let owner = f.owner(false);
    let lifecycle = f.lifecycle();
    let before = f.counts();
    assert!(f.publish(&owner, &[lifecycle], "selection").is_err());
    assert_eq!(before, f.counts());
    let owner = f.owner(true);
    assert!(f.publish(&owner, &[], "selection").is_err());
    assert_eq!(before, f.counts());
    let lifecycle = f.lifecycle();
    assert!(lifecycle.proven_absent());
    let result = f.publish(&owner, &[lifecycle], "selection").unwrap();
    assert!(!result.duplicate);
    let original = f
        .store
        .read_native_desktop_selection_original("selection")
        .unwrap()
        .unwrap();
    assert_eq!(original.result.revision, 1);
    assert_eq!(original.events.len(), 1);
    let after = f.owner(true);
    let gate = f.store.dispatch_guard().unwrap();
    let read = f
        .store
        .read_native_desktop_selection_inspection_with_dispatch(&gate, &after)
        .unwrap();
    assert_eq!(read.active.unwrap().revision, 1);
    assert_eq!(read.catalog.unwrap().revision, 1);
}
#[test]
fn stopped_or_expired_fresh_write_has_no_effect_but_original_survives_cold_store() {
    let f = Fixture::new();
    let owner = f.owner(true);
    let life = f.lifecycle();
    let before = f.counts();
    f.stopped.store(true, Ordering::Release);
    assert!(f.publish(&owner, &[life], "selection").is_err());
    assert_eq!(before, f.counts());
    f.stopped.store(false, Ordering::Release);
    let life = f.lifecycle();
    f.publish(&owner, &[life], "selection").unwrap();
    let count = f.counts();
    let cold = Store::open(f.directory.path().join("selection.db"), &[246; 32]).unwrap();
    let (value, events, updates, guards, inventory) = f.recipe("selection");
    let gate = cold.dispatch_guard().unwrap();
    f.stopped.store(true, Ordering::Release);
    let result = cold
        .commit_native_desktop_selection_with_dispatch(
            &gate,
            NativeDesktopSelectionTransition {
                source: &owner,
                command: "selection",
                value: &value,
                events: &events,
                updates: &updates,
                guards: &guards,
                inventory: &inventory,
                lifecycles: &[],
                stopped: &f.stopped,
                deadline: Instant::now() - Duration::from_secs(1),
            },
        )
        .unwrap();
    assert!(result.duplicate);
    assert_eq!(count, f.counts());
}
#[test]
fn modified_companion_and_foreign_owner_never_publish() {
    let f = Fixture::new();
    let owner = f.owner(true);
    let life = f.lifecycle();
    let before = f.counts();
    let (value, events, mut updates, guards, inventory) = f.recipe("tampered");
    updates[0].value["snapshot"]["team"] = json!({"status":"running"});
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .commit_native_desktop_selection_with_dispatch(
            &gate,
            NativeDesktopSelectionTransition {
                source: &owner,
                command: "tampered",
                value: &value,
                events: &events,
                updates: &updates,
                guards: &guards,
                inventory: &inventory,
                lifecycles: &[life],
                stopped: &f.stopped,
                deadline: Instant::now() + Duration::from_secs(5)
            }
        )
        .is_err());
    drop(gate);
    assert_eq!(before, f.counts());
    let other = Fixture::new();
    assert!(other.publish(&owner, &[], "foreign").is_err());
}
#[test]
fn actual_lifecycle_write_invalidates_frozen_source_before_selection() {
    let f = Fixture::new();
    let owner = f.owner(true);
    let life = f.lifecycle();
    f.store
        .commit_with_inventory(
            &format!("project.lifecycle.v1.{}", f.project),
            0,
            "delete",
            &json!({"schema_version":1,"project_id":f.project,"generation":1,"state":"deleting"}),
            &[],
            &[],
            &[],
            &CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
    let before = f.counts();
    assert!(f.publish(&owner, &[life], "selection").is_err());
    assert_eq!(before, f.counts());
}
#[test]
fn missing_original_never_becomes_an_unused_selection() {
    let f = Fixture::new();
    let owner = f.owner(true);
    let life = f.lifecycle();
    f.publish(&owner, &[life], "selection").unwrap();
    {
        // Deliberately corrupt only the public original while preserving its
        // protected receipts and inventory. Normal writes keep FK enforcement.
        let connection = f.store.lock().unwrap();
        connection
            .pragma_update(None, "foreign_keys", false)
            .unwrap();
        assert_eq!(
            connection
                .execute("DELETE FROM commands WHERE command_id='selection'", [])
                .unwrap(),
            1
        );
        connection
            .pragma_update(None, "foreign_keys", true)
            .unwrap();
    }
    let before = f.counts();
    assert!(f
        .store
        .read_native_desktop_selection_original("selection")
        .is_err());
    assert!(f.publish(&owner, &[], "selection").is_err());
    assert_eq!(before, f.counts());
}

#[test]
fn existing_selected_project_without_catalogue_does_not_create_fresh_learning_state() {
    let f = Fixture::new();
    let mut original = fresh_state(&f.project(), 1, &Value::from("a".repeat(64)));
    original["eventWatermark"] = json!(1);
    let attribution = attribution(&f.project()).unwrap();
    f.store
        .commit_with_inventory(
            ACTIVE,
            0,
            "existing-selected",
            &original,
            &[NewEvent::new(
                f.project.to_string(),
                "evidence",
                json!({"sequence":1,"simulation":true,"sourceRevision":1}),
            )],
            &[],
            &[],
            &CommitInventory {
                primary: attribution.clone(),
                command: attribution.clone(),
                companions: BTreeMap::new(),
                events: vec![attribution.clone()],
            },
        )
        .unwrap();
    let owner = f.owner(true);
    let life = f.lifecycle();
    let (mut value, mut events, _, guards, _) = f.recipe("select-existing");
    value["receipt"]["projectRevision"] = json!(2);
    events[0].payload = value["receipt"].clone();
    let mut next = original.clone();
    next["snapshot"]["revision"] = json!(2);
    next["lastCommandDigest"] = value["requestDigest"].clone();
    let updates = vec![ProjectionUpdate {
        key: ACTIVE.into(),
        expected_revision: 1,
        value: next,
    }];
    let inventory = CommitInventory {
        primary: catalog_attribution(&value).unwrap(),
        command: catalog_attribution(&value).unwrap(),
        companions: BTreeMap::from([(ACTIVE.into(), attribution.clone())]),
        events: vec![attribution],
    };
    let gate = f.store.dispatch_guard().unwrap();
    assert!(
        !f.store
            .commit_native_desktop_selection_with_dispatch(
                &gate,
                NativeDesktopSelectionTransition {
                    source: &owner,
                    command: "select-existing",
                    value: &value,
                    events: &events,
                    updates: &updates,
                    guards: &guards,
                    inventory: &inventory,
                    lifecycles: &[life],
                    stopped: &f.stopped,
                    deadline: Instant::now() + Duration::from_secs(5)
                }
            )
            .unwrap()
            .duplicate
    );
    for name in learning(f.project).keys() {
        assert!(
            f.store.load_projection(name).unwrap().is_none(),
            "existing project must not acquire fresh default companions"
        );
    }
}

#[test]
fn desktop_cohorts_share_physical_coverage_and_publish_only_completed_lifecycle() {
    let f = Fixture::new();
    let before = f.counts();
    let (originals, physical) = {
        let c = f.store.lock().unwrap();
        let originals: u64 = c
            .query_row(
                "SELECT COUNT(*) FROM commands WHERE projection_key='execution.continuity.head.v1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let mut physical = 0u64;
        for table in [
            "commands",
            "data_inventory_commits",
            "data_inventory_records",
            "projections",
            "events",
            "outbox",
            "event_search",
            "data_inventory_references",
        ] {
            physical += c
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| {
                    r.get::<_, u64>(0)
                })
                .unwrap();
        }
        (originals, physical)
    };
    let gate = f.store.dispatch_guard().unwrap();
    let mut owner = f
        .store
        .prepare_native_desktop_selection_inspection_with_dispatch(&gate)
        .unwrap();
    f.finish(&gate, &mut owner);
    assert_eq!(owner.progress().original_records, 2 * originals);
    assert_eq!(owner.progress().physical_rows, physical);
    assert!(
        !f.store
            .prepare_native_project_lifecycle_inspection_with_dispatch(&gate, f.project)
            .unwrap()
            .progress()
            .complete
    );
    f.store
        .prepare_native_desktop_selection_targets_with_dispatch(
            &gate,
            &mut owner,
            crate::NativeDesktopSelectionTarget::Destination { project: f.project },
        )
        .unwrap();
    assert!(!owner.progress().complete);
    assert!(
        !f.store
            .prepare_native_project_lifecycle_inspection_with_dispatch(&gate, f.project)
            .unwrap()
            .progress()
            .complete
    );
    f.finish(&gate, &mut owner);
    assert_eq!(owner.progress().original_records, 4 * originals);
    assert_eq!(owner.progress().physical_rows, 2 * physical);
    let lifecycle = f
        .store
        .prepare_native_project_lifecycle_inspection_with_dispatch(&gate, f.project)
        .unwrap();
    assert!(lifecycle.progress().complete);
    assert_eq!(lifecycle.progress().physical_rows, 0);
    let read = f
        .store
        .read_native_project_lifecycle_owner_with_dispatch(&gate, &lifecycle)
        .unwrap();
    assert!(read.proven_absent());
    assert_eq!(read.project(), f.project);
    assert_eq!(read.state(), NativeProjectLifecycleState::Active);
    assert_eq!(f.counts(), before);
}

#[test]
fn invalid_removal_cannot_retarget_the_original_desktop_cohort() {
    let f = Fixture::new();
    let before = f.counts();
    let gate = f.store.dispatch_guard().unwrap();
    let mut owner = f
        .store
        .prepare_native_desktop_selection_inspection_with_dispatch(&gate)
        .unwrap();
    f.finish(&gate, &mut owner);
    assert!(f
        .store
        .prepare_native_desktop_selection_targets_with_dispatch(
            &gate,
            &mut owner,
            crate::NativeDesktopSelectionTarget::Remove { project: f.project },
        )
        .is_err());
    assert!(owner.progress().interrupted);
    assert!(!owner.progress().complete);
    assert!(f
        .store
        .prepare_native_desktop_selection_targets_with_dispatch(
            &gate,
            &mut owner,
            crate::NativeDesktopSelectionTarget::Destination { project: f.project },
        )
        .is_err());
    assert!(f
        .store
        .read_native_desktop_selection_inspection_with_dispatch(&gate, &owner)
        .is_err());
    assert_eq!(f.counts(), before);
}

#[test]
fn foreign_and_changed_store_cannot_complete_or_publish_desktop_target_members() {
    let f = Fixture::new();
    let mut owner = f.owner(false);
    let other = Store::open(f.directory.path().join("selection.db"), &[246; 32]).unwrap();
    let other_gate = other.dispatch_guard().unwrap();
    assert!(other
        .prepare_native_desktop_selection_targets_with_dispatch(
            &other_gate,
            &mut owner,
            crate::NativeDesktopSelectionTarget::Destination { project: f.project },
        )
        .is_err());
    drop(other_gate);
    let gate = f.store.dispatch_guard().unwrap();
    f.store
        .prepare_native_desktop_selection_targets_with_dispatch(
            &gate,
            &mut owner,
            crate::NativeDesktopSelectionTarget::Destination { project: f.project },
        )
        .unwrap();
    drop(gate);
    other
        .commit(
            "test.cohort.external",
            0,
            "external",
            &json!({"changed":true}),
            &[],
        )
        .unwrap();
    let before = f.counts();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .advance_native_desktop_selection_inspection_with_dispatch(&gate, &mut owner)
        .is_err());
    assert!(owner.progress().interrupted);
    assert!(f
        .store
        .advance_native_desktop_selection_inspection_with_dispatch(&gate, &mut owner)
        .is_err());
    assert!(
        !f.store
            .prepare_native_project_lifecycle_inspection_with_dispatch(&gate, f.project)
            .unwrap()
            .progress()
            .complete
    );
    assert_eq!(f.counts(), before);
}

#[path = "execution_receipts_desktop_selection_history_tests.rs"]
mod history_tests;
