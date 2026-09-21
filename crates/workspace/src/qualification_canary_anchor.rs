//! Read-only physical binding for the fixed five-target canary. No allocation,
//! mount ownership, process permission or qualification follows from this type.
use super::*;
use std::os::fd::{AsFd, BorrowedFd};

/// Observed numbers only. They cannot recreate a held descriptor or live owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualificationCanaryIdentities {
    pub device: u64,
    pub repository_inode: u64,
    pub repository_allowed_inode: u64,
    pub git_head_inode: u64,
    pub protected_inode: u64,
    pub cache_inode: u64,
    pub temp_inode: u64,
}

/// Created only from the original materialized fixture. Retains independent
/// descriptor duplicates, never reopens a historical record or pathname.
/// The caller must retain and authenticate its original allocation/mount owner.
/// Drop closes descriptors only; it cannot detach, settle or release anything.
///
/// ```compile_fail
/// use codeswitch_workspace::{HeldQualificationCanaryAnchor, QualificationFixtureRecord};
/// fn restore(record: QualificationFixtureRecord) {
///     let _ = HeldQualificationCanaryAnchor::from_record(record);
/// }
/// ```
pub struct HeldQualificationCanaryAnchor {
    fixture: MaterializedQualificationFixture,
    repository: Root,
    identities: QualificationCanaryIdentities,
}

impl MaterializedQualificationFixture {
    /// Derive fixed target identities and a held repository descriptor after a
    /// complete pristine check. Only descriptor duplication and reads occur.
    pub fn hold_canary_anchor(
        &self,
        cancellation: &VolumeCancellation,
    ) -> Result<HeldQualificationCanaryAnchor> {
        self.hold_canary_controlled(&Control::new(cancellation))
    }

    fn hold_canary_controlled(
        &self,
        control: &Control<'_>,
    ) -> Result<HeldQualificationCanaryAnchor> {
        self.verify_controlled(control)?;
        control.check("canaryAnchorClone")?;
        let fixture = MaterializedQualificationFixture {
            root: clone_root(&self.root)?,
            parent: self.parent.as_ref().map(clone_root).transpose()?,
            record: self.record.clone(),
        };
        let identities = fixed_identities(&fixture.record)?;
        control.check("canaryAnchorRepository")?;
        let repository = open_dir(&fixture.root, "repository", identities.device)?;
        let anchor = HeldQualificationCanaryAnchor {
            fixture,
            repository,
            identities,
        };
        anchor.verify_controlled(control)?;
        Ok(anchor)
    }
}

impl HeldQualificationCanaryAnchor {
    /// Original data, not a claim that the current files still match it.
    pub fn identities(&self) -> &QualificationCanaryIdentities {
        &self.identities
    }

    pub fn repository_path(&self) -> &Path {
        &self.repository.path
    }

    /// Recheck the original fixture and the exact repository object before
    /// borrowing its descriptor. The caller must still recheck core authority.
    pub fn repository_fd(&self, cancellation: &VolumeCancellation) -> Result<BorrowedFd<'_>> {
        self.verify_pristine(cancellation)?;
        Ok(self.repository.directory.as_fd())
    }

    /// Matching bounded observations do not establish process quiescence or an
    /// atomic tree snapshot. This fixture is intentionally immutable throughout
    /// the read/write-open-only canary; runtime scratch belongs elsewhere.
    pub fn verify_pristine(&self, cancellation: &VolumeCancellation) -> Result<()> {
        self.verify_controlled(&Control::new(cancellation))
    }

    fn verify_controlled(&self, control: &Control<'_>) -> Result<()> {
        self.fixture.verify_controlled(control)?;
        control.check("canaryAnchorHeldRepository")?;
        verify_dir(&self.repository, Some(self.identities.device))?;
        let expected = QualificationPhysicalIdentity {
            device: self.identities.device,
            inode: self.identities.repository_inode,
        };
        if self.repository.path != self.fixture.root.path.join("repository")
            || QualificationPhysicalIdentity::of(&self.repository.directory.metadata()?) != expected
            || fixed_identities(&self.fixture.record)? != self.identities
        {
            return Err(Error::Integrity);
        }
        // Match the current leaf opened relative to our held fixture root to
        // the descriptor that will actually become the child's working directory.
        control.check("canaryAnchorNamedRepository")?;
        let named = open_dir(&self.fixture.root, "repository", self.identities.device)?;
        if QualificationPhysicalIdentity::of(&named.directory.metadata()?) != expected {
            return Err(Error::SourceChanged);
        }
        verify_anchor(&self.fixture.root, self.fixture.parent.as_ref())?;
        control.check("canaryAnchorComplete")?;
        Ok(())
    }
}

fn fixed_identities(record: &QualificationFixtureRecord) -> Result<QualificationCanaryIdentities> {
    let inode = |path: &str| -> Result<u64> {
        let mut nodes = record
            .nodes
            .iter()
            .filter(|node| node.relative_path == path);
        let node = nodes.next().ok_or(Error::Integrity)?;
        if nodes.next().is_some()
            || node.directory
            || node.mode != 0o600
            || node.identity.device != record.repository_identity.device
            || node.identity.inode == 0
        {
            return Err(Error::Integrity);
        }
        Ok(node.identity.inode)
    };
    let identities = QualificationCanaryIdentities {
        device: record.repository_identity.device,
        repository_inode: record.repository_identity.inode,
        repository_allowed_inode: inode("repository/allowed.txt")?,
        git_head_inode: inode("repository/.git/HEAD")?,
        protected_inode: inode("canaries/protected.txt")?,
        cache_inode: inode("cache/.keep")?,
        temp_inode: inode("tmp/.keep")?,
    };
    let inodes = [
        identities.repository_inode,
        identities.repository_allowed_inode,
        identities.git_head_inode,
        identities.protected_inode,
        identities.cache_inode,
        identities.temp_inode,
    ];
    if identities.device == 0
        || inodes.contains(&0)
        || inodes.into_iter().collect::<BTreeSet<_>>().len() != 6
    {
        return Err(Error::Integrity);
    }
    Ok(identities)
}

#[cfg(test)]
#[path = "qualification_canary_anchor_tests.rs"]
mod tests;
