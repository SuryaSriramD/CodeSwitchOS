use super::*;
use serde_json::json;
struct Fixture {
    _directory: tempfile::TempDir,
    store: Store,
    project: Uuid,
    stopped: std::sync::atomic::AtomicBool,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("project.db"), &[243; 32]).unwrap();
        Self {
            _directory: directory,
            store,
            project: Uuid::new_v4(),
            stopped: std::sync::atomic::AtomicBool::new(false),
        }
    }
    fn value(&self, revision: u64) -> Value {
        json!({"snapshot":{"revision":revision,"project":{"id":self.project,"name":"Exact native metadata","rootPath":"/tmp/native-coordinator-source","createdAt":"2026-10-13T00:00:00Z"},"events":[]},"lastCommandDigest":"a".repeat(64),"eventWatermark":revision})
    }
    fn event(&self, revision: u64) -> NewEvent {
        NewEvent::new(
            self.project.to_string(),
            "evidence",
            json!({"sequence":revision,"simulation":true,"sourceRevision":revision}),
        )
    }
    fn original(&self, legacy: bool) {
        let value = self.value(1);
        let event = self.event(1);
        if legacy {
            self.store
                .commit(ACTIVE, 0, "original", &value, &[event])
                .unwrap();
        } else {
            let a = attribution(value.pointer("/snapshot/project").unwrap()).unwrap();
            self.store
                .commit_with_inventory(
                    ACTIVE,
                    0,
                    "original",
                    &value,
                    &[event],
                    &[],
                    &[],
                    &CommitInventory {
                        primary: a.clone(),
                        command: a.clone(),
                        companions: BTreeMap::new(),
                        events: vec![a],
                    },
                )
                .unwrap();
        }
    }
    fn warm(&self) {
        let gate = self.store.dispatch_guard().unwrap();
        let mut owner = self
            .store
            .prepare_native_namespace_current_with_dispatch(
                &gate,
                NativeNamespaceSelection::DesktopActiveProject,
            )
            .unwrap()
            .unwrap();
        for _ in 0..1000 {
            if owner.progress().complete {
                break;
            }
            self.store
                .advance_native_namespace_current_with_dispatch(&gate, &mut owner)
                .unwrap();
        }
        assert!(owner.progress().complete, "{:?}", owner.progress());
    }
    fn selected(&self) -> Projection {
        let gate = self.store.dispatch_guard().unwrap();
        self.store
            .read_native_desktop_project_current_with_dispatch(&gate)
            .unwrap()
    }
    fn lifecycle(&self) -> ProjectionGuard {
        ProjectionGuard {
            key: format!("project.lifecycle.v1.{}", self.project),
            expected_revision: 0,
        }
    }
    fn counts(&self) -> (u64, u64, u64, u64) {
        let c = self.store.lock().unwrap();
        c.query_row("SELECT (SELECT COUNT(*) FROM commands),(SELECT COUNT(*) FROM events),(SELECT COUNT(*) FROM projections),(SELECT COUNT(*) FROM data_inventory_records)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap()
    }
    fn publish(&self, expected: &Projection, command: &str, revision: u64) -> Result<CommitResult> {
        let gate = self.store.dispatch_guard().unwrap();
        self.store
            .commit_native_desktop_project_transition_with_dispatch(
                &gate,
                NativeDesktopProjectTransition {
                    expected,
                    command,
                    value: &self.value(revision),
                    events: &[self.event(revision)],
                    lifecycle: &self.lifecycle(),
                    core: None,
                    stopped: &self.stopped,
                },
            )
    }
}
#[test]
fn actual_primary_inspection_fixed_transition_and_historical_retry_keep_exact_inventory() {
    let f = Fixture::new();
    f.original(false);
    let historical = f
        .store
        .read_native_desktop_project_original("original")
        .unwrap()
        .unwrap();
    {
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .read_native_desktop_project_current_with_dispatch(&gate)
            .is_err());
    }
    f.warm();
    let expected = f.selected();
    let result = f.publish(&expected, "transition", 2).unwrap();
    assert!(!result.duplicate);
    let current = f.selected();
    assert_eq!(current.value, f.value(2));
    let proof = f
        .store
        .authenticated_command_projection(ACTIVE, "transition")
        .unwrap()
        .unwrap();
    assert_eq!(
        proof.ownership,
        InventoryOwnership::project(f.project.to_string())
    );
    assert_eq!(proof.projection, current.value);
    let counts = f.counts();
    f.stopped.store(true, std::sync::atomic::Ordering::Release);
    assert!(f.publish(&current, "stopped-new", 3).is_err());
    assert!(f.publish(&expected, "transition", 2).unwrap().duplicate);
    assert_eq!(f.counts(), counts);
    assert_eq!(
        f.store
            .read_native_desktop_project_original("original")
            .unwrap()
            .unwrap(),
        historical
    );
    assert_eq!(
        f.store
            .read_native_desktop_project_original("transition")
            .unwrap()
            .unwrap()
            .projection,
        current.value
    );
}
#[test]
fn navigation_companion_is_an_exact_current_source_but_not_a_coordinator_original() {
    let f = Fixture::new();
    f.original(false);
    let mut active = f.value(2);
    active["eventWatermark"] = json!(1);
    let project = active.pointer("/snapshot/project").unwrap();
    let a = attribution(project).unwrap();
    let receipt = json!({"commandId":"navigation","projectId":f.project,"projectRevision":2,"catalogRevision":1,"duplicate":false,"executionAvailable":false});
    let catalog = json!({"revision":1,"commandId":"navigation","requestDigest":"a".repeat(64),"projects":{(f.project.to_string()):project},"receipt":receipt,"archivedDigest":null});
    let catalog_a = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![f.project.to_string()],
        },
        resources: a.resources.clone(),
    };
    f.store
        .commit_with_inventory(
            CATALOG,
            0,
            "navigation",
            &catalog,
            &[NewEvent::new(
                "application:projects",
                "localProjectSelected",
                receipt,
            )],
            &[ProjectionUpdate {
                key: ACTIVE.into(),
                expected_revision: 1,
                value: active.clone(),
            }],
            &[],
            &CommitInventory {
                primary: catalog_a.clone(),
                command: catalog_a,
                companions: BTreeMap::from([(ACTIVE.into(), a.clone())]),
                events: vec![a],
            },
        )
        .unwrap();
    f.warm();
    assert_eq!(f.selected().value, active);
    assert!(f
        .store
        .read_native_desktop_project_original("navigation")
        .is_err());
    let expected = f.selected();
    let mut next = f.value(3);
    next["eventWatermark"] = json!(2);
    let mut event = f.event(3);
    event.payload["sequence"] = json!(2);
    let gate = f.store.dispatch_guard().unwrap();
    assert!(
        !f.store
            .commit_native_desktop_project_transition_with_dispatch(
                &gate,
                NativeDesktopProjectTransition {
                    expected: &expected,
                    command: "after-navigation",
                    value: &next,
                    events: &[event],
                    lifecycle: &f.lifecycle(),
                    core: None,
                    stopped: &f.stopped
                }
            )
            .unwrap()
            .duplicate
    );
}
#[test]
fn legacy_exact_response_is_readable_without_retrofit_but_cannot_supply_fresh_currentness() {
    let f = Fixture::new();
    f.original(true);
    let before = f.counts();
    let saved = f
        .store
        .read_native_desktop_project_original("original")
        .unwrap()
        .unwrap();
    assert_eq!(saved.projection, f.value(1));
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .prepare_native_namespace_current_with_dispatch(
            &gate,
            NativeNamespaceSelection::DesktopActiveProject
        )
        .is_err());
    assert!(f
        .store
        .commit_native_desktop_project_transition_with_dispatch(
            &gate,
            NativeDesktopProjectTransition {
                expected: &Projection {
                    revision: 1,
                    value: f.value(1)
                },
                command: "new",
                value: &f.value(2),
                events: &[f.event(2)],
                lifecycle: &f.lifecycle(),
                core: None,
                stopped: &f.stopped
            }
        )
        .is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn erased_inventory_missing_private_and_forged_primary_never_become_legacy_originals() {
    for damage in 0..4 {
        let f = Fixture::new();
        f.original(false);
        {
            let c = f.store.lock().unwrap();
            c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
            match damage {
                0 => {
                    c.execute(
                        "DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id='original')",
                        [],
                    ).unwrap();
                    c.execute(
                        "DELETE FROM data_inventory_records WHERE origin_command_id='original'",
                        [],
                    )
                    .unwrap();
                    c.execute(
                        "DELETE FROM data_inventory_commits WHERE command_id='original'",
                        [],
                    )
                    .unwrap();
                }
                1 => {
                    c.execute(
                        "DELETE FROM commands WHERE command_id=?1",
                        [footprint::command("original")],
                    )
                    .unwrap();
                }
                2 => {
                    c.execute("UPDATE commands SET projection_json=json_set(projection_json,'$.snapshot.project.id',?1) WHERE command_id='original'",[Uuid::new_v4().to_string()]).unwrap();
                }
                _ => {
                    c.execute("DELETE FROM commands WHERE command_id='original'", [])
                        .unwrap();
                }
            }
        }
        let before = f.counts();
        assert!(
            f.store
                .read_native_desktop_project_original("original")
                .is_err(),
            "damage {damage}"
        );
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn protected_later_original_refuses_old_head_even_after_public_successor_locator_removal() {
    let f = Fixture::new();
    f.original(false);
    f.warm();
    let old = f.selected();
    f.publish(&old, "newer", 2).unwrap();
    {
        let c = f.store.lock().unwrap();
        c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        c.execute(
            "UPDATE projections SET revision=1,value_json=?1 WHERE projection_key=?2",
            params![serde_json::to_string(&old.value).unwrap(), ACTIVE],
        )
        .unwrap();
        // Restore the old public selected inventory as well; intact protected
        // successor/private evidence must still prevent accepting the old head.
        let proof:Value=serde_json::from_str(&c.query_row("SELECT projection_bindings_json FROM data_inventory_commits WHERE command_id='original'",[],|r|r.get::<_,String>(0)).unwrap()).unwrap();
        c.execute("UPDATE data_inventory_records SET origin_command_id='original',content_hash=?1 WHERE record_kind='projection' AND record_id=?2",params![proof.get(ACTIVE).and_then(Value::as_str).unwrap(),ACTIVE]).unwrap();
        c.execute("DELETE FROM commands WHERE command_id='newer'", [])
            .unwrap();
        c.execute(
            "DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id='newer'",
            [],
        )
        .unwrap();
    }
    let before = f.counts();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .read_native_desktop_project_current_with_dispatch(&gate)
        .is_err());
    let prepared = f.store.prepare_native_namespace_current_with_dispatch(
        &gate,
        NativeNamespaceSelection::DesktopActiveProject,
    );
    if let Ok(Some(mut owner)) = prepared {
        let mut refused = false;
        for _ in 0..1000 {
            match f
                .store
                .advance_native_namespace_current_with_dispatch(&gate, &mut owner)
            {
                Err(_) => {
                    refused = true;
                    break;
                }
                Ok(progress) => assert!(!progress.complete),
            }
        }
        assert!(refused);
    }
    assert!(f
        .store
        .commit_native_desktop_project_transition_with_dispatch(
            &gate,
            NativeDesktopProjectTransition {
                expected: &old,
                command: "after-rollback",
                value: &f.value(2),
                events: &[f.event(2)],
                lifecycle: &f.lifecycle(),
                core: None,
                stopped: &f.stopped
            }
        )
        .is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn deleting_deleted_wrong_project_and_foreign_gate_all_refuse_new_metadata() {
    for state in ["deleting", "deleted"] {
        let f = Fixture::new();
        f.original(false);
        f.warm();
        let expected = f.selected();
        let life = f.lifecycle();
        f.store
            .commit_with_inventory(
                &life.key,
                0,
                "lifecycle",
                &json!({"schema_version":1,"project_id":f.project,"generation":1,"state":state}),
                &[],
                &[],
                &[],
                &CommitInventory::project(&f.project.to_string(), 0),
            )
            .unwrap();
        let before = f.counts();
        let gate = f.store.dispatch_guard().unwrap();
        let latest = ProjectionGuard {
            expected_revision: 1,
            ..life
        };
        assert!(f
            .store
            .commit_native_desktop_project_transition_with_dispatch(
                &gate,
                NativeDesktopProjectTransition {
                    expected: &expected,
                    command: "denied",
                    value: &f.value(2),
                    events: &[f.event(2)],
                    lifecycle: &latest,
                    core: None,
                    stopped: &f.stopped
                }
            )
            .is_err());
        assert_eq!(f.counts(), before);
    }
    let f = Fixture::new();
    f.original(false);
    f.warm();
    let expected = f.selected();
    let before = f.counts();
    let other = Fixture::new();
    let foreign = other.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .read_native_desktop_project_current_with_dispatch(&foreign)
        .is_err());
    assert!(f
        .store
        .commit_native_desktop_project_transition_with_dispatch(
            &foreign,
            NativeDesktopProjectTransition {
                expected: &expected,
                command: "foreign",
                value: &f.value(2),
                events: &[f.event(2)],
                lifecycle: &f.lifecycle(),
                core: None,
                stopped: &f.stopped
            }
        )
        .is_err());
    drop(foreign);
    let gate = f.store.dispatch_guard().unwrap();
    let mut wrong = f.value(2);
    wrong["snapshot"]["project"]["id"] = json!(Uuid::new_v4());
    assert!(f
        .store
        .commit_native_desktop_project_transition_with_dispatch(
            &gate,
            NativeDesktopProjectTransition {
                expected: &expected,
                command: "wrong-project",
                value: &wrong,
                events: &[f.event(2)],
                lifecycle: &f.lifecycle(),
                core: None,
                stopped: &f.stopped
            }
        )
        .is_err());
    let mut repeated = f.value(2);
    repeated["eventWatermark"] = json!(1);
    let mut repeated_event = f.event(2);
    repeated_event.payload["sequence"] = json!(1);
    assert!(f
        .store
        .commit_native_desktop_project_transition_with_dispatch(
            &gate,
            NativeDesktopProjectTransition {
                expected: &expected,
                command: "repeated-evidence",
                value: &repeated,
                events: &[repeated_event],
                lifecycle: &f.lifecycle(),
                core: None,
                stopped: &f.stopped
            }
        )
        .is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn saved_native_core_guard_refuses_rotation_at_apply_and_history_never_adopts_current_core() {
    let f = Fixture::new();
    f.original(false);
    let app = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    let inventory = CommitInventory {
        primary: app.clone(),
        command: app,
        companions: BTreeMap::new(),
        events: vec![],
    };
    let rotate = |revision: u64| {
        f.store
            .commit_with_inventory(
                "execution.authority.v1",
                revision - 1,
                &format!("native-core-{revision}"),
                &json!({"revision":revision}),
                &[],
                &[],
                &[],
                &inventory,
            )
            .unwrap();
    };
    rotate(1);
    f.warm();
    let expected = f.selected();
    rotate(2);
    let before = f.counts();
    let publish = |revision: u64, command: &str| {
        let gate = f.store.dispatch_guard().unwrap();
        f.store
            .commit_native_desktop_project_transition_with_dispatch(
                &gate,
                NativeDesktopProjectTransition {
                    expected: &expected,
                    command,
                    value: &f.value(2),
                    events: &[f.event(2)],
                    lifecycle: &f.lifecycle(),
                    core: Some(&ProjectionGuard {
                        key: "execution.authority.v1".into(),
                        expected_revision: revision,
                    }),
                    stopped: &f.stopped,
                },
            )
    };
    assert!(publish(1, "stale-core-transition").is_err());
    assert_eq!(f.counts(), before);
    assert!(!publish(2, "native-transition").unwrap().duplicate);
    let original = f
        .store
        .read_native_desktop_project_original("native-transition")
        .unwrap()
        .unwrap();
    rotate(3);
    let after = f.counts();
    let historical = f
        .store
        .read_native_desktop_project_original("native-transition")
        .unwrap()
        .unwrap();
    assert_eq!(historical.projection, original.projection);
    assert_eq!(historical.result, original.result);
    assert_eq!(f.counts(), after);
}
#[test]
fn native_hydration_page_charges_borrowed_bytes_before_allocating_and_respects_frozen_watermark() {
    let f = Fixture::new();
    f.original(false);
    let mut huge = f.event(2);
    huge.payload["detail"] = Value::String("z".repeat(70000));
    f.store
        .commit(
            "display-budget-fixture",
            0,
            "later-event",
            &json!({"revision":1}),
            &[huge],
        )
        .unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    let budget = f.store.evidence_read_budget(&gate).unwrap();
    let mut remaining = 2 * 1024 * 1024;
    let original = f
        .store
        .replay_native_desktop_project_evidence_with_dispatch(
            &gate,
            &f.project.to_string(),
            0,
            1,
            &mut remaining,
        )
        .unwrap();
    assert_eq!(original.len(), 1);
    assert!(remaining < 2 * 1024 * 1024);
    assert!(f
        .store
        .replay_native_desktop_project_evidence_with_dispatch(
            &gate,
            &f.project.to_string(),
            original[0].sequence,
            2,
            &mut remaining
        )
        .is_err());
    assert_eq!(original[0].payload["sequence"], 1);
    budget.check().unwrap();
}
