//! Retained materialization of an immutable clean merge into its own repository.
use super::*;

/// Observed physical output, with merged-content provenance kept separate from
/// captured-snapshot provenance. `repository.snapshot_id` is the candidate's
/// content digest; `repository.source_head` is None. No captured source is
/// invented. The extra merge manifest records the exact ordered input hashes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergedSnapshotMaterializationObservation {
    pub repository: ManagedRepository,
    pub merge_digest: String,
    pub candidate: MergedSnapshotTreeRecord,
    pub parent_identity: SnapshotMaterializationIdentity,
    pub root_identity: SnapshotMaterializationIdentity,
    pub worktree_files: usize,
    pub directory_count: usize,
    pub file_count: usize,
    pub written_bytes: u64,
    pub estimated_charged_bytes: u64,
    pub charged_bytes: u64,
    pub filesystem_block_bytes: u64,
    pub available_bytes_before: u64,
    pub available_bytes_after: u64,
    pub execution_available: bool,
}

/// One original held destination and one mutation attempt. This is a filesystem
/// primitive; the caller must authenticate artifacts/eligibility and retain the
/// original volume, application lock and admitted lifecycle operation.
///
/// ```compile_fail
/// use codeswitch_workspace::RetainedMergedSnapshotMaterializer;
/// let owner: RetainedMergedSnapshotMaterializer = serde_json::from_str("{}").unwrap();
/// ```
pub struct RetainedMergedSnapshotMaterializer {
    pub(super) inner: RetainedSnapshotMaterializer,
    check_phase: Option<Uuid>,
}

impl RetainedMergedSnapshotMaterializer {
    /// No mutation occurs here. The UUID selects the fixed `integration-UUID`
    /// child of the original held parent; no arbitrary child path is accepted.
    pub fn from_held_parent(
        path: &Path,
        parent_fd: BorrowedFd<'_>,
        destination_id: Uuid,
        policy: SnapshotMaterializationPolicy,
    ) -> Result<Self> {
        let mut inner = RetainedSnapshotMaterializer::from_held_parent(
            path,
            parent_fd,
            destination_id,
            policy,
        )?;
        inner.child = format!("integration-{destination_id}");
        Ok(Self {
            inner,
            check_phase: None,
        })
    }

    pub fn observation(&self) -> Option<&MergedSnapshotMaterializationObservation> {
        self.inner.merged_observation.as_ref()
    }

    pub fn retention(&self) -> SnapshotMaterializationRetention {
        self.inner.retention()
    }

    /// Materializes only the original clean merge, never a caller-provided list
    /// or reconstructed Snapshot. Conflicts and cancellation produce no success.
    /// The first call consumes the attempt even if validation fails before I/O.
    pub fn materialize(
        &mut self,
        merge: &SnapshotMerge,
        options: &VolumeOperationOptions,
    ) -> Result<&MergedSnapshotMaterializationObservation> {
        self.materialize_inner(merge, options, None)
    }
    pub fn materialize_with_gate(
        &mut self,
        merge: &SnapshotMerge,
        options: &VolumeOperationOptions,
        gate: &dyn SnapshotMutationGate,
    ) -> Result<&MergedSnapshotMaterializationObservation> {
        self.materialize_inner(merge, options, Some(gate))
    }
    fn materialize_inner(
        &mut self,
        merge: &SnapshotMerge,
        options: &VolumeOperationOptions,
        gate: Option<&dyn SnapshotMutationGate>,
    ) -> Result<&MergedSnapshotMaterializationObservation> {
        if self.inner.attempted {
            return Err(Error::ReconciliationRequired);
        }
        self.inner.attempted = true;
        let control = Control::new(options)?;
        self.inner.control = Some(control.clone());
        let _wake = DeadlineWake::start(&control)?;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.inner
                .run(MaterializationInput::Merged(merge), &control, gate)
        }))
        .unwrap_or(Err(Error::Integrity));
        if result.is_err() {
            self.inner.merged_observation = None;
        }
        result?;
        self.observation().ok_or(Error::Integrity)
    }

    /// Rechecks exact input identity and every retained output file. The
    /// original Stop/deadline remain authoritative; this does not reacquire a
    /// writer, recreate an owner, release a fence, or authorize execution.
    pub fn verify(&self, merge: &SnapshotMerge, options: &VolumeOperationOptions) -> Result<()> {
        if self.check_phase.is_some() {
            return Err(Error::ReconciliationRequired);
        }
        let original = self.inner.control.as_ref().ok_or(Error::Integrity)?;
        original.check()?;
        let mut control = Control::new(options)?;
        control.deadline = control.deadline.min(original.deadline);
        control.secondary_stop = Some(options.cancellation.clone());
        control.stop = original.stop.clone();
        control.check()?;
        let _wake = DeadlineWake::start(&control)?;
        let observed = self.observation().ok_or(Error::Integrity)?;
        MaterializationInput::Merged(merge).validate(&control)?;
        let candidate = merge.candidate().ok_or(Error::Integrity)?;
        if observed.merge_digest != merge.digest() || &observed.candidate != candidate.record() {
            return Err(Error::Integrity);
        }
        self.inner.verify_tree(&control)?;
        original.check()?;
        if options.cancellation.is_cancelled() {
            return Err(Error::HelperInterrupted(HelperInterruption::Cancelled));
        }
        Ok(())
    }
}

/// One separately bounded filesystem observation phase after exact preparation.
/// It retains the original sticky Stop. This is no native execution permission.
/// No clone, deserialization, path-based constructor or deadline reset exists.
pub struct MergedCheckPhase {
    nonce: Uuid,
    control: Control,
    _wake: DeadlineWake,
}
impl MergedCheckPhase {
    pub fn check(&self) -> Result<()> {
        self.control.check()
    }
    pub fn remaining(&self) -> Result<Duration> {
        self.check()?;
        Ok(self
            .control
            .deadline
            .saturating_duration_since(Instant::now()))
    }
    pub fn cancellation(&self) -> VolumeCancellation {
        self.control.stop.clone()
    }
    pub fn options(&self) -> Result<VolumeOperationOptions> {
        Ok(VolumeOperationOptions {
            timeout: self.remaining()?.min(Duration::from_secs(300)),
            cancellation: self.control.stop.clone(),
            ..VolumeOperationOptions::default()
        })
    }
}
impl RetainedMergedSnapshotMaterializer {
    /// A one-shot phase change, not a retry of materialization. Before this call
    /// the original deadline applies; afterward only the returned token can
    /// verify this same held tree under its independently bounded budget.
    /// The caller must disarm its enclosing preparation timer at this boundary.
    pub fn begin_check_phase(
        &mut self,
        merge: &SnapshotMerge,
        preparation: &VolumeOperationOptions,
        timeout: Duration,
    ) -> Result<MergedCheckPhase> {
        if self.check_phase.is_some() {
            return Err(Error::ReconciliationRequired);
        }
        self.verify(merge, preparation)?;
        if timeout.is_zero() || timeout > Duration::from_secs(3630) {
            return Err(Error::SizeLimit);
        }
        let original = self.inner.control.as_ref().ok_or(Error::Integrity)?;
        original.check()?;
        let nonce = Uuid::new_v4();
        // Consume before allocating the deadline owner. Failure cannot rearm.
        self.check_phase = Some(nonce);
        let control = Control {
            stop: original.stop.clone(),
            secondary_stop: None,
            deadline: Instant::now()
                .checked_add(timeout)
                .ok_or(Error::SizeLimit)?,
        };
        let wake = DeadlineWake::start(&control)?;
        control.check()?;
        Ok(MergedCheckPhase {
            nonce,
            control,
            _wake: wake,
        })
    }
    pub fn verify_check_phase(
        &self,
        merge: &SnapshotMerge,
        phase: &MergedCheckPhase,
    ) -> Result<()> {
        phase.check()?;
        if self.check_phase != Some(phase.nonce) {
            return Err(Error::Integrity);
        }
        let observed = self.observation().ok_or(Error::Integrity)?;
        MaterializationInput::Merged(merge).validate(&phase.control)?;
        if observed.merge_digest != merge.digest()
            || merge
                .candidate()
                .is_none_or(|tree| tree.record() != &observed.candidate)
        {
            return Err(Error::Integrity);
        }
        self.inner.verify_tree(&phase.control)?;
        phase.check()
    }
    /// Borrow only the original root after exact full verification. This never
    /// grants a writer, adopts history, or supplies native containment.
    pub fn verified_check_directory_fd(
        &self,
        merge: &SnapshotMerge,
        phase: &MergedCheckPhase,
    ) -> Result<BorrowedFd<'_>> {
        use std::os::fd::AsFd;
        self.verify_check_phase(merge, phase)?;
        Ok(self
            .inner
            .root
            .as_ref()
            .ok_or(Error::Integrity)?
            .directory
            .as_fd())
    }
}
