//! Actual encrypted originals only. These minimal records do not qualify a
//! runtime, authorize a tool, or construct any live response owner.
use super::*;
use serde_json::json;

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    selection: Selection,
    project: Uuid,
    profile: Uuid,
}
impl Fixture {
    fn new(policy: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("tools.db"), &[153; 32]).unwrap();
        Self {
            _dir: dir,
            store,
            selection: if policy {
                Selection::Policies
            } else {
                Selection::Requests(Uuid::new_v4())
            },
            project: Uuid::new_v4(),
            profile: Uuid::new_v4(),
        }
    }
    fn write(&self, revision: u64, owned: bool) -> CommandEvidence {
        let (value, kind, payload) = match self.selection {
            Selection::Policies => (
                json!({"revision":revision,"entries":{format!("{}:{}",self.project,self.profile):{"projectId":self.project,"profileId":self.profile,"revision":revision}},"lastCommandDigest":"a".repeat(64)}),
                "toolPolicyQualified",
                json!({"profileId":self.profile,"revision":revision}),
            ),
            Selection::Requests(dispatch) => (
                json!({"revision":revision,"attempt":{"dispatchId":dispatch,"projectId":self.project},"requests":{}}),
                "toolApprovalRequested",
                json!({"dispatchId":dispatch,"revision":revision}),
            ),
        };
        let events = [NewEvent::new(self.project.to_string(), kind, payload)];
        let command = format!("tool-original-{revision}");
        if owned {
            let mut inventory = CommitInventory::project(&self.project.to_string(), 1);
            if matches!(self.selection, Selection::Policies) {
                let app = InventoryAttribution {
                    ownership: application(),
                    resources: vec![],
                };
                inventory.primary = app.clone();
                inventory.command = app;
            }
            self.store
                .commit_with_inventory(
                    &self.selection.key(),
                    revision - 1,
                    &command,
                    &value,
                    &events,
                    &[],
                    &[],
                    &inventory,
                )
                .unwrap();
        } else {
            self.store
                .commit_guarded(
                    &self.selection.key(),
                    revision - 1,
                    &command,
                    &value,
                    &events,
                    &[],
                )
                .unwrap();
        }
        self.store
            .load_command_evidence(&self.selection.key(), &command)
            .unwrap()
            .unwrap()
    }
    fn read(&self, revision: u64) -> Result<Option<CommandEvidence>> {
        let command = format!("tool-original-{revision}");
        match self.selection {
            Selection::Policies => self.store.read_native_tool_policy_original(&command),
            Selection::Requests(dispatch) => self
                .store
                .read_native_tool_request_original(dispatch, &command),
        }
    }
    fn count(&self) -> u64 {
        self.store
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
}

#[test]
fn fixed_tool_originals_keep_legacy_bytes_and_exact_owned_scope_after_later_writes() {
    for policy in [true, false] {
        for owned in [true, false] {
            let f = Fixture::new(policy);
            let first = f.write(1, owned);
            let second = f.write(2, owned);
            let before = f.count();
            assert_eq!(f.read(1).unwrap().unwrap(), first);
            assert_eq!(f.read(2).unwrap().unwrap(), second);
            assert_eq!(f.count(), before);
            let attribution = f
                .store
                .authenticated_command_projection(&f.selection.key(), "tool-original-1");
            if owned {
                let expected = if policy {
                    application()
                } else {
                    InventoryOwnership::project(f.project.to_string())
                };
                assert_eq!(attribution.unwrap().unwrap().ownership, expected);
                assert_eq!(
                    f.store.event_ownership(first.events[0].sequence).unwrap(),
                    Some(InventoryOwnership::project(f.project.to_string()))
                );
            } else {
                assert!(matches!(attribution, Err(Error::IntegrityFailed)));
            }
            assert!(f
                .store
                .read_native_tool_request_original(Uuid::new_v4(), "tool-original-1")
                .is_err());
            if !policy {
                assert!(f
                    .store
                    .read_native_tool_policy_original("tool-original-1")
                    .is_err());
            }
        }
    }
}

#[test]
fn forged_public_original_and_missing_protected_tool_witnesses_never_return_evidence_or_write() {
    for policy in [true, false] {
        for corruption in [
            "public-command",
            "event-project",
            "private",
            "missing-command",
        ] {
            let f = Fixture::new(policy);
            let original = f.write(1, false);
            {
                let database = f.store.lock().unwrap();
                database.pragma_update(None, "foreign_keys", false).unwrap();
                match corruption {
                    "public-command" => {
                        let mut forged = original.projection;
                        forged["forged"] = json!(true);
                        let bytes = serde_json::to_string(&forged).unwrap();
                        assert_eq!(database.execute("UPDATE commands SET projection_json=?1 WHERE command_id='tool-original-1'", [&bytes]).unwrap(), 1);
                        assert_eq!(
                            database
                                .execute(
                                    "UPDATE projections SET value_json=?1 WHERE projection_key=?2",
                                    params![bytes, f.selection.key()]
                                )
                                .unwrap(),
                            1
                        );
                    }
                    "event-project" => {
                        assert_eq!(
                            database
                                .execute(
                                    "UPDATE events SET project_id=?1 WHERE sequence=?2",
                                    params![
                                        Uuid::new_v4().to_string(),
                                        original.events[0].sequence
                                    ]
                                )
                                .unwrap(),
                            1
                        );
                    }
                    "private" => {
                        assert_eq!(
                            database
                                .execute(
                                    "DELETE FROM projections WHERE projection_key=?1",
                                    [footprint::key("tool-original-1")]
                                )
                                .unwrap(),
                            1
                        );
                    }
                    "missing-command" => {
                        assert_eq!(
                            database
                                .execute(
                                    "DELETE FROM commands WHERE command_id='tool-original-1'",
                                    []
                                )
                                .unwrap(),
                            1
                        );
                    }
                    _ => unreachable!(),
                }
            }
            let before = f.count();
            assert!(f.read(1).is_err(), "{policy} {corruption}");
            assert_eq!(f.count(), before);
        }
    }
}

#[test]
fn erased_new_tool_inventory_cannot_fall_back_to_a_legacy_recipe() {
    for policy in [true, false] {
        let f = Fixture::new(policy);
        let original = f.write(1, true);
        assert_eq!(f.read(1).unwrap().unwrap(), original);
        {
            let database = f.store.lock().unwrap();
            database.pragma_update(None, "foreign_keys", false).unwrap();
            database.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id='tool-original-1')", []).unwrap();
            assert_eq!(database.execute("DELETE FROM data_inventory_records WHERE origin_command_id='tool-original-1'", []).unwrap(), 3);
            assert_eq!(
                database
                    .execute(
                        "DELETE FROM data_inventory_commits WHERE command_id='tool-original-1'",
                        []
                    )
                    .unwrap(),
                1
            );
        }
        let before = f.count();
        // Public original and protected continuity witnesses remain intact.
        assert_eq!(
            f.store
                .load_command_evidence(&f.selection.key(), "tool-original-1")
                .unwrap()
                .unwrap(),
            original
        );
        assert!(matches!(f.read(1), Err(Error::IntegrityFailed)));
        assert_eq!(f.count(), before);
    }
}

#[test]
fn legacy_policy_original_reconstructs_all_three_historical_workspace_guards() {
    let f = Fixture::new(true);
    let guards: Vec<_> = (0..3)
        .map(|i| ProjectionGuard {
            key: format!("test.tool.guard.{i}"),
            expected_revision: 1,
        })
        .collect();
    for guard in &guards {
        f.store
            .commit(
                &guard.key,
                0,
                &format!("create-{}", guard.key),
                &json!({"value":1}),
                &[],
            )
            .unwrap();
    }
    let value = json!({"revision":1,"entries":{format!("{}:{}",f.project,f.profile):{
        "projectId":f.project,"profileId":f.profile,"revision":1,
        "workspaceCapabilities":{"workspace":{"guards":guards}}
    }},"lastCommandDigest":"a".repeat(64)});
    f.store
        .commit_guarded(
            &f.selection.key(),
            0,
            "tool-original-1",
            &value,
            &[NewEvent::new(
                f.project.to_string(),
                "toolPolicyQualified",
                json!({"profileId":f.profile,"revision":1}),
            )],
            &guards,
        )
        .unwrap();
    let original = f.read(1).unwrap().unwrap();
    for guard in &guards {
        f.store
            .commit(
                &guard.key,
                1,
                &format!("advance-{}", guard.key),
                &json!({"value":2}),
                &[],
            )
            .unwrap();
    }
    let before = f.count();
    assert_eq!(f.read(1).unwrap().unwrap(), original);
    assert_eq!(f.count(), before);
    assert!(matches!(
        f.store
            .authenticated_command_projection(&f.selection.key(), "tool-original-1"),
        Err(Error::IntegrityFailed)
    ));
}
