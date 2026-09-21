//! Streamed historical observations only. No execution, repair or token factory.
use super::*;
use serde::Deserialize;
use serde_json::Value;

const MAX_STEPS: u64 = 13_000_000;
const STEP_BYTES: usize = 64 * 1024;
type Reader<'a> = dyn FnMut(u64) -> Result<Option<(Value, Option<Value>)>> + 'a;

/// The caller must authenticate original immutable journal payloads and retain
/// its captured head across this read. Values never become execution authority.
/// Every slot is visited once, in order; no full-history vector is retained.
pub fn classify_candidate_application_with_journal(
    baseline: &Snapshot,
    merge: &SnapshotMerge,
    manifest: &ApplicationManifest,
    claimed_steps: u64,
    read_step: &mut dyn FnMut(u64) -> Result<Option<(Value, Option<Value>)>>,
    options: &VolumeOperationOptions,
) -> Result<ApplicationRecovery> {
    if claimed_steps > MAX_STEPS {
        return Err(Error::SizeLimit);
    }
    let mut journal = Journal {
        reader: read_step,
        count: claimed_steps,
        next: 0,
        lookahead: None,
        blocked: false,
    };
    classify_inner(baseline, merge, manifest, options, Some(&mut journal))
}

pub(super) struct Journal<'borrow, 'callback> {
    reader: &'borrow mut Reader<'callback>,
    count: u64,
    next: u64,
    lookahead: Option<(Claim, Option<Observation>)>,
    blocked: bool,
}
#[derive(Default)]
pub(super) struct Evidence {
    seen: bool,
    invalid: bool,
    parent: Option<ApplicationIdentity>,
    staged: Option<ApplicationFileObservation>,
    installed: bool,
}
impl Evidence {
    pub(super) fn classify(
        &self,
        parent: &ApplicationIdentity,
        target: &Option<ApplicationFileObservation>,
        retained: &Option<ApplicationFileObservation>,
    ) -> Option<ApplicationRecoveryKind> {
        if !self.seen && !self.invalid {
            return None;
        }
        if self.invalid || self.parent.as_ref() != Some(parent) || self.staged.is_none() {
            return Some(ApplicationRecoveryKind::Unknown);
        }
        Some(if self.installed {
            if target == &self.staged && retained.is_none() {
                ApplicationRecoveryKind::After
            } else {
                ApplicationRecoveryKind::Diverged
            }
        } else if target.is_none() && retained == &self.staged {
            ApplicationRecoveryKind::Staged
        } else {
            ApplicationRecoveryKind::Diverged
        })
    }
}
impl Journal<'_, '_> {
    fn read(&mut self, control: &Control) -> Result<Option<(Claim, Option<Observation>)>> {
        if let Some(step) = self.lookahead.take() {
            return Ok(Some(step));
        }
        if self.next == self.count {
            return Ok(None);
        }
        control.check("recovery-journal")?;
        let sequence = self.next;
        self.next += 1;
        let raw = (self.reader)(sequence)?;
        control.check("recovery-journal-read")?;
        let parsed = raw.and_then(|(claim, observation)| {
            let c: Claim = decode(claim)?;
            if c.sequence != sequence {
                return None;
            }
            let o = observation.map(decode::<Observation>).transpose_option()?;
            if o.as_ref().is_some_and(|o| o.claim != c) {
                return None;
            }
            Some((c, o))
        });
        if parsed.is_none() {
            self.blocked = true;
        }
        Ok(parsed)
    }
    pub(super) fn for_change(
        &mut self,
        index: usize,
        manifest: &ApplicationManifest,
        manifest_digest: &str,
        control: &Control,
    ) -> Result<Evidence> {
        let c = &manifest.changes[index];
        let mut evidence = Evidence::default();
        let mut complete = false;
        let mut terminal = false;
        let mut parent_depth = c.original_parent_depth;
        while !self.blocked {
            let Some((claim, observation)) = self.read(control)? else {
                break;
            };
            if claim.change_index >= manifest.changes.len() {
                self.blocked = true;
                break;
            }
            if claim.change_index != index {
                if complete && claim.change_index == index + 1 {
                    self.lookahead = Some((claim, observation));
                    return Ok(evidence);
                }
                self.blocked = true;
                break;
            }
            evidence.seen = true;
            if complete
                || terminal
                || claim.operation_id != manifest.operation_id.to_string()
                || claim.manifest_digest != manifest_digest
                || claim.original.as_ref().map(FileData::view) != c.before
                || claim.after.as_ref().map(Fingerprint::view) != c.after
                || claim.installed_mode != c.installed_mode
            {
                self.blocked = true;
                break;
            }
            let is_parent = claim.kind == "createParent";
            if is_parent {
                let path = c
                    .path
                    .split('/')
                    .take(parent_depth + 1)
                    .collect::<Vec<_>>()
                    .join("/");
                if parent_depth >= c.path.matches('/').count()
                    || claim.path != path
                    || claim.retained_name.is_some()
                    || claim.staged.is_some()
                    || evidence.staged.is_some()
                {
                    self.blocked = true;
                    break;
                }
                parent_depth += 1;
            } else if claim.path != c.path
                || claim.retained_name.as_deref() != Some(c.retained_name.as_str())
            {
                self.blocked = true;
                break;
            }
            let Some(o) = observation else {
                evidence.invalid = true;
                terminal = true;
                continue;
            };
            if !o.entered
                || !o.completed
                || !o.callback_returned_success
                || o.namespace_returned_success != Some(true)
                || o.duplicate_token_attempt
                || o.failure.is_some()
            {
                evidence.invalid = true;
                terminal = true;
                continue;
            }
            if is_parent {
                // A separately opened inode is not proof of mkdir ownership.
                if o.directory_creation_identity_proven
                    || o.target_sampled
                    || o.retained_sampled
                    || o.target.is_some()
                    || o.retained.is_some()
                    || o.opened_directory_metadata.as_ref().is_none_or(|d| {
                        Some(&d.identity) != o.opened_directory.as_ref() || !d.valid()
                    })
                {
                    self.blocked = true;
                }
                continue;
            }
            if o.opened_directory.is_some()
                || o.opened_directory_metadata.is_some()
                || o.directory_creation_identity_proven
                || !o.target_sampled
                || !o.retained_sampled
            {
                evidence.invalid = true;
                terminal = true;
                continue;
            }
            let parent = claim.parent.view();
            let target = o.target.as_ref().map(FileData::view);
            let retained = o.retained.as_ref().map(FileData::view);
            let staged = claim.staged.as_ref().map(FileData::view);
            match claim.kind.as_str() {
                "stageFile"
                    if evidence.staged.is_none()
                        && staged.is_none()
                        && c.after.is_some()
                        && target == c.before
                        && retained.as_ref().is_some_and(|r| {
                            Some(&r.fingerprint) == c.after.as_ref()
                                && Some(r.mode) == c.installed_mode
                                && valid_xattr_summary(&r.caller_accessible_xattrs)
                        }) =>
                {
                    evidence.parent = Some(parent);
                    evidence.staged = retained;
                }
                "add" | "exchange"
                    if evidence.staged.is_some()
                        && (claim.kind == "add") == c.before.is_none()
                        && staged == evidence.staged
                        && target == evidence.staged
                        && retained == c.before
                        && evidence.parent.as_ref() == Some(&parent) =>
                {
                    evidence.installed = true;
                    complete = true;
                }
                "displace"
                    if c.after.is_none()
                        && c.before.is_some()
                        && staged.is_none()
                        && target.is_none()
                        && retained == c.before
                        && evidence.staged.is_none() =>
                {
                    complete = true;
                }
                _ => {
                    self.blocked = true;
                }
            }
        }
        evidence.invalid |= self.blocked;
        Ok(evidence)
    }
    pub(super) fn finish(&mut self, control: &Control) -> Result<()> {
        // Drain even unavailable evidence so the caller can verify its complete
        // captured immutable chain and detect changed/missing later records.
        self.lookahead.take();
        while self.next < self.count {
            control.check("recovery-journal-drain")?;
            let sequence = self.next;
            self.next += 1;
            (self.reader)(sequence)?;
            control.check("recovery-journal-drained")?;
        }
        Ok(())
    }
}
trait TransposeOption<T> {
    fn transpose_option(self) -> Option<Option<T>>;
}
impl<T> TransposeOption<T> for Option<Option<T>> {
    fn transpose_option(self) -> Option<Option<T>> {
        match self {
            None => Some(None),
            Some(Some(value)) => Some(Some(value)),
            Some(None) => None,
        }
    }
}
fn decode<T: serde::de::DeserializeOwned + Serialize>(value: Value) -> Option<T> {
    // Serialize into a counting sink, never allocate a second unbounded buffer.
    struct Bound(usize);
    impl Write for Bound {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_add(bytes.len())
                .filter(|n| *n <= STEP_BYTES)
                .ok_or_else(|| std::io::Error::other("Journal metadata bound"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut pending = vec![(&value, 0usize)];
    let mut nodes = 0usize;
    while let Some((value, depth)) = pending.pop() {
        nodes += 1;
        if depth > 16 || nodes > 4096 {
            return None;
        }
        match value {
            Value::Array(a) => {
                if a.len() > 4096 {
                    return None;
                }
                pending.extend(a.iter().map(|v| (v, depth + 1)));
            }
            Value::Object(o) => {
                if o.len() > 4096 {
                    return None;
                }
                pending.extend(o.values().map(|v| (v, depth + 1)));
            }
            _ => {}
        }
    }
    serde_json::to_writer(Bound(0), &value).ok()?;
    let parsed: T = serde_json::from_value(value.clone()).ok()?;
    // Require explicit nullable fields too; unknown nested fields are rejected.
    (serde_json::to_value(&parsed).ok()? == value).then_some(parsed)
}
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Identity {
    device: u64,
    inode: u64,
}
impl Identity {
    fn view(&self) -> ApplicationIdentity {
        ApplicationIdentity {
            device: self.device,
            inode: self.inode,
        }
    }
}
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Xattrs {
    version: u32,
    count: usize,
    name_bytes: usize,
    value_bytes: usize,
    encoded_bytes: usize,
    sha256: String,
}
impl Xattrs {
    fn view(&self) -> ApplicationAccessibleXattrs {
        ApplicationAccessibleXattrs {
            version: self.version,
            count: self.count,
            name_bytes: self.name_bytes,
            value_bytes: self.value_bytes,
            encoded_bytes: self.encoded_bytes,
            sha256: self.sha256.clone(),
        }
    }
}
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Fingerprint {
    git_object_id: String,
    content_hash: String,
    bytes: u64,
    executable: bool,
}
impl Fingerprint {
    fn view(&self) -> FileFingerprint {
        FileFingerprint {
            git_object_id: self.git_object_id.clone(),
            content_hash: self.content_hash.clone(),
            bytes: self.bytes,
            executable: self.executable,
        }
    }
}
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FileData {
    caller_accessible_xattrs: Xattrs,
    identity: Identity,
    fingerprint: Fingerprint,
    mode: u32,
    uid: u32,
    gid: u32,
}
impl FileData {
    fn view(&self) -> ApplicationFileObservation {
        ApplicationFileObservation {
            caller_accessible_xattrs: self.caller_accessible_xattrs.view(),
            identity: self.identity.view(),
            fingerprint: self.fingerprint.view(),
            mode: self.mode,
            uid: self.uid,
            gid: self.gid,
        }
    }
}
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DirectoryData {
    identity: Identity,
    mode: u32,
    uid: u32,
    gid: u32,
    caller_accessible_xattrs: Xattrs,
}
impl DirectoryData {
    fn valid(&self) -> bool {
        self.mode & !0o755 == 0
            && self.mode & 0o700 == 0o700
            && valid_xattr_summary(&self.caller_accessible_xattrs.view())
    }
}
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Claim {
    operation_id: String,
    manifest_digest: String,
    sequence: u64,
    change_index: usize,
    kind: String,
    path: String,
    retained_name: Option<String>,
    parent: Identity,
    original: Option<FileData>,
    staged: Option<FileData>,
    after: Option<Fingerprint>,
    installed_mode: Option<u32>,
}
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Observation {
    claim: Claim,
    entered: bool,
    namespace_returned_success: Option<bool>,
    completed: bool,
    callback_returned_success: bool,
    duplicate_token_attempt: bool,
    opened_directory: Option<Identity>,
    opened_directory_metadata: Option<DirectoryData>,
    directory_creation_identity_proven: bool,
    target_sampled: bool,
    retained_sampled: bool,
    target: Option<FileData>,
    retained: Option<FileData>,
    failure: Option<String>,
}
