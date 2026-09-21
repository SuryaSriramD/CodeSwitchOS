//! Broker-only authority primitives. These checks do not constitute native sandboxing.
//! An adapter is not eligible until its OS containment and process lifecycle also qualify.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriterLease {
    pub root: PathBuf,
    pub owner: String,
    pub generation: u64,
}

#[derive(Debug, Default)]
pub struct WorkspaceAuthority {
    active: BTreeMap<PathBuf, WriterLease>,
    last_generation: u64,
}

impl WorkspaceAuthority {
    pub fn acquire(&mut self, root: &Path, owner: &str) -> Result<WriterLease> {
        if owner.is_empty() {
            return Err(Error::InvalidInput("Writer identity is required".into()));
        }
        let root = root
            .canonicalize()
            .map_err(|_| Error::InvalidInput("Workspace must exist".into()))?;
        if !root.is_dir() {
            return Err(Error::InvalidInput("Workspace must be a directory".into()));
        }
        if self
            .active
            .keys()
            .any(|other| root.starts_with(other) || other.starts_with(&root))
        {
            return Err(Error::Permission(
                "Another managed writer owns an overlapping physical workspace".into(),
            ));
        }
        self.last_generation = self
            .last_generation
            .checked_add(1)
            .ok_or_else(|| Error::InvalidState("Writer generation exhausted".into()))?;
        let lease = WriterLease {
            root: root.clone(),
            owner: owner.into(),
            generation: self.last_generation,
        };
        self.active.insert(root, lease.clone());
        Ok(lease)
    }

    pub fn validate(&self, lease: &WriterLease) -> Result<()> {
        if self.active.get(&lease.root) == Some(lease) {
            Ok(())
        } else {
            Err(Error::Permission("Writer authority is stale".into()))
        }
    }

    /// The execution service must establish stop and reconciliation evidence before calling.
    /// A timeout, missing completion event, or expired lease is not that evidence.
    pub fn release_after_reconciliation(&mut self, lease: &WriterLease) -> Result<()> {
        self.validate(lease)?;
        self.active.remove(&lease.root);
        Ok(())
    }

    pub fn active_count(&self) -> usize {
        self.active.len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionState {
    Prepared,
    Dispatched,
    Succeeded,
    Failed,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionIntent {
    pub id: String,
    pub assignment_id: String,
    pub generation: u64,
    pub state: ActionState,
}

impl ActionIntent {
    pub fn transition(&mut self, to: ActionState, generation: u64) -> Result<()> {
        if generation != self.generation {
            return Err(Error::Permission(
                "Action belongs to an obsolete generation".into(),
            ));
        }
        let allowed = matches!(
            (self.state, to),
            (
                ActionState::Prepared,
                ActionState::Dispatched | ActionState::Failed
            ) | (
                ActionState::Dispatched,
                ActionState::Succeeded | ActionState::Failed | ActionState::Unknown
            ) | (
                ActionState::Unknown,
                ActionState::Succeeded | ActionState::Failed
            )
        );
        if !allowed {
            return Err(Error::InvalidState(
                "External action cannot be replayed or returned to prepared state".into(),
            ));
        }
        self.state = to;
        Ok(())
    }

    pub fn recover(&mut self) {
        if self.state == ActionState::Dispatched {
            self.state = ActionState::Unknown;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_and_alias_workspaces_cannot_have_competing_writers() {
        let dir = tempfile::tempdir().unwrap();
        let child = dir.path().join("child");
        std::fs::create_dir(&child).unwrap();
        let mut authority = WorkspaceAuthority::default();
        let lease = authority.acquire(&child, "worker-a").unwrap();
        assert!(authority.acquire(dir.path(), "worker-b").is_err());
        assert!(authority.acquire(&child, "worker-b").is_err());
        #[cfg(unix)]
        {
            let alias = dir.path().join("alias");
            std::os::unix::fs::symlink(&child, &alias).unwrap();
            assert!(authority.acquire(&alias, "worker-c").is_err());
        }
        authority.release_after_reconciliation(&lease).unwrap();
        let fresh = authority.acquire(&child, "child-agent").unwrap();
        assert!(fresh.generation > lease.generation);
        assert!(authority.validate(&lease).is_err());
        authority.release_after_reconciliation(&fresh).unwrap();
        let restored = authority.acquire(&child, "worker-a").unwrap();
        assert!(restored.generation > fresh.generation);
        assert!(authority.validate(&fresh).is_err());
        assert!(authority.validate(&lease).is_err());
    }

    #[test]
    fn independent_workspaces_can_overlap_in_execution() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let mut authority = WorkspaceAuthority::default();
        authority.acquire(a.path(), "a").unwrap();
        authority.acquire(b.path(), "b").unwrap();
        assert_eq!(authority.active_count(), 2);
    }

    #[test]
    fn uncertain_external_effect_is_never_automatically_replayed() {
        let mut action = ActionIntent {
            id: "command".into(),
            assignment_id: "assignment".into(),
            generation: 3,
            state: ActionState::Prepared,
        };
        action.transition(ActionState::Dispatched, 3).unwrap();
        action.recover();
        assert_eq!(action.state, ActionState::Unknown);
        assert!(action.transition(ActionState::Dispatched, 3).is_err());
        assert!(action.transition(ActionState::Succeeded, 2).is_err());
        action.transition(ActionState::Succeeded, 3).unwrap();
        assert!(action.transition(ActionState::Prepared, 3).is_err());
    }
}
