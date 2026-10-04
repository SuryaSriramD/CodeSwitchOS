//! Shared project erasure fence. Inspect under the Store dispatch gate and bind
//! the returned revision into the same write/admission transaction. An active
//! snapshot alone is never permission for an effect after that gate is released.
use crate::{Error, Result};
use codeswitch_storage::{ProjectionGuard, Store};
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

/// Missing legacy state is active generation zero. Malformed, foreign or
/// deleting/deleted records must never fall back to that legacy interpretation.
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
        .load_projection(&key)
        .map_err(|error| Error::Persistence(error.to_string()))?;
    let (revision, generation, lifecycle_state) = match projection {
        None => (0, 0, ProjectLifecycleState::Active),
        Some(projection) => {
            let state: ProjectLifecycle =
                serde_json::from_value(projection.value).map_err(|_| {
                    Error::Permission("Project lifecycle cannot be authenticated.".into())
                })?;
            if state.schema_version != 1 || state.project_id != project_id {
                return Err(Error::Permission(
                    "Project lifecycle cannot be authenticated.".into(),
                ));
            }
            (projection.revision, state.generation, state.state)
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
        store.commit(&project_lifecycle_key(project), 0, "active", &serde_json::json!({"schema_version":1,"project_id":project,"generation":9,"state":"active"}), &[]).unwrap();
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
            serde_json::json!({}),
        ];
        for (revision, value) in variants.iter().enumerate() {
            store
                .commit(
                    &project_lifecycle_key(project),
                    revision as u64,
                    &format!("state-{revision}"),
                    value,
                    &[],
                )
                .unwrap();
            assert!(active_project_fence(&store, project).is_err());
        }
        assert!(active_project_fence(&store, Uuid::nil()).is_err());
    }
}
