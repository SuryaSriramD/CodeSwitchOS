//! External preparation/status journal only. It never replaces or launches a
//! bundle. Hash-linked historical bytes are not authentication or live authority.
use super::*;
use codeswitch_storage::UpgradeBackupSource;
use sha2::{Digest, Sha256};
use std::path::Path;

#[path = "install_external_codec.rs"]
mod codec;
#[path = "install_exclusion.rs"]
mod exclusion;
pub(crate) use exclusion::InstallCoordinatorSlot;
pub use exclusion::{
    InstallExclusionInspection, InstallExclusionLease, InstallExclusionReceipt,
    InstallExclusionState, PreparedInstallExclusion,
};
#[path = "install_external_fs.rs"]
mod fs;

const MAX_RECORD: usize = 512 * 1024;
const MAX_RECORDS: usize = 2;
const MAX_JOURNAL: usize = MAX_RECORDS * (MAX_RECORD + 4);
const JOURNAL_SECONDS: u64 = 300;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct OwnerBinding {
    request_id: Uuid,
    core_instance: Uuid,
    core_generation: u64,
    preparation_nonce: Uuid,
    preservation_nonce: Uuid,
    artifact_sha256: String,
}
pub(super) fn binding(previous: &PreservedPreviousBundle<'_, '_, '_>) -> OwnerBinding {
    let owner = &previous.owner;
    OwnerBinding {
        request_id: owner.request_id(),
        core_instance: owner.claim.intent.core_instance,
        core_generation: owner.claim.intent.core_generation,
        preparation_nonce: owner.preparation.claim.intent.owner_nonce,
        preservation_nonce: owner.claim.intent.owner_nonce,
        artifact_sha256: owner
            .preparation
            .source
            .original
            .intent
            .artifact
            .sha256
            .clone(),
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JournalBinding {
    exclusion: InstallExclusionReceipt,
    directory: StagingDirectoryObservation,
    device: u64,
    inode: u64,
    nonce: Uuid,
}
/// Exact display/publication input frozen by a live native owner. Copying or
/// deserializing it never acknowledges an update or constructs that owner.
/// A future replacement contract must define a new version before approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FrozenInstallPublicationInput {
    format: u32,
    owner: OwnerBinding,
    journal: JournalBinding,
    inputs: InstallInputObservation,
    publication_digest: String,
    approval_available: bool,
    replacement_available: bool,
}
impl FrozenInstallPublicationInput {
    pub fn request_id(&self) -> Uuid {
        self.owner.request_id
    }
    pub fn digest(&self) -> &str {
        &self.publication_digest
    }
    pub fn inputs(&self) -> &InstallInputObservation {
        &self.inputs
    }
    pub fn approval_available(&self) -> bool {
        false
    }
    pub fn replacement_available(&self) -> bool {
        false
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallJournalObservedState {
    MissingOrUncertain,
    IntentRecorded,
    StoppedBeforeReplacement,
    RecoveryRequired,
}
/// Observed history only, even when all bytes parse. There is no restart owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallJournalInspection {
    pub request_id: Uuid,
    pub state: InstallJournalObservedState,
    pub valid_records: usize,
    pub publication_digest: Option<String>,
    pub original_owner_required: bool,
    pub history_authenticated: bool,
    pub approval_available: bool,
    pub replacement_available: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallJournalReceipt {
    pub request_id: Uuid,
    pub sequence: u64,
    pub record_digest: String,
    pub publication_digest: String,
    pub state: InstallJournalObservedState,
    pub replacement_available: bool,
}
/// One reservation. Neither a path nor a saved journal can create this owner.
/// It continuously borrows the original bundle owner/dispatch guard. Its file
/// is outside every source/package/bundle tree before the snapshot is copied.
pub struct ExternalInstallJournal<'a> {
    file: fs::OriginalFile,
    owner: OwnerBinding,
    binding: JournalBinding,
    validate: Box<dyn Fn() -> Result<()> + 'a>,
    bound: bool,
}
impl PreservedPreviousBundle<'_, '_, '_> {
    pub fn reserve_install_journal<'a>(
        &'a self,
        source: &UpgradeBackupSource<'_>,
        dispatch: &'a DispatchGuard<'_>,
        exclusion: &'a InstallExclusionLease<'_, '_>,
    ) -> Result<ExternalInstallJournal<'a>> {
        self.revalidate_with_dispatch(dispatch)?;
        let directory = exclusion.directory_for(self, dispatch)?;
        let store = self.owner.preparation.service.store;
        if source.request_id() != self.owner.request_id() {
            return Err(refusal(
                "journal backup source belongs to another original UUID",
            ));
        }
        source
            .validate_external_journal_reservation(store, dispatch, &directory.observation().path)
            .map_err(persist)?;
        outside_bundles(self, &directory)?;
        directory.verify()?;
        // One attempt, including a failed open/fsync. No second location or UUID
        // can rescue this original native owner after an uncertain file effect.
        if self.owner.journal_reserved.replace(true) {
            return Err(refusal("original install journal reservation is spent"));
        }
        let owner = binding(self);
        let file = fs::OriginalFile::create(directory, owner.request_id)?;
        source
            .validate_external_journal_reservation(store, dispatch, file.directory_path())
            .map_err(persist)?;
        self.revalidate_with_dispatch(dispatch)?;
        let binding = file.binding(exclusion.receipt());
        Ok(ExternalInstallJournal {
            file,
            owner,
            binding,
            bound: false,
            validate: Box::new(move || {
                exclusion.revalidate()?;
                self.revalidate_with_dispatch(dispatch)
            }),
        })
    }
}
fn outside_bundles(
    previous: &PreservedPreviousBundle<'_, '_, '_>,
    directory: &ArtifactStagingDirectory,
) -> Result<()> {
    let observed = directory.observation();
    let path = &observed.path;
    for root in [
        &previous.owner.source.observation().path,
        &previous.owner.destination.observation().path,
        &previous
            .owner
            .preparation
            .source
            .directory
            .observation()
            .path,
    ] {
        if path.starts_with(root) || root.starts_with(path) {
            return Err(refusal("external journal overlaps an original bundle root"));
        }
    }
    let source = previous.owner.source.observation();
    let retained = previous.owner.destination.observation();
    let candidate = previous.owner.preparation.source.directory.observation();
    if [
        (source.device, source.inode),
        (retained.device, retained.inode),
        (candidate.device, candidate.inode),
    ]
    .contains(&(observed.device, observed.inode))
    {
        return Err(refusal("external journal aliases an original bundle root"));
    }
    Ok(())
}
impl<'owner> ExternalInstallJournal<'owner> {
    /// No bytes are written while binding. The returned owner freezes its exact
    /// input before the first append and retains the original backup capability.
    pub fn bind<'journal, 'inputs>(
        &'journal mut self,
        inputs: &'inputs PreparedInstallInputs<'inputs>,
    ) -> Result<OriginalInstallIntent<'journal, 'inputs, 'owner>> {
        if self.bound {
            return Err(refusal("original journal input is already frozen"));
        }
        (self.validate)()?;
        inputs.revalidate()?;
        inputs.validate_external_root(self.file.directory_path())?;
        if inputs.original_owner() != &self.owner {
            return Err(refusal(
                "external journal and live inputs have different owners",
            ));
        }
        self.file.verify()?;
        let mut frozen = FrozenInstallPublicationInput {
            format: 1,
            owner: self.owner.clone(),
            journal: self.binding.clone(),
            inputs: inputs.observation().clone(),
            publication_digest: String::new(),
            approval_available: false,
            replacement_available: false,
        };
        frozen.publication_digest = codec::publication_digest(&frozen)?;
        codec::validate_input(&frozen)?;
        let intent = codec::encode_first(&frozen)?;
        self.bound = true;
        Ok(OriginalInstallIntent {
            journal: self,
            inputs,
            frozen,
            durable: Vec::new(),
            pending: Some(intent),
            last: None,
            attempted: false,
            deadline: Instant::now() + Duration::from_secs(JOURNAL_SECONDS),
        })
    }
    /// Bounded read-only inspection. Even a complete valid chain is untrusted
    /// history; absent/truncated bytes never mean an unused native request.
    pub fn inspect(
        directory: &ArtifactStagingDirectory,
        request_id: Uuid,
    ) -> Result<InstallJournalInspection> {
        if request_id.is_nil() {
            return Err(refusal("journal UUID is invalid"));
        }
        let bytes = fs::inspect(directory, request_id)?;
        Ok(codec::inspect(bytes.as_deref(), request_id))
    }
}
/// Same-process immutable input publication only. No replacement, launch,
/// restore, approval, detached helper or automatic replay is implemented here.
pub struct OriginalInstallIntent<'journal, 'inputs, 'owner> {
    journal: &'journal mut ExternalInstallJournal<'owner>,
    inputs: &'inputs PreparedInstallInputs<'inputs>,
    frozen: FrozenInstallPublicationInput,
    durable: Vec<u8>,
    pending: Option<codec::EncodedRecord>,
    last: Option<InstallJournalReceipt>,
    attempted: bool,
    deadline: Instant,
}
impl OriginalInstallIntent<'_, '_, '_> {
    pub fn publication_input(&self) -> &FrozenInstallPublicationInput {
        &self.frozen
    }
    fn check(&self) -> Result<()> {
        if Instant::now() >= self.deadline {
            return Err(refusal("original journal deadline expired"));
        }
        (self.journal.validate)()?;
        self.inputs.revalidate()?;
        self.inputs
            .validate_external_root(self.journal.file.directory_path())?;
        self.journal.file.verify()
    }
    /// First call attempts one append; later calls only reconcile those exact
    /// frozen bytes. A missing/partial append is never automatically retried.
    pub fn publish_intent(&mut self) -> Result<InstallJournalReceipt> {
        if let Some(last) = &self.last {
            if self.pending.is_none() {
                return Ok(last.clone());
            }
        }
        self.flush_original()
    }
    pub fn reconcile_original_append(&mut self) -> Result<InstallJournalReceipt> {
        if self.pending.is_none() {
            return self
                .last
                .clone()
                .ok_or_else(|| refusal("no original append is retained"));
        }
        if !self.attempted {
            return Err(refusal("original append has not been attempted"));
        }
        self.flush_original()
    }
    pub fn stop_before_replacement(&mut self) -> Result<InstallJournalReceipt> {
        self.finish(InstallJournalObservedState::StoppedBeforeReplacement)
    }
    pub fn retain_recovery_required(&mut self) -> Result<InstallJournalReceipt> {
        self.finish(InstallJournalObservedState::RecoveryRequired)
    }
    fn finish(&mut self, state: InstallJournalObservedState) -> Result<InstallJournalReceipt> {
        if self.pending.is_some() {
            return Err(refusal("original journal append is unresolved"));
        }
        let last = self
            .last
            .as_ref()
            .ok_or_else(|| refusal("original intent is not durable"))?;
        if last.sequence == MAX_RECORDS as u64 {
            return if last.state == state {
                Ok(last.clone())
            } else {
                Err(refusal("original journal terminal choice is immutable"))
            };
        }
        self.check()?;
        self.pending = Some(codec::encode_terminal(&self.frozen, last, state)?);
        self.attempted = false;
        self.flush_original()
    }
    fn flush_original(&mut self) -> Result<InstallJournalReceipt> {
        self.check()?;
        let pending = self
            .pending
            .as_ref()
            .ok_or_else(|| refusal("no original append is retained"))?;
        let mut expected = self.durable.clone();
        expected.extend_from_slice(&pending.bytes);
        if !self.attempted {
            self.attempted = true;
            self.journal
                .file
                .append_once(&self.durable, &pending.bytes, self.deadline)?;
        }
        // This synchronous file owner has no outstanding process. Exact readback
        // plus fsync confirms only its journal bytes, never bundle settlement.
        self.journal.file.confirm_exact(&expected, self.deadline)?;
        self.check()?;
        let pending = self.pending.take().expect("retained original append");
        self.durable = expected;
        self.last = Some(pending.receipt.clone());
        Ok(pending.receipt)
    }
}

#[cfg(test)]
#[path = "install_external_tests.rs"]
mod tests;
