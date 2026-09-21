//! Retained original-checkout filesystem effects for a future durable journal.
//! This trusted Rust primitive supplies neither review/check authority nor IPC.
use super::*;
use crate::{VolumeCancellation, VolumeOperationOptions};
use std::{
    ffi::{CStr, CString},
    io::{Read, Seek, SeekFrom},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
    panic::{catch_unwind, AssertUnwindSafe},
    sync::mpsc,
    time::Instant,
};

#[path = "candidate_application_recovery.rs"]
mod recovery;
pub use recovery::classify_candidate_application_with_journal;

const CHUNK: usize = 64 * 1024;
const MAX_UNION: usize = 100_000;
const MAX_DEPTH: usize = 128;
const XATTR_NAMES: usize = 64;
const XATTR_NAME_BYTES: usize = 127;
const XATTR_LIST_BYTES: usize = 8192;
const XATTR_VALUE_BYTES: usize = 1024 * 1024;
const XATTR_VALUES_BYTES: usize = 4 * 1024 * 1024;
const XATTR_DOMAIN: &[u8] = b"candidateApplicationAccessibleXattrsV1\0";
const XATTR_IMAGE_BYTES: usize = 4_203_115;
const XATTR_RETAINED_BYTES: usize = 64 * 1024 * 1024;

/// Exactly the caller-accessible map observed through flistxattr/fgetxattr.
/// Inaccessible attributes may be omitted; this is not universal fidelity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationAccessibleXattrs {
    pub version: u32,
    pub count: usize,
    pub name_bytes: usize,
    pub value_bytes: usize,
    pub encoded_bytes: usize,
    pub sha256: String,
}
struct XattrImage {
    bytes: Vec<u8>,
    summary: ApplicationAccessibleXattrs,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct DirectoryProof {
    path: String,
    identity: ApplicationIdentity,
    mode: u32,
    uid: u32,
    gid: u32,
    xattrs: ApplicationAccessibleXattrs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationIdentity {
    pub device: u64,
    pub inode: u64,
}
fn identity(m: &fs::Metadata) -> ApplicationIdentity {
    ApplicationIdentity {
        device: m.dev(),
        inode: m.ino(),
    }
}
/// Actual supported metadata sampled from the separately opened directory.
/// The claim supplies its path; these facts do not prove mkdir inode ownership.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationDirectoryObservation {
    pub identity: ApplicationIdentity,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub caller_accessible_xattrs: ApplicationAccessibleXattrs,
}
impl DirectoryProof {
    fn observation(&self) -> ApplicationDirectoryObservation {
        ApplicationDirectoryObservation {
            identity: self.identity.clone(),
            mode: self.mode,
            uid: self.uid,
            gid: self.gid,
            caller_accessible_xattrs: self.xattrs.clone(),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationFileObservation {
    pub caller_accessible_xattrs: ApplicationAccessibleXattrs,
    pub identity: ApplicationIdentity,
    pub fingerprint: FileFingerprint,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationChange {
    pub path: String,
    pub before: Option<ApplicationFileObservation>,
    pub after: Option<FileFingerprint>,
    pub installed_mode: Option<u32>,
    pub original_parent_digest: String,
    pub original_parent_depth: usize,
    /// Same-parent reserved spelling; never a caller-supplied path.
    pub retained_name: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationManifest {
    pub version: u32,
    pub operation_id: uuid::Uuid,
    pub root: ApplicationIdentity,
    pub baseline_capture_digest: String,
    pub merge_digest: String,
    pub git_binding: String,
    pub changes: Vec<ApplicationChange>,
    pub before_image_bytes: u64,
    pub before_xattr_bytes: usize,
    pub production_authorized: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ApplicationEffectKind {
    CreateParent,
    StageFile,
    Add,
    Exchange,
    Displace,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationClaim {
    pub operation_id: uuid::Uuid,
    pub manifest_digest: String,
    pub sequence: u64,
    pub change_index: usize,
    pub kind: ApplicationEffectKind,
    pub path: String,
    pub retained_name: Option<String>,
    pub parent: ApplicationIdentity,
    pub original: Option<ApplicationFileObservation>,
    pub staged: Option<ApplicationFileObservation>,
    pub after: Option<FileFingerprint>,
    pub installed_mode: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationObservation {
    pub claim: ApplicationClaim,
    /// Entry is recorded before any call that could mutate the filesystem.
    pub entered: bool,
    /// None means the relevant namespace syscall was not reached or unwound.
    pub namespace_returned_success: Option<bool>,
    pub completed: bool,
    pub callback_returned_success: bool,
    pub duplicate_token_attempt: bool,
    /// mkdir success and this opened identity are separate facts, not inode ownership proof.
    pub opened_directory: Option<ApplicationIdentity>,
    pub opened_directory_metadata: Option<ApplicationDirectoryObservation>,
    pub directory_creation_identity_proven: bool,
    pub target_sampled: bool,
    pub retained_sampled: bool,
    pub target: Option<ApplicationFileObservation>,
    pub retained: Option<ApplicationFileObservation>,
    pub failure: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplicationProgress {
    Prepared,
    ClaimPending,
    ObservationPending,
    Advancing,
    Complete,
    ReconciliationRequired,
}

/// Low-level trusted callback contract, not a production approval interface.
/// Before running the first token, persist the complete manifest and exact before
/// images. Before every token, durably commit its *same* claim and fresh domain
/// guards. Namespace tokens contain only bounded metadata checks and one syscall;
/// StageFile performs bounded I/O and must run outside a global Store lock.
/// An observation error retains identical bytes; acknowledge them before any next
/// effect. Returning Ok without running the token never advances the owner.
pub trait ApplicationJournal {
    fn with_claim(
        &mut self,
        claim: &ApplicationClaim,
        effect: &mut ClaimedApplicationEffect<'_>,
    ) -> Result<()>;
    fn record_observation(&mut self, observation: &ApplicationObservation) -> Result<()>;
}
/// No constructor, Clone, Deserialize, or escape from the original callback.
pub struct ClaimedApplicationEffect<'a> {
    entered: bool,
    duplicate: bool,
    succeeded: bool,
    failure: Option<String>,
    work: &'a mut dyn FnMut() -> Result<()>,
}
impl ClaimedApplicationEffect<'_> {
    pub fn run(&mut self) -> Result<()> {
        if self.entered {
            self.duplicate = true;
            return Err(Error::ReconciliationRequired);
        }
        self.entered = true;
        let result = (self.work)();
        self.succeeded = result.is_ok();
        self.failure = result.as_ref().err().map(error_label);
        result
    }
}
fn error_label(e: &Error) -> String {
    // No caller text, arbitrary path, or unbounded OS message in durable output.
    match e {
        Error::Io(e) => format!("io:{:?}:{}", e.kind(), e.raw_os_error().unwrap_or(0)),
        Error::HelperInterrupted(_) => "stoppedOrExpired".into(),
        Error::SourceChanged => "sourceChanged".into(),
        Error::SizeLimit => "sourceLimit".into(),
        Error::Unsupported(_) => "unsupported".into(),
        _ => "integrityOrReconciliation".into(),
    }
}
struct DeadlineWake(Option<mpsc::SyncSender<()>>);
impl Drop for DeadlineWake {
    fn drop(&mut self) {
        self.0.take();
    }
}
struct Control {
    stop: VolumeCancellation,
    deadline: Instant,
    _wake: DeadlineWake,
}
impl Control {
    fn new(options: &VolumeOperationOptions) -> Result<Self> {
        if options.timeout.is_zero() {
            return Err(Error::SizeLimit);
        }
        let deadline = Instant::now()
            .checked_add(options.timeout)
            .ok_or(Error::SizeLimit)?;
        let stop = options.cancellation.clone();
        let wake_stop = stop.clone();
        let (send, recv) = mpsc::sync_channel(0);
        std::thread::Builder::new()
            .name("candidate-application-deadline".into())
            .spawn(move || {
                if matches!(
                    recv.recv_timeout(deadline.saturating_duration_since(Instant::now())),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    wake_stop.cancel();
                }
            })?;
        Ok(Self {
            stop,
            deadline,
            _wake: DeadlineWake(Some(send)),
        })
    }

    fn check(&self, point: &'static str) -> Result<()> {
        #[cfg(all(test, target_os = "macos"))]
        tests::checkpoint(&self.stop, point)?;
        #[cfg(not(all(test, target_os = "macos")))]
        let _ = point;
        if Instant::now() >= self.deadline {
            self.stop.cancel();
        }
        check_cancellation(Some(&self.stop))
    }
    fn options(&self) -> Result<VolumeOperationOptions> {
        self.check("budget")?;
        Ok(VolumeOperationOptions {
            timeout: self.deadline.saturating_duration_since(Instant::now()),
            cancellation: self.stop.clone(),
            ..VolumeOperationOptions::default()
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp(u64, u64, u64, u32, u32, u32, u64, i64, i64, i64, i64);
fn stamp(m: &fs::Metadata) -> Stamp {
    Stamp(
        m.dev(),
        m.ino(),
        m.len(),
        m.mode(),
        m.uid(),
        m.gid(),
        m.nlink(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}
struct Parent {
    file: File,
    ancestry: Vec<DirectoryProof>,
    stamps: Vec<Stamp>,
}
struct Pending {
    claim: ApplicationClaim,
    parent: Parent,
    original: Option<File>,
    original_stamp: Option<Stamp>,
    staged_stamp: Option<Stamp>,
    namespace_returned_success: Option<bool>,
    opened_directory: Option<File>,
    opened_directory_identity: Option<ApplicationIdentity>,
    opened_directory_proof: Option<DirectoryProof>,
    observed_target: Option<(File, ApplicationFileObservation)>,
    observed_retained: Option<(File, ApplicationFileObservation)>,
    target_sampled: bool,
    retained_sampled: bool,
    observation: Option<ApplicationObservation>,
    observation_acked: bool,
}
/// Original root, deadline, Stop, in-flight files and pending acknowledgment are
/// retained together. Drop only closes handles and latches Stop; it never cleans
/// up, restores, unlinks, or infers that a displaced inode has stopped changing.
pub struct RetainedCandidateApplication<'a> {
    baseline: &'a Snapshot,
    merge: &'a SnapshotMerge,
    root: Root,
    control: Control,
    manifest: ApplicationManifest,
    manifest_digest: String,
    active_ancestors: Vec<DirectoryProof>,
    before_xattrs: Vec<Option<XattrImage>>,
    staged_xattrs: Option<XattrImage>,
    change_index: usize,
    sequence: u64,
    staged: Option<File>,
    pending: Option<Pending>,
    terminal: bool,
    complete: bool,
}
impl Drop for RetainedCandidateApplication<'_> {
    fn drop(&mut self) {
        self.control.stop.cancel();
    }
}
impl RetainedCandidateApplication<'_> {
    pub fn manifest(&self) -> &ApplicationManifest {
        &self.manifest
    }
    pub fn manifest_digest(&self) -> &str {
        &self.manifest_digest
    }
    pub fn stop_token(&self) -> VolumeCancellation {
        self.control.stop.clone()
    }
    pub fn before_image(&self, path: &str) -> Option<&[u8]> {
        self.manifest
            .changes
            .iter()
            .find(|c| c.path == path && c.before.is_some())?;
        self.baseline
            .entries
            .binary_search_by(|e| e.path.as_str().cmp(path))
            .ok()
            .map(|i| self.baseline.entries[i].data.as_slice())
    }
    /// Exact compact before metadata, retained once. The trusted journal must
    /// encrypt/persist it with before_image before entering the first effect.
    pub fn before_xattrs(&self, path: &str) -> Option<&[u8]> {
        let index = self
            .manifest
            .changes
            .binary_search_by(|c| c.path.as_str().cmp(path))
            .ok()?;
        self.before_xattrs
            .get(index)?
            .as_ref()
            .map(|image| image.bytes.as_slice())
    }
    pub fn pending_claim(&self) -> Option<&ApplicationClaim> {
        self.pending.as_ref().map(|p| &p.claim)
    }
    pub fn pending_observation(&self) -> Option<&ApplicationObservation> {
        self.pending
            .as_ref()
            .filter(|p| !p.observation_acked)
            .and_then(|p| p.observation.as_ref())
    }
    pub fn progress(&self) -> ApplicationProgress {
        if self.pending_observation().is_some() {
            ApplicationProgress::ObservationPending
        } else if self.terminal {
            ApplicationProgress::ReconciliationRequired
        } else if self.complete {
            ApplicationProgress::Complete
        } else if self.pending.is_some() {
            ApplicationProgress::ClaimPending
        } else if self.sequence == 0 {
            ApplicationProgress::Prepared
        } else {
            ApplicationProgress::Advancing
        }
    }
    /// At most one new native effect per call. Pending observation retries never
    /// invoke with_claim or consult current eligibility; they save history only.
    pub fn advance(
        &mut self,
        journal: &mut impl ApplicationJournal,
    ) -> Result<ApplicationProgress> {
        if self.pending_observation().is_some() {
            return self.acknowledge(journal);
        }
        if self.terminal {
            return Err(Error::ReconciliationRequired);
        }
        if self.complete {
            return Ok(ApplicationProgress::Complete);
        }
        self.control.check("advance")?;
        if self.change_index == self.manifest.changes.len() {
            self.verify_git()?;
            self.complete = true;
            return Ok(ApplicationProgress::Complete);
        }
        if self.pending.is_none() {
            self.pending = Some(self.prepare_pending()?);
        }
        // A failed callback before token entry retains this exact claim/parents.
        self.verify_git()?;
        let mut pending = self.pending.take().ok_or(Error::Integrity)?;
        let claim = pending.claim.clone();
        let (entered, duplicate, succeeded, failure, callback_ok) = {
            let mut work = || self.perform(&mut pending);
            let mut effect = ClaimedApplicationEffect {
                entered: false,
                duplicate: false,
                succeeded: false,
                failure: None,
                work: &mut work,
            };
            let callback =
                catch_unwind(AssertUnwindSafe(|| journal.with_claim(&claim, &mut effect)));
            let callback_ok = matches!(callback, Ok(Ok(())));
            let failure = effect.failure.clone().or_else(|| match &callback {
                Ok(Err(e)) => Some(error_label(e)),
                Err(_) => Some("callbackUnwound".into()),
                _ => None,
            });
            (
                effect.entered,
                effect.duplicate,
                effect.succeeded,
                failure,
                callback_ok,
            )
        };
        if !entered {
            self.pending = Some(pending);
            return Err(Error::ReconciliationRequired);
        }
        // Observe outside the claim callback/Store critical section. Any fault
        // poisons acceptance even if later reads happen to match the candidate.
        let observed = catch_unwind(AssertUnwindSafe(|| self.observe_effect(&mut pending)));
        let (verified, observe_error) = match observed {
            Ok(Ok(())) => (true, None),
            Ok(Err(e)) => (false, Some(error_label(&e))),
            Err(_) => (false, Some("observationUnwound".into())),
        };
        let target = pending.observed_target.as_ref().map(|(_, o)| o.clone());
        let retained = pending.observed_retained.as_ref().map(|(_, o)| o.clone());
        let completed = succeeded && callback_ok && !duplicate && verified;
        if !completed {
            self.terminal = true;
        }
        pending.observation = Some(ApplicationObservation {
            claim,
            entered,
            namespace_returned_success: pending.namespace_returned_success,
            completed,
            callback_returned_success: callback_ok,
            duplicate_token_attempt: duplicate,
            opened_directory: pending.opened_directory_identity.clone(),
            opened_directory_metadata: pending
                .opened_directory_proof
                .as_ref()
                .map(DirectoryProof::observation),
            directory_creation_identity_proven: false,
            target_sampled: pending.target_sampled,
            retained_sampled: pending.retained_sampled,
            target,
            retained,
            failure: failure.or(observe_error),
        });
        self.pending = Some(pending);
        self.acknowledge(journal)
    }
    fn acknowledge(
        &mut self,
        journal: &mut impl ApplicationJournal,
    ) -> Result<ApplicationProgress> {
        let observation = self.pending_observation().ok_or(Error::Integrity)?;
        match catch_unwind(AssertUnwindSafe(|| journal.record_observation(observation))) {
            Ok(result) => result?,
            Err(_) => return Err(Error::ReconciliationRequired),
        }
        self.pending
            .as_mut()
            .ok_or(Error::Integrity)?
            .observation_acked = true;
        if self.terminal {
            return Ok(ApplicationProgress::ReconciliationRequired);
        }
        let pending = self.pending.take().ok_or(Error::Integrity)?;
        match pending.claim.kind {
            ApplicationEffectKind::CreateParent => {
                let proof = pending.opened_directory_proof.ok_or(Error::Integrity)?;
                self.active_ancestors = pending.parent.ancestry;
                self.active_ancestors.push(proof);
            }
            ApplicationEffectKind::StageFile => {
                self.active_ancestors = pending.parent.ancestry;
            }
            _ => {
                self.active_ancestors = pending.parent.ancestry;
                self.change_index += 1;
                self.staged.take();
                self.staged_xattrs.take();
            }
        }
        self.sequence = self.sequence.checked_add(1).ok_or(Error::SizeLimit)?;
        Ok(self.progress())
    }
    fn verify_git(&self) -> Result<()> {
        self.control.check("git")?;
        if candidate_destination::application_git_binding(&self.root, &self.control.options()?)?
            != self.manifest.git_binding
        {
            return Err(Error::SourceChanged);
        }
        Ok(())
    }
    fn after_bytes(&self, index: usize) -> Result<&[u8]> {
        let path = &self.manifest.changes[index].path;
        self.merge
            .candidate()
            .ok_or(Error::Integrity)?
            .materialization_entries()
            .binary_search_by(|e| e.path.cmp(path))
            .ok()
            .map(|i| {
                self.merge.candidate().unwrap().materialization_entries()[i]
                    .data
                    .as_slice()
            })
            .ok_or(Error::Integrity)
    }
    fn prepare_pending(&self) -> Result<Pending> {
        self.verify_git()?;
        let change = &self.manifest.changes[self.change_index];
        let components: Vec<_> = change.path.split('/').collect();
        let mut file = self.root.directory.try_clone()?;
        let mut ancestry = vec![observe_directory(&file, String::new(), &self.control)?];
        let mut prefix = String::new();
        let mut missing = None;
        for (index, component) in components.iter().take(components.len() - 1).enumerate() {
            self.control.check("bind-parent")?;
            if index == change.original_parent_depth
                && digest(&("applicationParentsV2", &ancestry), &self.control)?
                    != change.original_parent_digest
            {
                return Err(Error::SourceChanged);
            }
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(component);
            if index >= change.original_parent_depth {
                match self.active_ancestors.get(index + 1) {
                    Some(old) if old.path == prefix => {
                        exact_name(&file, component, &self.control)?;
                        let next = open_at(&file, component, true, false)?;
                        let proof = observe_directory(&next, prefix.clone(), &self.control)?;
                        verify_named(&file, component, &next)?;
                        if proof != *old {
                            return Err(Error::SourceChanged);
                        }
                        ancestry.push(proof);
                        file = next;
                    }
                    _ => {
                        require_absent(&file, component)?;
                        missing = Some(prefix.clone());
                        break;
                    }
                }
            } else {
                exact_name(&file, component, &self.control)?;
                let next = open_at(&file, component, true, false)?;
                let proof = observe_directory(&next, prefix.clone(), &self.control)?;
                verify_named(&file, component, &next)?;
                ancestry.push(proof);
                file = next;
            }
        }
        if ancestry.len() - 1 == change.original_parent_depth
            && digest(&("applicationParentsV2", &ancestry), &self.control)?
                != change.original_parent_digest
        {
            return Err(Error::SourceChanged);
        }
        let (path, kind) = if let Some(path) = missing {
            (path, ApplicationEffectKind::CreateParent)
        } else if change.after.is_some() && self.staged.is_none() {
            (change.path.clone(), ApplicationEffectKind::StageFile)
        } else {
            (
                change.path.clone(),
                match (&change.before, &change.after) {
                    (None, Some(_)) => ApplicationEffectKind::Add,
                    (Some(_), Some(_)) => ApplicationEffectKind::Exchange,
                    (Some(_), None) => ApplicationEffectKind::Displace,
                    _ => return Err(Error::Integrity),
                },
            )
        };
        let mut parent = Parent {
            file,
            ancestry,
            stamps: Vec::new(),
        };
        parent.stamps = verify_parent(&self.root, &parent, &self.control)?;
        let original = if kind == ApplicationEffectKind::CreateParent {
            require_absent(&parent.file, leaf(&path)?)?;
            None
        } else {
            let original = read_named_image(
                &parent.file,
                leaf(&path)?,
                self.baseline.limits.max_file_bytes,
                &self.control,
            )?;
            if original.as_ref().map(|(_, o, _)| o) != change.before.as_ref()
                || !images_equal(
                    original.as_ref().map(|(_, _, image)| image),
                    self.before_xattrs[self.change_index].as_ref(),
                    &self.control,
                )?
            {
                return Err(Error::SourceChanged);
            }
            original.map(|(f, _, _)| f)
        };
        let auxiliary = if kind == ApplicationEffectKind::CreateParent {
            None
        } else {
            Some(change.retained_name.clone())
        };
        if let Some(name) = &auxiliary {
            if let Some(staged) = &self.staged {
                verify_named(&parent.file, name, staged)?;
            } else {
                require_absent(&parent.file, name)?;
            }
        }
        let staged = self
            .staged
            .as_ref()
            .map(|f| {
                let (observation, image) = observe_file_image(
                    f,
                    self.after_bytes(self.change_index)?.len() as u64,
                    &self.control,
                )?;
                self.require_after(Some(&observation), f)?;
                if !images_equal(Some(&image), self.staged_xattrs.as_ref(), &self.control)? {
                    return Err(Error::SourceChanged);
                }
                Ok(observation)
            })
            .transpose()?;
        let claim = ApplicationClaim {
            operation_id: self.manifest.operation_id,
            manifest_digest: self.manifest_digest.clone(),
            sequence: self.sequence,
            change_index: self.change_index,
            kind,
            path,
            retained_name: auxiliary,
            parent: identity(&parent.file.metadata()?),
            original: change.before.clone(),
            staged,
            after: change.after.clone(),
            installed_mode: change.installed_mode,
        };
        let original_stamp = original
            .as_ref()
            .map(|f| f.metadata().map(|m| stamp(&m)))
            .transpose()?;
        let staged_stamp = self
            .staged
            .as_ref()
            .map(|f| f.metadata().map(|m| stamp(&m)))
            .transpose()?;
        Ok(Pending {
            claim,
            parent,
            original,
            original_stamp,
            staged_stamp,
            namespace_returned_success: None,
            opened_directory: None,
            opened_directory_identity: None,
            opened_directory_proof: None,
            observed_target: None,
            observed_retained: None,
            target_sampled: false,
            retained_sampled: false,
            observation: None,
            observation_acked: false,
        })
    }
    fn perform(&mut self, pending: &mut Pending) -> Result<()> {
        self.control.check("before-effect")?;
        verify_parent_stamps(&self.root, &pending.parent, &self.control)?;
        let target = leaf(&pending.claim.path)?;
        if let Some(original) = &pending.original {
            if Some(stamp(&original.metadata()?)) != pending.original_stamp {
                return Err(Error::SourceChanged);
            }
            verify_named(&pending.parent.file, target, original)?;
        } else {
            require_absent(&pending.parent.file, target)?;
        }
        if let Some(staged) = &self.staged {
            if Some(stamp(&staged.metadata()?)) != pending.staged_stamp {
                return Err(Error::SourceChanged);
            }
            verify_named(
                &pending.parent.file,
                pending
                    .claim
                    .retained_name
                    .as_deref()
                    .ok_or(Error::Integrity)?,
                staged,
            )?;
        }
        self.control.check("namespace-gap")?;
        match pending.claim.kind {
            ApplicationEffectKind::CreateParent => {
                let name = cstring(target)?;
                let result =
                    unsafe { libc::mkdirat(pending.parent.file.as_raw_fd(), name.as_ptr(), 0o755) };
                pending.namespace_returned_success = Some(result == 0);
                if result != 0 {
                    return Err(std::io::Error::last_os_error().into());
                }
                self.control.check("mkdir-returned")?;
                // mkdir does not return an FD. This open does NOT prove which
                // inode mkdir created. Never chmod/chown this opened directory.
                let file = open_at(&pending.parent.file, target, true, false)?;
                pending.opened_directory = Some(file);
                pending.opened_directory_identity = Some(identity(
                    &pending.opened_directory.as_ref().unwrap().metadata()?,
                ));
            }
            ApplicationEffectKind::StageFile => {
                let name = pending
                    .claim
                    .retained_name
                    .as_deref()
                    .ok_or(Error::Integrity)?;
                let staged = create_at(&pending.parent.file, name)?;
                pending.namespace_returned_success = Some(true);
                self.staged = Some(staged); // retain immediately, even if later I/O fails
                self.control.check("stage-created")?;
                let file = self.staged.as_ref().ok_or(Error::Integrity)?;
                check_metadata(file, false)?;
                self.staged_xattrs = Some(observe_xattrs(file, &self.control)?);
                self.control.check("stage-metadata-bound")?;
                let bytes = self.after_bytes(self.change_index)?;
                let mut writer = file;
                for bytes in bytes.chunks(CHUNK) {
                    self.control.check("stage-write")?;
                    writer.write_all(bytes)?;
                }
                let change = &self.manifest.changes[self.change_index];
                let (uid, gid) = change
                    .before
                    .as_ref()
                    .map(|b| (b.uid, b.gid))
                    .unwrap_or((unsafe { libc::geteuid() }, unsafe { libc::getegid() }));
                let m = file.metadata()?;
                if (m.uid(), m.gid()) != (uid, gid)
                    && unsafe { libc::fchown(file.as_raw_fd(), uid, gid) } != 0
                {
                    return Err(std::io::Error::last_os_error().into());
                }
                if unsafe {
                    libc::fchmod(
                        file.as_raw_fd(),
                        change.installed_mode.ok_or(Error::Integrity)? as libc::mode_t,
                    )
                } != 0
                {
                    return Err(std::io::Error::last_os_error().into());
                }
                file.sync_all()?;
                self.control.check("stage-synced")?;
            }
            ApplicationEffectKind::Add
            | ApplicationEffectKind::Exchange
            | ApplicationEffectKind::Displace => {
                let auxiliary = pending
                    .claim
                    .retained_name
                    .as_deref()
                    .ok_or(Error::Integrity)?;
                if pending.claim.kind == ApplicationEffectKind::Displace {
                    require_absent(&pending.parent.file, auxiliary)?;
                }
                let (from, to, swap) = match pending.claim.kind {
                    ApplicationEffectKind::Displace => (target, auxiliary, false),
                    ApplicationEffectKind::Exchange => (auxiliary, target, true),
                    _ => (auxiliary, target, false),
                };
                let result = rename_exclusive(&pending.parent.file, from, to, swap);
                pending.namespace_returned_success = Some(result.is_ok());
                result?;
                self.control.check("rename-returned")?;
            }
        }
        Ok(())
    }
    fn observe_effect(&self, pending: &mut Pending) -> Result<()> {
        self.control.check("observe-effect")?;
        verify_parent(&self.root, &pending.parent, &self.control)?;
        let target = leaf(&pending.claim.path)?;
        if pending.claim.kind == ApplicationEffectKind::CreateParent {
            let opened = pending.opened_directory.as_ref().ok_or(Error::Integrity)?;
            let proof = observe_directory(opened, pending.claim.path.clone(), &self.control)?;
            pending.opened_directory_proof = Some(proof);
            verify_named(&pending.parent.file, target, opened)?;
            // Effective creation permissions respect umask. Owner rwx is needed
            // for subsequent anchored traversal; group/other need not be 0755.
            let mode = opened.metadata()?.mode() & 0o777;
            if mode & 0o700 != 0o700 || mode & !0o755 != 0 {
                return Err(Error::Unsupported("Created parent permissions".into()));
            }
            pending.parent.file.sync_all()?;
            self.verify_git()?;
            return Ok(());
        }
        let change = &self.manifest.changes[self.change_index];
        let target_sample = read_named_image(
            &pending.parent.file,
            target,
            self.baseline
                .limits
                .max_file_bytes
                .max(self.merge.record().limits.snapshot.max_file_bytes),
            &self.control,
        )?;
        let target_image = target_sample.as_ref().map(|(_, _, image)| image);
        let expected_target = match pending.claim.kind {
            ApplicationEffectKind::Add | ApplicationEffectKind::Exchange => {
                self.staged_xattrs.as_ref()
            }
            ApplicationEffectKind::Displace => None,
            _ => self.before_xattrs[self.change_index].as_ref(),
        };
        let target_metadata_matches = images_equal(target_image, expected_target, &self.control)?;
        pending.observed_target = target_sample.map(|(file, observation, _)| (file, observation));
        pending.target_sampled = true;
        let auxiliary = pending
            .claim
            .retained_name
            .as_deref()
            .ok_or(Error::Integrity)?;
        let retained_sample = read_named_image(
            &pending.parent.file,
            auxiliary,
            self.baseline
                .limits
                .max_file_bytes
                .max(self.merge.record().limits.snapshot.max_file_bytes),
            &self.control,
        )?;
        let retained_image = retained_sample.as_ref().map(|(_, _, image)| image);
        let expected_retained = if pending.claim.kind == ApplicationEffectKind::StageFile {
            self.staged_xattrs.as_ref()
        } else {
            self.before_xattrs[self.change_index].as_ref()
        };
        let retained_metadata_matches =
            images_equal(retained_image, expected_retained, &self.control)?;
        pending.observed_retained =
            retained_sample.map(|(file, observation, _)| (file, observation));
        pending.retained_sampled = true;
        if !target_metadata_matches || !retained_metadata_matches {
            return Err(Error::SourceChanged);
        }
        if pending.claim.kind == ApplicationEffectKind::StageFile {
            if let Some(original) = &self.before_xattrs[self.change_index] {
                if !images_equal(self.staged_xattrs.as_ref(), Some(original), &self.control)? {
                    return Err(Error::Unsupported(
                        "Naturally unequal caller-accessible xattrs".into(),
                    ));
                }
            }
        }
        let target_observed = pending.observed_target.as_ref().map(|(_, o)| o.clone());
        let retained_observed = pending.observed_retained.as_ref().map(|(_, o)| o.clone());
        match pending.claim.kind {
            ApplicationEffectKind::StageFile => {
                if target_observed != change.before {
                    return Err(Error::SourceChanged);
                }
                let staged = self.staged.as_ref().ok_or(Error::Integrity)?;
                verify_named(&pending.parent.file, auxiliary, staged)?;
                self.require_after(retained_observed.as_ref(), staged)?;
            }
            ApplicationEffectKind::Add | ApplicationEffectKind::Exchange => {
                let staged = self.staged.as_ref().ok_or(Error::Integrity)?;
                verify_named(&pending.parent.file, target, staged)?;
                self.require_after(target_observed.as_ref(), staged)?;
                if retained_observed != change.before {
                    return Err(Error::SourceChanged);
                }
                if let Some(original) = &pending.original {
                    verify_named(&pending.parent.file, auxiliary, original)?;
                }
            }
            ApplicationEffectKind::Displace => {
                if target_observed.is_some() || retained_observed != change.before {
                    return Err(Error::SourceChanged);
                }
                verify_named(
                    &pending.parent.file,
                    auxiliary,
                    pending.original.as_ref().ok_or(Error::Integrity)?,
                )?;
            }
            _ => return Err(Error::Integrity),
        }
        pending.parent.file.sync_all()?;
        self.control.check("observed")?;
        self.verify_git()?;
        Ok(())
    }
    fn require_after(
        &self,
        observed: Option<&ApplicationFileObservation>,
        file: &File,
    ) -> Result<()> {
        let change = &self.manifest.changes[self.change_index];
        let o = observed.ok_or(Error::Integrity)?;
        let ownership = change
            .before
            .as_ref()
            .map(|b| (b.uid, b.gid))
            .unwrap_or((unsafe { libc::geteuid() }, unsafe { libc::getegid() }));
        if Some(&o.fingerprint) != change.after.as_ref()
            || Some(o.mode) != change.installed_mode
            || (o.uid, o.gid) != ownership
            || o.identity != identity(&file.metadata()?)
            || Some(&o.caller_accessible_xattrs) != self.staged_xattrs.as_ref().map(|m| &m.summary)
        {
            return Err(Error::SourceChanged);
        }
        Ok(())
    }
}

/// Read-only preparation. A dirty affected path, unsupported metadata, alias,
/// redirected root, or unsupported Git source fails before a staging file exists.
pub fn prepare_candidate_application<'a>(
    baseline: &'a Snapshot,
    merge: &'a SnapshotMerge,
    options: &VolumeOperationOptions,
) -> Result<RetainedCandidateApplication<'a>> {
    let control = Control::new(options)?;
    control.check("prepare")?;
    let deltas = derive_delta(baseline, merge, &control)?;
    let root = Root::open(&baseline.source_root)?;
    if safe_fs::identity(&root.directory.metadata()?) != baseline.source_identity
        || root.path != baseline.source_root
    {
        return Err(Error::SourceChanged);
    }
    check_metadata(&root.directory, true)?;
    require_capabilities(&root.directory)?;
    let git_binding = candidate_destination::application_git_binding(&root, &control.options()?)?;
    let operation_id = uuid::Uuid::new_v4();
    let mut changes = Vec::with_capacity(deltas.len());

    let mut before_image_bytes = 0u64;
    let mut before_xattr_bytes = 0usize;
    let mut before_xattrs = Vec::with_capacity(deltas.len());
    for (i, (path, before, after)) in deltas.into_iter().enumerate() {
        control.check("prepare-path")?;
        let mut parent = root.directory.try_clone()?;
        let components: Vec<_> = path.split('/').collect();
        let mut prefix_end = 0usize;
        let mut absent = false;
        let mut ancestry = vec![observe_directory(&parent, String::new(), &control)?];
        for component in components.iter().take(components.len() - 1) {
            control.check("prepare-parent")?;
            if prefix_end != 0 {
                prefix_end += 1;
            }
            prefix_end = prefix_end
                .checked_add(component.len())
                .ok_or(Error::SizeLimit)?;
            let prefix = &path[..prefix_end];
            if absent || !exists_at(&parent, component)? {
                absent = true;
                continue;
            }
            exact_name(&parent, component, &control)?;
            let child = open_at(&parent, component, true, false)?;
            let proof = observe_directory(&child, prefix.to_owned(), &control)?;
            verify_named(&parent, component, &child)?;
            ancestry.push(proof);
            parent = child;
        }
        let original_parent_depth = ancestry.len() - 1;
        let original_parent_digest = digest(&("applicationParentsV2", &ancestry), &control)?;
        verify_parent(
            &root,
            &Parent {
                file: parent.try_clone()?,
                ancestry,
                stamps: Vec::new(),
            },
            &control,
        )?;
        let actual = if absent {
            None
        } else {
            read_named_image(
                &parent,
                leaf(path)?,
                baseline.limits.max_file_bytes,
                &control,
            )?
        };
        if actual.as_ref().map(|(_, o, _)| &o.fingerprint) != before.as_ref() {
            return Err(Error::SourceChanged);
        }
        let (original, xattrs) = match actual {
            Some((_, observation, image)) => {
                before_xattr_bytes = retained_xattr_total(before_xattr_bytes, image.bytes.len())?;
                (Some(observation), Some(image))
            }
            None => (None, None),
        };
        before_xattrs.push(xattrs);
        if let Some(before) = &original {
            before_image_bytes = before_image_bytes
                .checked_add(before.fingerprint.bytes)
                .ok_or(Error::SizeLimit)?;
        }
        let retained_name = auxiliary_name(operation_id, i);
        if !absent {
            require_absent(&parent, &retained_name)?;
        }
        let installed_mode = after.as_ref().map(|a| match &original {
            None => {
                if a.executable {
                    0o755
                } else {
                    0o644
                }
            }
            Some(b) if a.executable == b.fingerprint.executable => b.mode,
            Some(b) if a.executable => b.mode | 0o100,
            Some(b) => b.mode & !0o111,
        });
        changes.push(ApplicationChange {
            path: path.into(),
            before: original,
            after,
            installed_mode,
            original_parent_digest,
            original_parent_depth,
            retained_name,
        });
    }
    root.verify()?;
    control.check("prepared")?;
    if candidate_destination::application_git_binding(&root, &control.options()?)? != git_binding {
        return Err(Error::SourceChanged);
    }
    let manifest = ApplicationManifest {
        version: 2,
        operation_id,
        root: identity(&root.directory.metadata()?),
        baseline_capture_digest: baseline.capture_digest_with_cancellation(&control.stop)?,
        merge_digest: merge.digest().into(),
        git_binding,
        changes,
        before_image_bytes,
        before_xattr_bytes,
        production_authorized: false,
    };
    let manifest_digest = digest(&("candidateApplicationManifestV2", &manifest), &control)?;
    control.check("prepared-return")?;
    Ok(RetainedCandidateApplication {
        baseline,
        merge,
        root,
        control,
        manifest,
        manifest_digest,
        active_ancestors: Vec::new(),
        before_xattrs,
        staged_xattrs: None,
        change_index: 0,
        sequence: 0,
        staged: None,
        pending: None,
        terminal: false,
        complete: false,
    })
}
type Delta<'a> = (&'a str, Option<FileFingerprint>, Option<FileFingerprint>);
fn derive_delta<'a>(
    baseline: &'a Snapshot,
    merge: &'a SnapshotMerge,
    control: &Control,
) -> Result<Vec<Delta<'a>>> {
    // Bound caller-deserializable Snapshot spellings before integrity hashing.
    validate_limits(baseline.limits)?;
    if baseline.id.len() > 64
        || baseline
            .source_head
            .as_ref()
            .is_some_and(|head| head.len() > 40)
        || baseline.entries.len() > baseline.limits.max_files
        || baseline.source_root.as_os_str().len() > 4096
        || baseline.observed.len() > baseline.limits.max_files.saturating_mul(2)
        || baseline.selected_paths.len() > baseline.limits.max_files
    {
        return Err(Error::SizeLimit);
    }
    for value in baseline.observed.values().flatten() {
        control.check("bound-hash")?;
        if value.len() != 64 {
            return Err(Error::SizeLimit);
        }
    }
    let mut path_bytes = 0usize;
    for path in baseline
        .entries
        .iter()
        .map(|e| e.path.as_str())
        .chain(baseline.observed.keys().map(String::as_str))
        .chain(baseline.selected_paths.iter().map(String::as_str))
    {
        control.check("bound-path")?;
        if path.len() > 4096 {
            return Err(Error::SizeLimit);
        }
        path_bytes = path_bytes.checked_add(path.len()).ok_or(Error::SizeLimit)?;
        if path_bytes > SNAPSHOT_ARCHIVE_MAX_METADATA_BYTES.saturating_mul(4) {
            return Err(Error::SizeLimit);
        }
    }
    baseline.validate_with_cancellation(Some(&control.stop))?;
    if merge.record().baseline.snapshot_id != baseline.id
        || merge.record().baseline.capture_digest
            != baseline.capture_digest_with_cancellation(&control.stop)?
        || !merge.record().conflicts.is_empty()
    {
        return Err(Error::Integrity);
    }
    let candidate = merge.candidate().ok_or(Error::Integrity)?;
    let old: BTreeMap<_, _> = baseline
        .entries
        .iter()
        .map(|e| (e.path.as_str(), e))
        .collect();
    let new: BTreeMap<_, _> = candidate
        .materialization_entries()
        .iter()
        .map(|e| (e.path.as_str(), e))
        .collect();
    let union: BTreeSet<_> = old.keys().chain(new.keys()).copied().collect();
    if union.len() > MAX_UNION || union.len() > merge.record().limits.max_union_paths {
        return Err(Error::SizeLimit);
    }
    let mut paths = 0usize;
    let mut aliases = BTreeSet::new();
    let mut out = Vec::new();
    for path in union {
        control.check("delta")?;
        safe_fs::relative(Path::new(path))?;
        paths = paths.checked_add(path.len()).ok_or(Error::SizeLimit)?;
        if paths > merge.record().limits.max_path_bytes {
            return Err(Error::SizeLimit);
        }
        // Exact native name checks still apply; this cheap check catches known
        // ASCII case aliases without normalizing or claiming Unicode safety.
        if !aliases.insert(path.to_ascii_lowercase()) {
            return Err(Error::UnsafePath(path.into()));
        }
        let a = old
            .get(path)
            .map(|e| fingerprint_bytes(&e.data, e.executable, control))
            .transpose()?;
        let b = new
            .get(path)
            .map(|e| fingerprint_bytes(&e.data, e.executable, control))
            .transpose()?;
        if a != b {
            out.push((path, a, b));
        }
    }
    Ok(out)
}
fn auxiliary_name(id: uuid::Uuid, index: usize) -> String {
    format!(".codeswitch-application-{}-{index:06}", id.simple())
}
fn digest(value: &impl Serialize, control: &Control) -> Result<String> {
    struct HashWriter<'a> {
        hash: Sha256,
        control: &'a Control,
    }
    impl Write for HashWriter<'_> {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.control
                .check("digest-write")
                .map_err(|_| std::io::Error::other("application digest stopped"))?;
            self.hash.update(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut h = HashWriter {
        hash: Sha256::new(),
        control,
    };
    let result = serde_json::to_writer(&mut h, value);
    control.check("digest-finished")?;
    result?;
    Ok(hex::encode(h.hash.finalize()))
}
fn cstring(name: &str) -> Result<CString> {
    CString::new(name).map_err(|_| Error::Integrity)
}
fn leaf(path: &str) -> Result<&str> {
    path.rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .ok_or(Error::Integrity)
}
fn open_at(parent: &File, name: &str, directory: bool, write: bool) -> Result<File> {
    let name = cstring(name)?;
    let flags = if write { libc::O_RDWR } else { libc::O_RDONLY }
        | libc::O_NOFOLLOW
        | libc::O_CLOEXEC
        | libc::O_NONBLOCK
        | if directory { libc::O_DIRECTORY } else { 0 };
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn create_at(parent: &File, name: &str) -> Result<File> {
    let name = cstring(name)?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn named_stat(parent: &File, name: &str) -> Result<Option<libc::stat>> {
    let name = cstring(name)?;
    let mut stat = std::mem::MaybeUninit::uninit();
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        let e = std::io::Error::last_os_error();
        return if e.kind() == std::io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(e.into())
        };
    }
    Ok(Some(unsafe { stat.assume_init() }))
}
fn exists_at(parent: &File, name: &str) -> Result<bool> {
    Ok(named_stat(parent, name)?.is_some())
}
fn require_absent(parent: &File, name: &str) -> Result<()> {
    if exists_at(parent, name)? {
        Err(Error::DestinationExists)
    } else {
        Ok(())
    }
}
fn verify_named(parent: &File, name: &str, file: &File) -> Result<()> {
    let s = named_stat(parent, name)?.ok_or(Error::SourceChanged)?;
    let m = file.metadata()?;
    if (s.st_dev as u64, s.st_ino, s.st_mode as u32) != (m.dev(), m.ino(), m.mode()) {
        return Err(Error::SourceChanged);
    }
    Ok(())
}
// Scan a single original parent FD, rejecting absent exact spelling rather than
// silently following the host filesystem's case/normalization aliases. This is
// a source-directory bound, not a truncated candidate or smaller delta bound.
fn exact_name(parent: &File, name: &str, control: &Control) -> Result<()> {
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            c".".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let dir = unsafe { libc::fdopendir(fd) };
    if dir.is_null() {
        unsafe { libc::close(fd) };
        return Err(std::io::Error::last_os_error().into());
    }
    struct Dir(*mut libc::DIR);
    impl Drop for Dir {
        fn drop(&mut self) {
            unsafe { libc::closedir(self.0) };
        }
    }
    let dir = Dir(dir);
    let mut count = 0usize;
    let mut bytes = 0usize;
    loop {
        control.check("exact-name")?;
        // errno is cleared so EOF and failed enumeration remain distinct.
        #[cfg(target_os = "macos")]
        unsafe {
            *libc::__error() = 0;
        }
        #[cfg(target_os = "linux")]
        unsafe {
            *libc::__errno_location() = 0;
        }
        let entry = unsafe { libc::readdir(dir.0) };
        if entry.is_null() {
            let e = std::io::Error::last_os_error();
            if e.raw_os_error() != Some(0) {
                return Err(e.into());
            }
            return Err(Error::SourceChanged);
        }
        let entry = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        count += 1;
        bytes = bytes.checked_add(entry.len()).ok_or(Error::SizeLimit)?;
        if count > MAX_UNION + 2 || bytes > SNAPSHOT_ARCHIVE_MAX_METADATA_BYTES {
            return Err(Error::SizeLimit);
        }
        if entry == name.as_bytes() {
            return Ok(());
        }
    }
}
trait XattrReader {
    fn list(&self, output: Option<&mut [u8]>) -> Result<usize>;
    fn value(&self, name: &CStr, output: Option<&mut [u8]>) -> Result<usize>;
}
#[cfg(target_os = "macos")]
impl XattrReader for File {
    fn list(&self, output: Option<&mut [u8]>) -> Result<usize> {
        let (p, n) = output.map_or((std::ptr::null_mut(), 0), |b| {
            (b.as_mut_ptr().cast(), b.len())
        });
        let n = unsafe { libc::flistxattr(self.as_raw_fd(), p, n, 0) };
        if n < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(n as usize)
    }
    fn value(&self, name: &CStr, output: Option<&mut [u8]>) -> Result<usize> {
        let (p, n) = output.map_or((std::ptr::null_mut(), 0), |b| {
            (b.as_mut_ptr().cast(), b.len())
        });
        let n = unsafe { libc::fgetxattr(self.as_raw_fd(), name.as_ptr(), p, n, 0, 0) };
        if n < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(n as usize)
    }
}
#[cfg(not(target_os = "macos"))]
impl XattrReader for File {
    fn list(&self, _: Option<&mut [u8]>) -> Result<usize> {
        Err(Error::Unsupported("Caller-accessible xattrs".into()))
    }
    fn value(&self, _: &CStr, _: Option<&mut [u8]>) -> Result<usize> {
        Err(Error::Unsupported("Caller-accessible xattrs".into()))
    }
}
fn append_xattr(bytes: &mut Vec<u8>, more: &[u8], control: &Control) -> Result<()> {
    let length = bytes
        .len()
        .checked_add(more.len())
        .ok_or(Error::SizeLimit)?;
    if length > XATTR_IMAGE_BYTES {
        return Err(Error::SizeLimit);
    }
    bytes
        .try_reserve_exact(more.len())
        .map_err(|_| Error::SizeLimit)?;
    for chunk in more.chunks(CHUNK) {
        control.check("xattr-copy")?;
        bytes.extend_from_slice(chunk);
    }
    Ok(())
}
fn read_xattr_image(reader: &impl XattrReader, control: &Control) -> Result<XattrImage> {
    control.check("xattr-list-size")?;
    let size = reader.list(None)?;
    control.check("xattr-list-sized")?;
    if size > XATTR_LIST_BYTES {
        return Err(Error::SizeLimit);
    }
    let mut list = vec![0; size];
    let read = reader.list(Some(&mut list))?;
    control.check("xattr-list-read")?;
    if read != size {
        return Err(Error::SourceChanged);
    }
    let mut names = Vec::with_capacity(XATTR_NAMES);
    let mut offset = 0;
    while offset < list.len() {
        let length = list[offset..]
            .iter()
            .position(|b| *b == 0)
            .ok_or(Error::Integrity)?;
        if length == 0 || length > XATTR_NAME_BYTES || names.len() == XATTR_NAMES {
            return Err(Error::SizeLimit);
        }
        names.push(&list[offset..offset + length]);
        offset += length + 1;
    }
    names.sort_unstable();
    if names.windows(2).any(|w| w[0] == w[1]) {
        return Err(Error::Integrity);
    }
    let mut bytes = Vec::new();
    append_xattr(&mut bytes, XATTR_DOMAIN, control)?;
    append_xattr(&mut bytes, &(names.len() as u32).to_be_bytes(), control)?;
    let mut name_bytes = 0usize;
    let mut value_bytes = 0usize;
    for name in &names {
        control.check("xattr-value-size")?;
        name_bytes = name_bytes.checked_add(name.len()).ok_or(Error::SizeLimit)?;
        let c_name = CString::new(*name).map_err(|_| Error::Integrity)?;
        let length = reader.value(&c_name, None)?;
        control.check("xattr-value-sized")?;
        value_bytes = value_bytes.checked_add(length).ok_or(Error::SizeLimit)?;
        if length > XATTR_VALUE_BYTES || value_bytes > XATTR_VALUES_BYTES {
            return Err(Error::SizeLimit);
        }
        let mut value = vec![0; length];
        let read = reader.value(&c_name, Some(&mut value))?;
        control.check("xattr-value-read")?;
        if read != length {
            return Err(Error::SourceChanged);
        }
        append_xattr(&mut bytes, &(name.len() as u16).to_be_bytes(), control)?;
        append_xattr(&mut bytes, name, control)?;
        append_xattr(&mut bytes, &(length as u64).to_be_bytes(), control)?;
        append_xattr(&mut bytes, &value, control)?;
    }
    let mut hash = Sha256::new();
    for chunk in bytes.chunks(CHUNK) {
        control.check("xattr-hash")?;
        hash.update(chunk);
    }
    let summary = ApplicationAccessibleXattrs {
        version: 1,
        count: names.len(),
        name_bytes,
        value_bytes,
        encoded_bytes: bytes.len(),
        sha256: hex::encode(hash.finalize()),
    };
    control.check("xattr-image")?;
    Ok(XattrImage { bytes, summary })
}
fn images_equal(a: Option<&XattrImage>, b: Option<&XattrImage>, control: &Control) -> Result<bool> {
    match (a, b) {
        (None, None) => Ok(true),
        (Some(a), Some(b)) => {
            if a.summary != b.summary || a.bytes.len() != b.bytes.len() {
                return Ok(false);
            }
            for (left, right) in a.bytes.chunks(CHUNK).zip(b.bytes.chunks(CHUNK)) {
                control.check("xattr-compare")?;
                if left != right {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}
fn observe_xattr_reader(reader: &impl XattrReader, control: &Control) -> Result<XattrImage> {
    let first = read_xattr_image(reader, control)?;
    let second = read_xattr_image(reader, control)?;
    if !images_equal(Some(&first), Some(&second), control)? {
        return Err(Error::SourceChanged);
    }
    Ok(first)
}
fn observe_xattrs(file: &File, control: &Control) -> Result<XattrImage> {
    control.check("xattr-observe")?;
    let before = stamp(&file.metadata()?);
    let first = observe_xattr_reader(file, control)?;
    if before != stamp(&file.metadata()?) {
        return Err(Error::SourceChanged);
    }
    control.check("xattr-observed")?;
    Ok(first)
}
fn retained_xattr_total(current: usize, image: usize) -> Result<usize> {
    let total = current.checked_add(image).ok_or(Error::SizeLimit)?;
    if image > XATTR_IMAGE_BYTES || total > XATTR_RETAINED_BYTES {
        return Err(Error::SizeLimit);
    }
    Ok(total)
}
fn valid_xattr_summary(s: &ApplicationAccessibleXattrs) -> bool {
    s.version == 1
        && s.count <= XATTR_NAMES
        && s.name_bytes >= s.count
        && s.name_bytes <= s.count * XATTR_NAME_BYTES
        && s.value_bytes <= XATTR_VALUES_BYTES
        && s.value_bytes <= s.count * XATTR_VALUE_BYTES
        && s.encoded_bytes == XATTR_DOMAIN.len() + 4 + s.count * 10 + s.name_bytes + s.value_bytes
        && s.encoded_bytes <= XATTR_IMAGE_BYTES
        && s.sha256.len() == 64
        && s.sha256
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn observe_directory(file: &File, path: String, control: &Control) -> Result<DirectoryProof> {
    control.check("directory-metadata")?;
    check_metadata(file, true)?;
    let before = file.metadata()?;
    let image = observe_xattrs(file, control)?;
    check_metadata(file, true)?;
    if stamp(&before) != stamp(&file.metadata()?) {
        return Err(Error::SourceChanged);
    }
    Ok(DirectoryProof {
        path,
        identity: identity(&before),
        mode: before.mode() & 0o777,
        uid: before.uid(),
        gid: before.gid(),
        xattrs: image.summary,
    })
}
fn verify_parent(root: &Root, parent: &Parent, control: &Control) -> Result<Vec<Stamp>> {
    root.verify()?;
    let mut current = root.directory.try_clone()?;
    let mut stamps = Vec::with_capacity(parent.ancestry.len());
    for proof in &parent.ancestry {
        control.check("verify-parent")?;
        if !proof.path.is_empty() {
            current = open_at(&current, leaf(&proof.path)?, true, false)?;
        }
        if observe_directory(&current, proof.path.clone(), control)? != *proof {
            return Err(Error::SourceChanged);
        }
        stamps.push(stamp(&current.metadata()?));
    }
    if identity(&current.metadata()?) != identity(&parent.file.metadata()?) {
        return Err(Error::SourceChanged);
    }
    Ok(stamps)
}
// No ACL, xattr, directory enumeration, content hash or sync in namespace tokens.
fn verify_parent_stamps(root: &Root, parent: &Parent, control: &Control) -> Result<()> {
    root.verify()?;
    if parent.stamps.len() != parent.ancestry.len() {
        return Err(Error::Integrity);
    }
    let mut current = root.directory.try_clone()?;
    for (proof, expected_stamp) in parent.ancestry.iter().zip(&parent.stamps) {
        control.check("namespace-parent")?;
        if !proof.path.is_empty() {
            current = open_at(&current, leaf(&proof.path)?, true, false)?;
        }
        let m = current.metadata()?;
        if identity(&m) != proof.identity || stamp(&m) != *expected_stamp {
            return Err(Error::SourceChanged);
        }
    }
    if identity(&current.metadata()?) != identity(&parent.file.metadata()?) {
        return Err(Error::SourceChanged);
    }
    Ok(())
}
fn read_named(
    parent: &File,
    name: &str,
    cap: u64,
    control: &Control,
) -> Result<Option<(File, ApplicationFileObservation)>> {
    Ok(read_named_image(parent, name, cap, control)?
        .map(|(file, observation, _)| (file, observation)))
}
fn read_named_image(
    parent: &File,
    name: &str,
    cap: u64,
    control: &Control,
) -> Result<Option<(File, ApplicationFileObservation, XattrImage)>> {
    if !exists_at(parent, name)? {
        return Ok(None);
    }
    exact_name(parent, name, control)?;
    let file = open_at(parent, name, false, false)?;
    verify_named(parent, name, &file)?;
    let (observation, image) = observe_file_image(&file, cap, control)?;
    verify_named(parent, name, &file)?;
    Ok(Some((file, observation, image)))
}
fn fingerprint_bytes(bytes: &[u8], executable: bool, control: &Control) -> Result<FileFingerprint> {
    let mut sha256 = Sha256::new();
    let mut git = sha1::Sha1::new();
    git.update(format!("blob {}\0", bytes.len()).as_bytes());
    for chunk in bytes.chunks(CHUNK) {
        control.check("fingerprint-input")?;
        sha256.update(chunk);
        git.update(chunk);
    }
    control.check("fingerprint-complete")?;
    Ok(FileFingerprint {
        git_object_id: hex::encode(git.finalize()),
        content_hash: hex::encode(sha256.finalize()),
        bytes: bytes.len() as u64,
        executable,
    })
}
fn observe_file_image(
    file: &File,
    cap: u64,
    control: &Control,
) -> Result<(ApplicationFileObservation, XattrImage)> {
    check_metadata(file, false)?;
    let before = file.metadata()?;
    if before.len() > cap {
        return Err(Error::SizeLimit);
    }
    let mut reader = file;
    reader.seek(SeekFrom::Start(0))?;
    let mut sha256 = Sha256::new();
    let mut git = sha1::Sha1::new();
    git.update(format!("blob {}\0", before.len()).as_bytes());
    let mut total = 0u64;
    let mut block = [0u8; CHUNK];
    loop {
        control.check("read-file")?;
        let n = reader.read(&mut block)?;
        if n == 0 {
            break;
        }
        total = total.checked_add(n as u64).ok_or(Error::SizeLimit)?;
        if total > before.len() {
            return Err(Error::SourceChanged);
        }
        sha256.update(&block[..n]);
        git.update(&block[..n]);
    }
    let image = observe_xattrs(file, control)?;
    let after = file.metadata()?;
    check_metadata(file, false)?;
    control.check("read-hashed")?;
    if stamp(&before) != stamp(&after) || total != before.len() {
        return Err(Error::SourceChanged);
    }
    let fingerprint = FileFingerprint {
        git_object_id: hex::encode(git.finalize()),
        content_hash: hex::encode(sha256.finalize()),
        bytes: total,
        executable: before.mode() & 0o111 != 0,
    };
    Ok((
        ApplicationFileObservation {
            caller_accessible_xattrs: image.summary.clone(),
            identity: identity(&before),
            fingerprint,
            mode: before.mode() & 0o777,
            uid: before.uid(),
            gid: before.gid(),
        },
        image,
    ))
}
#[cfg(target_os = "macos")]
fn check_metadata(file: &File, directory: bool) -> Result<()> {
    #[cfg(test)]
    tests::metadata_payload_read()?;
    unsafe extern "C" {
        fn filesec_init() -> *mut libc::c_void;
        fn filesec_free(sec: *mut libc::c_void);
        #[cfg_attr(not(target_arch = "aarch64"), link_name = "fstatx_np$INODE64")]
        fn fstatx_np(fd: libc::c_int, stat: *mut libc::stat, sec: *mut libc::c_void)
            -> libc::c_int;
        fn filesec_query_property(
            sec: *mut libc::c_void,
            property: libc::c_int,
            present: *mut libc::c_int,
        ) -> libc::c_int;
        fn filesec_get_property(
            sec: *mut libc::c_void,
            property: libc::c_int,
            value: *mut libc::c_void,
        ) -> libc::c_int;
        fn acl_init(count: libc::c_int) -> *mut libc::c_void;
        fn acl_valid(acl: *mut libc::c_void) -> libc::c_int;
        fn acl_get_entry(
            acl: *mut libc::c_void,
            id: libc::c_int,
            entry: *mut *mut libc::c_void,
        ) -> libc::c_int;
        fn acl_size(acl: *mut libc::c_void) -> libc::ssize_t;
        fn acl_copy_ext(
            buf: *mut libc::c_void,
            acl: *mut libc::c_void,
            size: libc::ssize_t,
        ) -> libc::ssize_t;
        fn acl_free(acl: *mut libc::c_void) -> libc::c_int;
    }
    let m = file.metadata()?;
    if (directory && !m.is_dir())
        || (!directory && (!m.is_file() || m.nlink() != 1))
        || m.mode() & 0o7000 != 0
        || m.uid() != unsafe { libc::geteuid() }
    {
        return Err(Error::Unsupported(
            "File type, ownership, mode or flags".into(),
        ));
    }
    // Query absence after a successful original-FD security read. A null
    // acl_get_fd / ENOENT by itself would not prove ACL absence.
    let sec = unsafe { filesec_init() };
    if sec.is_null() {
        return Err(std::io::Error::last_os_error().into());
    }
    struct Sec(*mut libc::c_void);
    impl Drop for Sec {
        fn drop(&mut self) {
            unsafe { filesec_free(self.0) };
        }
    }
    let sec = Sec(sec);
    let mut stat = std::mem::MaybeUninit::uninit();
    if unsafe { fstatx_np(file.as_raw_fd(), stat.as_mut_ptr(), sec.0) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let stat = unsafe { stat.assume_init() };
    if stat.st_flags != 0 {
        return Err(Error::Unsupported("BSD flags".into()));
    }
    if (stat.st_dev as u64, stat.st_ino) != (m.dev(), m.ino()) {
        return Err(Error::SourceChanged);
    }
    let mut present = -1;
    if unsafe { filesec_query_property(sec.0, 5, &mut present) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    if present == 0 {
        return Ok(());
    }
    if present != 1 {
        return Err(Error::Integrity);
    }
    let mut raw: *mut libc::c_void = std::ptr::null_mut();
    if unsafe { filesec_get_property(sec.0, 5, (&mut raw as *mut *mut libc::c_void).cast()) } != 0
        || raw.is_null()
    {
        return Err(std::io::Error::last_os_error().into());
    }
    struct Acl(*mut libc::c_void);
    impl Drop for Acl {
        fn drop(&mut self) {
            unsafe { acl_free(self.0) };
        }
    }
    let acl = Acl(raw);
    if unsafe { acl_valid(acl.0) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let mut entry = std::ptr::null_mut();
    let result = unsafe { acl_get_entry(acl.0, 0, &mut entry) };
    if result == 0 {
        return Err(Error::Unsupported("ACL entries".into()));
    }
    if result != -1 || std::io::Error::last_os_error().raw_os_error() != Some(libc::EINVAL) {
        return Err(Error::Integrity);
    }
    // Zero entries do not imply zero ACL flags. Compare bounded official
    // external encodings to acl_init(0), without assuming a private layout.
    let empty = unsafe { acl_init(0) };
    if empty.is_null() {
        return Err(std::io::Error::last_os_error().into());
    }
    let empty = Acl(empty);
    let size = unsafe { acl_size(acl.0) };
    let empty_size = unsafe { acl_size(empty.0) };
    if size <= 0 || size > 4096 || size != empty_size {
        return Err(Error::Unsupported("ACL metadata".into()));
    }
    let mut actual = [0u8; 4096];
    let mut expected = [0u8; 4096];
    let written = unsafe { acl_copy_ext(actual.as_mut_ptr().cast(), acl.0, size) };
    let empty_written = unsafe { acl_copy_ext(expected.as_mut_ptr().cast(), empty.0, size) };
    if written != size || empty_written != size {
        return Err(Error::Integrity);
    }
    if actual[..size as usize] != expected[..size as usize] {
        return Err(Error::Unsupported("ACL flags".into()));
    }
    Ok(())
}
#[cfg(not(target_os = "macos"))]
fn check_metadata(_: &File, _: bool) -> Result<()> {
    Err(Error::Unsupported(
        "Candidate application requires macOS".into(),
    ))
}
#[cfg(target_os = "macos")]
fn require_capabilities(file: &File) -> Result<()> {
    let mut attrs = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: 0,
        volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_CAPABILITIES,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    #[repr(C)]
    struct Output {
        length: u32,
        capabilities: libc::vol_capabilities_attr_t,
    }
    let mut output = std::mem::MaybeUninit::<Output>::zeroed();
    if unsafe {
        libc::fgetattrlist(
            file.as_raw_fd(),
            (&mut attrs as *mut libc::attrlist).cast(),
            output.as_mut_ptr().cast(),
            std::mem::size_of::<Output>(),
            0,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    let output = unsafe { output.assume_init() };
    let need = libc::VOL_CAP_INT_RENAME_EXCL | libc::VOL_CAP_INT_RENAME_SWAP;
    let i = libc::VOL_CAPABILITIES_INTERFACES;
    if output.length as usize != std::mem::size_of::<Output>()
        || output.capabilities.valid[i] & need != need
        || output.capabilities.capabilities[i] & need != need
    {
        return Err(Error::Unsupported(
            "Exclusive/exchange rename capability".into(),
        ));
    }
    Ok(())
}
#[cfg(not(target_os = "macos"))]
fn require_capabilities(_: &File) -> Result<()> {
    Err(Error::Unsupported(
        "Exclusive/exchange rename capability".into(),
    ))
}
#[cfg(target_os = "macos")]
fn rename_exclusive(parent: &File, from: &str, to: &str, swap: bool) -> Result<()> {
    let from = cstring(from)?;
    let to = cstring(to)?;
    // RENAME_NOFOLLOW_ANY is SDK 0x10; libc exposes EXCL/SWAP but not this flag.
    let flags = if swap {
        libc::RENAME_SWAP
    } else {
        libc::RENAME_EXCL
    } | 0x10;
    if unsafe {
        libc::renameatx_np(
            parent.as_raw_fd(),
            from.as_ptr(),
            parent.as_raw_fd(),
            to.as_ptr(),
            flags,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
#[cfg(not(target_os = "macos"))]
fn rename_exclusive(_: &File, _: &str, _: &str, _: bool) -> Result<()> {
    Err(Error::Unsupported("Exclusive/exchange rename".into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ApplicationRecoveryKind {
    Before,
    Staged,
    After,
    Displaced,
    Diverged,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationRecoveryEntry {
    pub path: String,
    pub kind: ApplicationRecoveryKind,
    pub target: Option<ApplicationFileObservation>,
    pub retained: Option<ApplicationFileObservation>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationRecovery {
    pub manifest_digest: String,
    pub git_unchanged: bool,
    pub entries: Vec<ApplicationRecoveryEntry>,
    pub can_resume: bool,
    pub proves_effect_execution: bool,
}
/// Read-only classification of an authenticated caller's saved manifest against
/// the original Snapshot root. It cannot create a writer, replay claims, remove
/// staged files, infer ACK, or restore originals. Matching bytes are observations
/// only. Missing/redirected parents or unsupported metadata yield Unknown.
pub fn classify_candidate_application(
    baseline: &Snapshot,
    merge: &SnapshotMerge,
    manifest: &ApplicationManifest,
    options: &VolumeOperationOptions,
) -> Result<ApplicationRecovery> {
    classify_inner(baseline, merge, manifest, options, None)
}
fn classify_inner(
    baseline: &Snapshot,
    merge: &SnapshotMerge,
    manifest: &ApplicationManifest,
    options: &VolumeOperationOptions,
    mut journal: Option<&mut recovery::Journal<'_, '_>>,
) -> Result<ApplicationRecovery> {
    let control = Control::new(options)?;
    let delta = derive_delta(baseline, merge, &control)?;
    if manifest.version != 2
        || manifest.operation_id.is_nil()
        || manifest.production_authorized
        || manifest.merge_digest != merge.digest()
        || manifest.baseline_capture_digest
            != baseline.capture_digest_with_cancellation(&control.stop)?
        || manifest.changes.len() != delta.len()
        || manifest.git_binding.len() != 64
    {
        return Err(Error::Integrity);
    }
    let mut total = 0u64;
    let mut xattr_total = 0usize;
    for (index, ((path, before, after), c)) in delta.iter().zip(&manifest.changes).enumerate() {
        control.check("recovery-manifest")?;
        if c.original_parent_depth >= MAX_DEPTH
            || c.original_parent_depth > path.matches('/').count()
            || c.original_parent_digest.len() != 64
            || c.path != *path
            || c.before.as_ref().map(|b| &b.fingerprint) != before.as_ref()
            || c.after.as_ref() != after.as_ref()
            || c.retained_name != auxiliary_name(manifest.operation_id, index)
        {
            return Err(Error::Integrity);
        }
        if let Some(b) = &c.before {
            if !valid_xattr_summary(&b.caller_accessible_xattrs) {
                return Err(Error::Integrity);
            }
            xattr_total = xattr_total
                .checked_add(b.caller_accessible_xattrs.encoded_bytes)
                .ok_or(Error::SizeLimit)?;
            if xattr_total > XATTR_RETAINED_BYTES {
                return Err(Error::SizeLimit);
            }
        }
        let expected_mode = after.as_ref().map(|a| match &c.before {
            None => {
                if a.executable {
                    0o755
                } else {
                    0o644
                }
            }
            Some(b) if a.executable == b.fingerprint.executable => b.mode,
            Some(b) if a.executable => b.mode | 0o100,
            Some(b) => b.mode & !0o111,
        });
        if c.installed_mode != expected_mode
            || c.before.as_ref().is_some_and(|b| {
                b.mode & !0o777 != 0 || (b.mode & 0o111 != 0) != b.fingerprint.executable
            })
        {
            return Err(Error::Integrity);
        }
        total = total
            .checked_add(before.as_ref().map_or(0, |b| b.bytes))
            .ok_or(Error::SizeLimit)?;
    }
    if total != manifest.before_image_bytes || xattr_total != manifest.before_xattr_bytes {
        return Err(Error::Integrity);
    }
    let root = Root::open(&baseline.source_root)?;
    if root.path != baseline.source_root
        || safe_fs::identity(&root.directory.metadata()?) != baseline.source_identity
        || identity(&root.directory.metadata()?) != manifest.root
    {
        return Err(Error::SourceChanged);
    }
    let git_unchanged = candidate_destination::application_git_binding(&root, &control.options()?)?
        == manifest.git_binding;
    let journal_digest = journal
        .as_ref()
        .map(|_| digest(&("candidateApplicationManifestV2", manifest), &control))
        .transpose()?;
    let mut entries = Vec::with_capacity(delta.len());
    for (index, c) in manifest.changes.iter().enumerate() {
        control.check("recovery-read")?;
        let evidence = journal
            .as_mut()
            .map(|j| {
                j.for_change(
                    index,
                    manifest,
                    journal_digest.as_deref().ok_or(Error::Integrity)?,
                    &control,
                )
            })
            .transpose()?;
        let observed = (|| -> Result<_> {
            let mut parent = root.directory.try_clone()?;
            let mut ancestry = vec![observe_directory(&parent, String::new(), &control)?];
            let mut prefix = String::new();
            let components: Vec<_> = c.path.split('/').collect();
            for component in components.iter().take(components.len() - 1) {
                exact_name(&parent, component, &control)?;
                let next = open_at(&parent, component, true, false)?;
                verify_named(&parent, component, &next)?;
                if !prefix.is_empty() {
                    prefix.push('/');
                }
                prefix.push_str(component);
                ancestry.push(observe_directory(&next, prefix.clone(), &control)?);
                parent = next;
            }
            let original_count = c
                .original_parent_depth
                .checked_add(1)
                .ok_or(Error::SizeLimit)?;
            if ancestry.len() < original_count
                || digest(
                    &("applicationParentsV2", &ancestry[..original_count]),
                    &control,
                )? != c.original_parent_digest
            {
                return Err(Error::SourceChanged);
            }
            let cap = baseline
                .limits
                .max_file_bytes
                .max(merge.record().limits.snapshot.max_file_bytes);
            let target = read_named(&parent, leaf(&c.path)?, cap, &control)?.map(|(_, o)| o);
            let retained = read_named(&parent, &c.retained_name, cap, &control)?.map(|(_, o)| o);
            let parent_identity = identity(&parent.metadata()?);
            verify_parent(
                &root,
                &Parent {
                    file: parent,
                    ancestry,
                    stamps: Vec::new(),
                },
                &control,
            )?;
            Ok((target, retained, parent_identity))
        })();
        match observed {
            Ok((target, retained, parent_identity)) => {
                let is_after = |o: &Option<ApplicationFileObservation>| match (&c.after, o) {
                    (None, None) => true,
                    (Some(a), Some(o)) => c.before.as_ref().is_some_and(|before| {
                        o.fingerprint == *a
                            && Some(o.mode) == c.installed_mode
                            && (o.uid, o.gid) == (before.uid, before.gid)
                            && o.caller_accessible_xattrs == before.caller_accessible_xattrs
                    }),
                    _ => false,
                };
                let known_creation = if c.before.is_none() {
                    evidence
                        .as_ref()
                        .and_then(|e| e.classify(&parent_identity, &target, &retained))
                } else {
                    None
                };
                let kind = if c.original_parent_depth < c.path.matches('/').count() {
                    ApplicationRecoveryKind::Unknown
                } else if let Some(kind) = known_creation {
                    kind
                } else if c.before.is_none() && (target.is_some() || retained.is_some()) {
                    ApplicationRecoveryKind::Unknown
                } else if target == c.before && retained.is_none() {
                    ApplicationRecoveryKind::Before
                } else if target == c.before && c.after.is_some() && is_after(&retained) {
                    ApplicationRecoveryKind::Staged
                } else if c.after.is_none() && target.is_none() && retained == c.before {
                    ApplicationRecoveryKind::Displaced
                } else if is_after(&target) && retained == c.before {
                    ApplicationRecoveryKind::After
                } else {
                    ApplicationRecoveryKind::Diverged
                };
                entries.push(ApplicationRecoveryEntry {
                    path: c.path.clone(),
                    kind,
                    target,
                    retained,
                });
            }
            Err(Error::HelperInterrupted(reason)) => return Err(Error::HelperInterrupted(reason)),
            Err(_) => entries.push(ApplicationRecoveryEntry {
                path: c.path.clone(),
                kind: ApplicationRecoveryKind::Unknown,
                target: None,
                retained: None,
            }),
        }
    }
    if let Some(journal) = journal {
        journal.finish(&control)?;
    }
    root.verify()?;
    let final_git = candidate_destination::application_git_binding(&root, &control.options()?)?
        == manifest.git_binding;
    if git_unchanged != final_git {
        return Err(Error::SourceChanged);
    }
    let manifest_digest = digest(&("candidateApplicationManifestV2", manifest), &control)?;
    control.check("recovery-complete")?;
    Ok(ApplicationRecovery {
        manifest_digest,
        git_unchanged,
        entries,
        can_resume: false,
        proves_effect_execution: false,
    })
}
#[cfg(all(test, target_os = "macos"))]
#[path = "candidate_application_tests.rs"]
mod tests;
