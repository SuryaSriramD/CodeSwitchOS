//! Real encrypted metadata originals/cuts only. These records grant no worker,
//! filesystem, check execution, or source cleanup authority.
use super::*;
use serde_json::json;
use std::sync::atomic::AtomicBool;
const KEY: [u8; 32] = [213; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    project: Uuid,
    artifact: Uuid,
    workspace: Uuid,
    job: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("state.db"), &KEY).unwrap();
        let app = app();
        store
            .commit_with_inventory(
                CORE,
                0,
                "artifact-check-core",
                &json!({"revision":1}),
                &[],
                &[],
                &[],
                &CommitInventory {
                    primary: app.clone(),
                    command: app,
                    events: vec![],
                    companions: Default::default(),
                },
            )
            .unwrap();
        let f = Self {
            dir,
            store,
            project: Uuid::new_v4(),
            artifact: Uuid::new_v4(),
            workspace: Uuid::new_v4(),
            job: Uuid::new_v4(),
        };
        let source = json!({"job":{"projectId":f.project,"workspaceId":f.workspace,"jobId":f.job}});
        let artifact = json!({"artifactId":f.artifact,"revision":1,"source":source,"workingTreeDigest":"4".repeat(64),"archive":{"snapshotId":"1".repeat(64),"captureDigest":"2".repeat(64),"archiveDigest":"3".repeat(64)}});
        for revision in 1..=4 {
            let body = json!({"revision":revision,"artifactId":f.artifact,"phase":if revision==4{"committed"}else{"reserved"},"source":source,"artifact":artifact});
            let mut events = vec![NewEvent::new(
                format!("worker-artifact:{}", f.artifact),
                "workerArtifactProgress",
                body.clone(),
            )];
            if revision == 4 {
                events.push(NewEvent::new(
                    format!("worker-artifact-head:{}", f.workspace),
                    "workerArtifactHeadChanged",
                    json!({"revision":1,"artifacts":[f.artifact],"source":[f.artifact,4]}),
                ));
            }
            f.store
                .commit_with_inventory(
                    &format!("worker.artifact.journal.v1.{}", f.artifact),
                    revision - 1,
                    &format!("artifact:{}:{revision}", f.artifact),
                    &body,
                    &events,
                    &[],
                    &[],
                    &CommitInventory::project(&f.project.to_string(), events.len()),
                )
                .unwrap();
        }
        f
    }
    fn selection(&self) -> NativeNamespaceSelection {
        NativeNamespaceSelection::ArtifactCheckRequests {
            project: self.project,
        }
    }
    fn value(&self, id: Uuid, owned: bool) -> Value {
        let source = self
            .store
            .load_command_evidence(
                &format!("worker.artifact.journal.v1.{}", self.artifact),
                &format!("artifact:{}:4", self.artifact),
            )
            .unwrap()
            .unwrap();
        let request = json!({"commandId":id,"selection":{"expectedProjectId":self.project},"artifact":{"artifactId":self.artifact,"revision":1,"snapshotId":"1".repeat(64),"captureDigest":"2".repeat(64),"archiveDigest":"3".repeat(64),"workingTreeDigest":"4".repeat(64)}});
        let mut value = json!({"record":{"revision":1,"requestId":id,"request":request,"sourceWorkspaceId":self.workspace,"sourceJobId":self.job,"state":"pendingPrerequisites","workspaceRequirement":"separateValidationAllocation","executionAvailable":false,"artifactPublication":{"commandId":format!("artifact:{}:4",self.artifact),"revision":4,"eventId":source.events[0].id,"eventSequence":source.events[0].sequence}},"requestDigest":hex::encode(Sha256::digest(serde_json::to_vec(&request).unwrap()))});
        if owned {
            value["inventoryVersion"] = json!(1);
        }
        value
    }
    fn guards(&self) -> Vec<ProjectionGuard> {
        vec![
            ProjectionGuard {
                key: CORE.into(),
                expected_revision: 1,
            },
            ProjectionGuard {
                key: format!("project.lifecycle.v1.{}", self.project),
                expected_revision: 0,
            },
        ]
    }
    fn census(&self, id: Uuid) -> NativeNamespaceCensus {
        let gate = self.store.dispatch_guard().unwrap();
        let mut run = self
            .store
            .begin_native_namespace_census_with_dispatch(&gate, self.selection(), id)
            .unwrap();
        for _ in 0..4096 {
            if run.progress().unwrap().complete {
                return run;
            }
            self.store
                .advance_native_namespace_census_with_dispatch(&gate, &mut run)
                .unwrap();
        }
        panic!("bounded artifact-check census");
    }
    fn publish(
        &self,
        id: Uuid,
        revision: u64,
        first: Option<&mut NativeNamespaceCensus>,
    ) -> Result<CommitResult> {
        let gate = self.store.dispatch_guard()?;
        self.store.publish_native_artifact_check_with_dispatch(
            &gate,
            self.project,
            id,
            &self.value(id, true),
            revision,
            &self.guards(),
            first,
            &AtomicBool::new(false),
            Instant::now() + Duration::from_secs(120),
        )
    }
    fn count(&self) -> u64 {
        self.store
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
    fn corrupt(&self, f: impl FnOnce(&Connection)) {
        let c = Connection::open(self.dir.path().join("state.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        f(&c);
    }
}
#[test]
fn actual_complete_cut_publishes_original_and_index_atomically_then_continues_current() {
    let f = Fixture::new();
    let first = Uuid::new_v4();
    let before = f.count();
    assert!(f.publish(first, 0, None).is_err());
    assert_eq!(f.count(), before);
    let mut cut = f.census(first);
    assert_eq!(cut.progress().unwrap().namespace_writes, 0);
    f.publish(first, 0, Some(&mut cut)).unwrap();
    let original = f
        .store
        .read_native_artifact_check_original(f.project, first)
        .unwrap()
        .unwrap();
    assert_eq!(original.events.len(), 2);
    assert_eq!(original.projection["inventoryVersion"], json!(1));
    assert_eq!(
        f.store
            .read_native_namespace_current(f.selection())
            .unwrap()
            .unwrap()
            .revision,
        1
    );
    let after = f.count();
    assert!(f.publish(first, 0, Some(&mut cut)).is_err());
    assert_eq!(f.count(), after);
    let second = Uuid::new_v4();
    f.publish(second, 1, None).unwrap();
    assert_eq!(
        f.store
            .read_native_namespace_current(f.selection())
            .unwrap()
            .unwrap()
            .revision,
        2
    );
    assert_eq!(
        f.store
            .read_native_artifact_check_original(f.project, first)
            .unwrap()
            .unwrap(),
        original
    );
    let inventory = f
        .store
        .authenticated_command_projection(
            &checks::intent_key(first),
            &checks::command(f.project, first),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        inventory.ownership,
        InventoryOwnership::project(f.project.to_string())
    );
    let index = f.store.read_native_artifact_check_index(f.project).unwrap();
    assert_eq!(index.value["requests"], json!([first, second]));
}
#[test]
fn cold_current_requires_real_inspection_and_completed_owner_cannot_cross_store() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    let mut cut = f.census(id);
    f.publish(id, 0, Some(&mut cut)).unwrap();
    let cold = Store::open(f.dir.path().join("state.db"), &KEY).unwrap();
    assert!(cold.read_native_namespace_current(f.selection()).is_err());
    let gate = cold.dispatch_guard().unwrap();
    let mut owner = cold
        .prepare_native_namespace_current_with_dispatch(&gate, f.selection())
        .unwrap()
        .unwrap();
    for _ in 0..4096 {
        if owner.progress().complete {
            break;
        }
        cold.advance_native_namespace_current_with_dispatch(&gate, &mut owner)
            .unwrap();
    }
    assert!(owner.progress().complete);
    assert_eq!(
        cold.read_native_artifact_check_current_owner_with_dispatch(&gate, &owner)
            .unwrap()
            .revision,
        1
    );
    drop(gate);
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .read_native_artifact_check_current_owner_with_dispatch(&gate, &owner)
        .is_err());
}
#[test]
fn exact_legacy_original_is_historical_only_and_remains_byte_identical() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    let value = f.value(id, false);
    let index = json!({"revision":1,"requests":[id]});
    let events = [
        NewEvent::new(
            checks::request_domain(id),
            "artifactCheckRequested",
            value.clone(),
        ),
        NewEvent::new(
            checks::index_domain(f.project),
            "artifactCheckIndexChanged",
            index.clone(),
        ),
    ];
    f.store
        .commit_with_updates(
            &checks::intent_key(id),
            0,
            &checks::command(f.project, id),
            &value,
            &events,
            &[ProjectionUpdate {
                key: checks::index_key(f.project),
                expected_revision: 0,
                value: index,
            }],
            &f.guards(),
        )
        .unwrap();
    let expected = f
        .store
        .load_command_evidence(&checks::intent_key(id), &checks::command(f.project, id))
        .unwrap()
        .unwrap();
    let before = f.count();
    assert_eq!(
        f.store
            .read_native_artifact_check_original(f.project, id)
            .unwrap(),
        Some(expected)
    );
    assert!(f
        .store
        .read_native_namespace_current(f.selection())
        .is_err());
    assert!(f.publish(Uuid::new_v4(), 1, None).is_err());
    assert_eq!(f.count(), before);
    assert!(f
        .store
        .read_native_artifact_check_index(f.project)
        .unwrap()
        .value
        .get("inventoryVersion")
        .is_none());
}
#[test]
fn missing_public_index_and_original_with_protected_survivors_is_not_first_use() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    let mut cut = f.census(id);
    f.publish(id, 0, Some(&mut cut)).unwrap();
    let command = checks::command(f.project, id);
    f.corrupt(|c| {
        assert_eq!(
            c.execute(
                "DELETE FROM projections WHERE projection_key=?1",
                [checks::index_key(f.project)]
            )
            .unwrap(),
            1
        );
        assert_eq!(
            c.execute("DELETE FROM commands WHERE command_id=?1", [&command])
                .unwrap(),
            1
        );
    });
    let before = f.count();
    assert!(f
        .store
        .read_native_artifact_check_original(f.project, id)
        .is_err());
    let gate = f.store.dispatch_guard().unwrap();
    let attempted =
        f.store
            .begin_native_namespace_census_with_dispatch(&gate, f.selection(), Uuid::new_v4());
    if let Ok(mut cut) = attempted {
        let mut denied = false;
        for _ in 0..4096 {
            match f
                .store
                .advance_native_namespace_census_with_dispatch(&gate, &mut cut)
            {
                Err(_) => {
                    denied = true;
                    break;
                }
                Ok(p) if p.complete => {
                    assert!(p.namespace_writes > 0);
                    denied = true;
                    break;
                }
                Ok(_) => {}
            }
        }
        assert!(denied);
    }
    assert_eq!(f.count(), before);
}
#[test]
fn removing_declared_inventory_or_marker_does_not_downgrade_new_original() {
    for remove_marker in [false, true] {
        let f = Fixture::new();
        let id = Uuid::new_v4();
        let mut cut = f.census(id);
        f.publish(id, 0, Some(&mut cut)).unwrap();
        let command = checks::command(f.project, id);
        f.corrupt(|c|{c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)",[&command]).unwrap();c.execute("DELETE FROM data_inventory_records WHERE origin_command_id=?1",[&command]).unwrap();assert_eq!(c.execute("DELETE FROM data_inventory_commits WHERE command_id=?1",[&command]).unwrap(),1);
            if remove_marker{let value=f.value(id,false);assert_eq!(c.execute("UPDATE commands SET projection_json=?1 WHERE command_id=?2",params![value.to_string(),command]).unwrap(),1);c.execute("UPDATE events SET payload_json=?1 WHERE project_id=?2",params![value.to_string(),checks::request_domain(id)]).unwrap();}
        });
        let before = f.count();
        assert!(f
            .store
            .read_native_artifact_check_original(f.project, id)
            .is_err());
        assert_eq!(f.count(), before);
    }
}
#[test]
fn stopped_original_census_is_spent_without_publication_or_replacement() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    let mut cut = f.census(id);
    let before = f.count();
    let gate = f.store.dispatch_guard().unwrap();
    let result = f.store.publish_native_artifact_check_with_dispatch(
        &gate,
        f.project,
        id,
        &f.value(id, true),
        0,
        &f.guards(),
        Some(&mut cut),
        &AtomicBool::new(true),
        Instant::now() + Duration::from_secs(120),
    );
    assert!(result.is_err());
    assert_eq!(f.count(), before);
    drop(gate);
    assert!(f.publish(id, 0, Some(&mut cut)).is_err());
    assert_eq!(f.count(), before);
}

#[test]
fn orphan_native_reserved_request_cannot_preserve_current_cache_or_complete_cold_proof() {
    let f = Fixture::new();
    let first = Uuid::new_v4();
    let mut cut = f.census(first);
    f.publish(first, 0, Some(&mut cut)).unwrap();
    assert!(f
        .store
        .read_native_namespace_current(f.selection())
        .unwrap()
        .is_some());
    let orphan = Uuid::new_v4();
    let value = f.value(orphan, true);
    // Deliberate generic original lacks the required index write and event.
    // It is not an actual check request or a manufactured absence proof.
    f.store
        .commit_with_inventory(
            &checks::intent_key(orphan),
            0,
            &checks::command(f.project, orphan),
            &value,
            &[],
            &[],
            &f.guards(),
            &CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
    let before = f.count();
    assert!(f
        .store
        .read_native_namespace_current(f.selection())
        .is_err());
    let gate = f.store.dispatch_guard().unwrap();
    let mut owner = f
        .store
        .prepare_native_namespace_current_with_dispatch(&gate, f.selection())
        .unwrap()
        .unwrap();
    let mut failed = false;
    for _ in 0..4096 {
        match f
            .store
            .advance_native_namespace_current_with_dispatch(&gate, &mut owner)
        {
            Err(_) => {
                failed = true;
                break;
            }
            Ok(p) => assert!(!p.complete),
        }
    }
    assert!(failed && owner.progress().interrupted);
    assert_eq!(f.count(), before);
}
