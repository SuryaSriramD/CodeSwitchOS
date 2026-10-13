//! Shared project erasure fence. Inspect under the Store dispatch gate and bind
//! the returned revision into the same write/admission transaction. An active
//! snapshot alone is never permission for an effect after that gate is released.
use crate::{Error, Result};
use codeswitch_storage::{InventoryOwnership, ProjectionGuard, Store};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProjectLifecycleState {
    Active,
    Deleting,
    Deleted,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectLifecycle {
    pub schema_version: u32,
    pub project_id: Uuid,
    pub generation: u64,
    pub state: ProjectLifecycleState,
}

#[derive(Clone, Debug)]
pub struct ActiveProjectFence {
    pub generation: u64,
    pub projection_guard: ProjectionGuard,
}

/// Authenticated lifecycle observation for maintenance which must distinguish
/// completed deletion from an in-progress fence. Bind its guard to any write.
#[derive(Clone, Debug)]
pub struct ProjectLifecycleSnapshot {
    pub generation: u64,
    pub state: ProjectLifecycleState,
    pub projection_guard: ProjectionGuard,
}

pub fn project_lifecycle_key(project_id: Uuid) -> String {
    format!("project.lifecycle.v1.{project_id}")
}

/// A project with no lifecycle head or retained lifecycle authority is legacy
/// active generation zero. Missing, rolled-back or unauthenticated records are
/// recovery-required, never permission to reopen a deletion fence.
pub fn active_project_fence(store: &Store, project_id: Uuid) -> Result<ActiveProjectFence> {
    let snapshot = project_lifecycle_snapshot(store, project_id)?;
    if snapshot.state != ProjectLifecycleState::Active {
        return Err(Error::Permission(
            "Project data is unavailable while deletion is pending or complete.".into(),
        ));
    }
    Ok(ActiveProjectFence {
        generation: snapshot.generation,
        projection_guard: snapshot.projection_guard,
    })
}

pub fn project_lifecycle_snapshot(
    store: &Store,
    project_id: Uuid,
) -> Result<ProjectLifecycleSnapshot> {
    if project_id.is_nil() {
        return Err(Error::InvalidInput("Project identity is missing.".into()));
    }
    let key = project_lifecycle_key(project_id);
    let projection = store
        .authenticated_latest_projection(&key)
        .map_err(|error| Error::Persistence(error.to_string()))?;
    let (revision, generation, lifecycle_state) = match projection {
        None => (0, 0, ProjectLifecycleState::Active),
        Some(projection) => {
            if projection.ownership != InventoryOwnership::project(project_id.to_string()) {
                return Err(Error::Permission(
                    "Project lifecycle ownership cannot be authenticated.".into(),
                ));
            }
            let state: ProjectLifecycle =
                serde_json::from_value(projection.projection).map_err(|_| {
                    Error::Permission("Project lifecycle cannot be authenticated.".into())
                })?;
            if state.schema_version != 1 || state.project_id != project_id || state.generation == 0
            {
                return Err(Error::Permission(
                    "Project lifecycle cannot be authenticated.".into(),
                ));
            }
            (projection.result.revision, state.generation, state.state)
        }
    };
    Ok(ProjectLifecycleSnapshot {
        generation,
        state: lifecycle_state,
        projection_guard: ProjectionGuard {
            key,
            expected_revision: revision,
        },
    })
}

#[path = "project_lifecycle_current.rs"]
mod current;
pub use current::ProjectLifecycleInspection;

#[path = "project_lifecycle_materialization.rs"]
pub(crate) mod materialization;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_active_and_explicit_active_retain_independent_generation_and_revision() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("lifecycle.db"), &[58; 32]).unwrap();
        let project = Uuid::new_v4();
        let legacy = active_project_fence(&store, project).unwrap();
        assert_eq!(legacy.generation, 0);
        assert_eq!(legacy.projection_guard.expected_revision, 0);
        store.commit_with_inventory(
            &project_lifecycle_key(project),
            0,
            "active",
            &serde_json::json!({"schema_version":1,"project_id":project,"generation":9,"state":"active"}),
            &[],
            &[],
            &[],
            &codeswitch_storage::CommitInventory::project(&project.to_string(), 0)
        ).unwrap();
        let active = active_project_fence(&store, project).unwrap();
        assert_eq!(active.generation, 9);
        assert_eq!(active.projection_guard.expected_revision, 1);
        assert!(store
            .commit_guarded(
                "new-head",
                0,
                "stale-fence",
                &serde_json::json!({}),
                &[],
                &[legacy.projection_guard]
            )
            .is_err());
        assert!(store.load_projection("new-head").unwrap().is_none());
    }

    #[test]
    fn deletion_malformed_and_foreign_lifecycle_records_never_become_legacy_active() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("lifecycle.db"), &[59; 32]).unwrap();
        let project = Uuid::new_v4();
        let variants = [
            serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleting"}),
            serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleted"}),
            serde_json::json!({"schema_version":1,"project_id":Uuid::new_v4(),"generation":1,"state":"active"}),
            serde_json::json!({"schema_version":2,"project_id":project,"generation":1,"state":"active"}),
            serde_json::json!({"schema_version":1,"project_id":project,"generation":-1,"state":"active"}),
            serde_json::json!({"schema_version":1,"project_id":project,"generation":0,"state":"active"}),
            serde_json::json!({}),
        ];
        for (revision, value) in variants.iter().enumerate() {
            store
                .commit_with_inventory(
                    &project_lifecycle_key(project),
                    revision as u64,
                    &format!("state-{revision}"),
                    value,
                    &[],
                    &[],
                    &[],
                    &codeswitch_storage::CommitInventory::project(&project.to_string(), 0),
                )
                .unwrap();
            assert!(active_project_fence(&store, project).is_err());
        }
        assert!(active_project_fence(&store, Uuid::nil()).is_err());
    }

    #[test]
    fn explicit_uninventoried_or_foreign_owned_lifecycle_never_grants_access() {
        for mode in 0..3 {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::open(dir.path().join("lifecycle.db"), &[60; 32]).unwrap();
            let project = Uuid::new_v4();
            let value = serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":"active"});
            if mode == 0 {
                store
                    .commit(&project_lifecycle_key(project), 0, "unproven", &value, &[])
                    .unwrap();
            } else {
                let mut inventory = codeswitch_storage::CommitInventory::project(
                    &(if mode == 1 { Uuid::new_v4() } else { project }).to_string(),
                    0,
                );
                if mode == 2 {
                    inventory.primary.ownership.application = true;
                    inventory.command.ownership.application = true;
                }
                store
                    .commit_with_inventory(
                        &project_lifecycle_key(project),
                        0,
                        "wrong-owner",
                        &value,
                        &[],
                        &[],
                        &[],
                        &inventory,
                    )
                    .unwrap();
            }
            assert!(project_lifecycle_snapshot(&store, project).is_err());
            assert!(active_project_fence(&store, project).is_err());
            assert!(store
                .load_projection(&project_lifecycle_key(project))
                .unwrap()
                .is_some());
        }
    }

    #[test]
    fn lifecycle_companion_cannot_replace_original_primary_authority() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("lifecycle.db"), &[61; 32]).unwrap();
        let project = Uuid::new_v4();
        let key = project_lifecycle_key(project);
        let value = serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":"active"});
        let mut inventory = codeswitch_storage::CommitInventory::project(&project.to_string(), 0);
        inventory.companions.insert(
            key.clone(),
            codeswitch_storage::InventoryAttribution::project(project.to_string()),
        );
        store
            .commit_with_inventory(
                "unrelated-head",
                0,
                "companion-only",
                &serde_json::json!({}),
                &[],
                &[codeswitch_storage::ProjectionUpdate {
                    key,
                    expected_revision: 0,
                    value,
                }],
                &[],
                &inventory,
            )
            .unwrap();
        assert!(project_lifecycle_snapshot(&store, project).is_err());
    }

    #[test]
    fn deletion_authority_stays_fenced_after_head_damage_and_restart() {
        for damage in 0..3 {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("lifecycle.db");
            let store = Store::open(&path, &[62; 32]).unwrap();
            let project = Uuid::new_v4();
            let key = project_lifecycle_key(project);
            for (revision, state) in [(0, "active"), (1, "deleting")] {
                store.commit_with_inventory(
                    &key, revision, state,
                    &serde_json::json!({"schema_version":1,"project_id":project,"generation":revision+1,"state":state}),
                    &[], &[], &[], &codeswitch_storage::CommitInventory::project(&project.to_string(), 0),
                ).unwrap();
            }
            assert!(active_project_fence(&store, project).is_err());
            let connection = rusqlite::Connection::open(&path).unwrap();
            connection
                .pragma_update(None, "key", format!("x'{}'", "3e".repeat(32)))
                .unwrap();
            // Deliberately damage retained records; normal foreign-key guards
            // would prevent this corruption fixture from reaching the reader.
            connection
                .pragma_update(None, "foreign_keys", "OFF")
                .unwrap();
            match damage {
                0 => connection.execute("DELETE FROM projections WHERE projection_key=?1", [&key]).unwrap(),
                1 => connection.execute("UPDATE projections SET revision=1,value_json=(SELECT projection_json FROM commands WHERE command_id='active') WHERE projection_key=?1", [&key]).unwrap(),
                _ => connection.execute("DELETE FROM commands WHERE command_id='deleting'", []).unwrap(),
            };
            assert!(project_lifecycle_snapshot(&store, project).is_err());
            drop(connection);
            drop(store);
            let reopened = Store::open(&path, &[62; 32]).unwrap();
            assert!(
                active_project_fence(&reopened, project).is_err(),
                "damage {damage}"
            );
        }
    }
}
