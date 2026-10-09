//! Bounded native chunk sink, not an HTTP client or installer. Only the retained
//! live owner can create/write its exclusive artifact. Saved records never
//! reconstruct an owner, resume a transfer, or turn matching bytes into one.
use super::{
    planning, refusal,
    staging_fs::{ArtifactFile, CHUNK_BYTES},
    staging_journal as journal, storage, ArtifactStageReceipt, ArtifactStageStatus,
    ArtifactStagingDirectory, AuthenticatedBackupObservation, BackupObservation, ReleaseReceipt,
    ReleaseUpdateService,
};
use crate::Result;
use codeswitch_storage::DispatchGuard;
use journal::{Intent, Record, Seen};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

/// Retained references, not proof of physical bundle preservation/compatibility.
/// The sealed backup observation can only be obtained by package authentication;
/// even then an original upgrade binding and later reauthentication are needed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
#[serde(transparent)]
pub struct RollbackReferences {
    saved: RollbackReferenceObservation,
}
/// Read-only saved evidence. Deserializing this display cannot create the sealed
/// native input accepted by prepare_artifact_stage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RollbackReferenceObservation {
    pub bundle_path: Option<PathBuf>,
    pub bundle_evidence_digest: Option<String>,
    pub backup: Option<BackupObservation>,
    pub bundle_preservation_verified: bool,
    pub upgrade_binding_verified: bool,
}
impl RollbackReferences {
    pub fn from_native_observations(
        bundle: Option<(PathBuf, String)>,
        backup: Option<&AuthenticatedBackupObservation>,
    ) -> Result<Self> {
        let (bundle_path, bundle_evidence_digest) =
            bundle.map_or((None, None), |(path, digest)| (Some(path), Some(digest)));
        let value = Self {
            saved: RollbackReferenceObservation {
                bundle_path,
                bundle_evidence_digest,
                backup: backup.map(planning::backup_observation),
                bundle_preservation_verified: false,
                upgrade_binding_verified: false,
            },
        };
        value.saved.validate()?;
        Ok(value)
    }
}
impl RollbackReferenceObservation {
    pub(super) fn validate(&self) -> Result<()> {
        if self.bundle_preservation_verified
            || self.upgrade_binding_verified
            || self.bundle_path.is_some() != self.bundle_evidence_digest.is_some()
            || self.bundle_path.as_ref().is_some_and(|path| {
                !path.is_absolute()
                    || path.as_os_str().len() > 4096
                    || path.components().any(|p| {
                        matches!(
                            p,
                            std::path::Component::ParentDir | std::path::Component::CurDir
                        )
                    })
            })
            || self
                .bundle_evidence_digest
                .as_ref()
                .is_some_and(|digest| !valid_hash(digest))
            || self.backup.as_ref().is_some_and(|backup| {
                backup.request_id.is_nil()
                    || !valid_hash(&backup.database_sha256)
                    || backup.schema == 0
                    || backup.observed_at_ms == 0
                    || !backup.requires_original_upgrade_binding
                    || !backup.requires_reauthentication
            })
        {
            return Err(refusal(
                "rollback references are invalid or claim unsupported preservation authority",
            ));
        }
        Ok(())
    }
}
fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactStageChunkReceipt {
    pub request_id: Uuid,
    pub offset: u64,
    pub byte_count: usize,
    pub sha256: String,
    pub acknowledged_total: u64,
}
/// Authenticated original journal observation, not fresh filesystem verification
/// or a reconstructible transfer/install owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactStageInspection {
    pub receipt: ArtifactStageReceipt,
    pub manifest: ReleaseReceipt,
    pub directory: super::StagingDirectoryObservation,
    pub staged_path: PathBuf,
    pub rollback: RollbackReferenceObservation,
    pub download: Option<super::ReleaseDownloadProvenance>,
    pub recovery_required: bool,
    pub execution_available: bool,
}
/// Sticky cancellation only; no write, admission or recovery authority.
#[derive(Clone, Default)]
pub struct ArtifactStageStop(Arc<AtomicBool>);
impl ArtifactStageStop {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    /// Read-only observation of the same sticky original cancellation token.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}
pub(super) struct VerifiedArtifactSource<'a> {
    pub directory: &'a ArtifactStagingDirectory,
    pub file: &'a mut ArtifactFile,
    pub original: Record,
    pub stop: ArtifactStageStop,
    live_download: Option<&'a super::installed_identity::download_owned::DownloadEffectBinding<'a>>,
}
fn revalidate_original(
    service: &ReleaseUpdateService<'_>,
    original: &Record,
    stop: &ArtifactStageStop,
    dispatch: &DispatchGuard<'_>,
    deadline: Instant,
) -> Result<()> {
    service
        .store
        .validate_dispatch_guard(dispatch)
        .map_err(super::persist)?;
    if original.receipt.status != ArtifactStageStatus::Verified
        || stop.is_cancelled()
        || Instant::now() >= deadline
        || journal::original(service.store, service.trust, original.intent.request_id)?.as_ref()
            != Some(original)
    {
        return Err(refusal("original verified artifact is no longer available"));
    }
    if let Some(download) = &original.intent.download {
        download.current_core(service.store)?;
    }
    storage::current_for_staging(service, &original.intent.manifest)?;
    Ok(())
}
impl<'a> VerifiedArtifactSource<'a> {
    pub(super) fn live_download(
        &self,
    ) -> Option<&'a super::installed_identity::download_owned::DownloadEffectBinding<'a>> {
        self.live_download
    }

    pub(super) fn revalidate_with_dispatch(
        &self,
        service: &ReleaseUpdateService<'_>,
        dispatch: &DispatchGuard<'_>,
        deadline: Instant,
    ) -> Result<()> {
        if let Some(binding) = self.live_download {
            binding.check(service.store, dispatch, false)?;
        }
        let expected = self
            .original
            .receipt
            .file
            .as_ref()
            .ok_or_else(|| refusal("original verified artifact observation absent"))?;
        self.file.revalidate(
            self.directory,
            expected,
            &self.original.intent.artifact.sha256,
            || revalidate_original(service, &self.original, &self.stop, dispatch, deadline),
        )
    }
}
/// No Clone/Deserialize and no restart/adopt constructor. Drop closes original
/// descriptors only, leaving intent and any partial artifact for inspection.
pub struct ArtifactStage<'a> {
    service: ReleaseUpdateService<'a>,
    directory: ArtifactStagingDirectory,
    claim: Record,
    prior_revision: u64,
    persistence_attempted: bool,
    reserved: bool,
    create_attempted: bool,
    file: Option<ArtifactFile>,
    acknowledged: u64,
    last_chunk: Option<ArtifactStageChunkReceipt>,
    pending_terminal: Option<Record>,
    live_download: Option<&'a super::installed_identity::download_owned::DownloadEffectBinding<'a>>,
    deadline: Instant,
    stop: ArtifactStageStop,
}
impl<'a> ReleaseUpdateService<'a> {
    /// Prepare only. Call reserve on this exact owner before providing bytes.
    /// An existing request returns an error and must use read-only inspection;
    /// it can never obtain another live writer by repeating preparation.
    pub fn prepare_artifact_stage(
        &self,
        request_id: Uuid,
        manifest: &ReleaseReceipt,
        directory: ArtifactStagingDirectory,
        rollback: RollbackReferences,
    ) -> Result<ArtifactStage<'a>> {
        if request_id.is_nil() {
            return Err(refusal("staging requires an original request UUID"));
        }
        let _gate = self.store.dispatch_guard().map_err(super::persist)?;
        if journal::original(self.store, self.trust, request_id)?.is_some() {
            return Err(refusal(
                "this staging request already exists; inspect its original receipt",
            ));
        }
        let prior = journal::latest(self.store, self.trust)?;
        if prior.as_ref().is_some_and(|record| {
            matches!(
                record.receipt.status,
                ArtifactStageStatus::Claimed | ArtifactStageStatus::RecoveryRequired
            )
        }) {
            return Err(refusal(
                "the original unresolved staging attempt must be reconciled first",
            ));
        }
        let mut retained = prior
            .as_ref()
            .map_or_else(Vec::new, |record| record.retained.clone());
        if retained.len() >= journal::MAX_RETAINED {
            return Err(refusal(
                "staging replay retention is full; authenticated archival is required",
            ));
        }
        storage::current_for_staging(self, manifest)?;
        directory.verify()?;
        rollback.saved.validate()?;
        let original = storage::original_manifest(self.store, self.trust, manifest)?;
        let intent = Intent {
            request_id,
            owner_nonce: Uuid::new_v4(),
            manifest: manifest.clone(),
            artifact: original.envelope.payload.artifact,
            directory: directory.observation().clone(),
            rollback: rollback.saved,
            claimed_at_ms: super::now(),
            download: None,
        };
        let prior_revision = prior.as_ref().map_or(0, |record| record.receipt.revision);
        let intent_digest = journal::digest(&intent)?;
        retained.push(Seen {
            request_id,
            intent_digest: intent_digest.clone(),
            intent_revision: prior_revision + 1,
            terminal_revision: None,
        });
        let receipt = ArtifactStageReceipt {
            request_id,
            revision: prior_revision + 1,
            intent_digest,
            status: ArtifactStageStatus::Claimed,
            expected_artifact_sha256: intent.artifact.sha256.clone(),
            expected_artifact_bytes: intent.artifact.size_bytes,
            bytes_acknowledged: 0,
            observed_sha256: None,
            file: None,
            observed_at_ms: super::now(),
            execution_available: false,
        };
        Ok(ArtifactStage {
            service: ReleaseUpdateService::with_native_trust(
                self.store,
                self.installed.clone(),
                self.trust,
            ),
            directory,
            claim: Record {
                intent,
                receipt,
                retained,
            },
            prior_revision,
            persistence_attempted: false,
            reserved: false,
            create_attempted: false,
            file: None,
            acknowledged: 0,
            last_chunk: None,
            pending_terminal: None,
            live_download: None,
            deadline: Instant::now() + Duration::from_secs(300),
            stop: ArtifactStageStop::default(),
        })
    }
    pub fn inspect_artifact_stage(&self, request_id: Uuid) -> Result<Option<ArtifactStageReceipt>> {
        let _gate = self.store.dispatch_guard().map_err(super::persist)?;
        journal::original(self.store, self.trust, request_id)
            .map(|record| record.map(|record| record.receipt))
    }
    /// Reads original intent/result only; no file is opened or adopted.
    pub fn inspect_artifact_stage_details(
        &self,
        request_id: Uuid,
    ) -> Result<Option<ArtifactStageInspection>> {
        let _gate = self.store.dispatch_guard().map_err(super::persist)?;
        Ok(
            journal::original(self.store, self.trust, request_id)?.map(|record| {
                let recovery_required = matches!(
                    record.receipt.status,
                    ArtifactStageStatus::Claimed | ArtifactStageStatus::RecoveryRequired
                );
                ArtifactStageInspection {
                    staged_path: record
                        .intent
                        .directory
                        .path
                        .join(super::staging_fs::leaf(request_id)),
                    receipt: record.receipt,
                    manifest: record.intent.manifest,
                    directory: record.intent.directory,
                    rollback: record.intent.rollback,
                    download: record.intent.download,
                    recovery_required,
                    execution_available: false,
                }
            }),
        )
    }
}
impl<'a> ArtifactStage<'a> {
    pub(super) fn original_preparation_inputs(
        &self,
    ) -> Result<(
        crate::execution::CoreSession,
        codeswitch_providers::connection::inspection::MeasuredExecutable,
        super::NativeBundleTrust,
    )> {
        self.live_download
            .ok_or_else(|| refusal("original installed download binding is unavailable"))?
            .preparation_inputs(self.service.store, self.request_id())
    }

    pub(super) fn bind_original_owner(
        &mut self,
        binding: &'a super::installed_identity::download_owned::DownloadEffectBinding<'a>,
        stop: ArtifactStageStop,
    ) -> Result<()> {
        if self.persistence_attempted || self.reserved || self.live_download.is_some() {
            return Err(refusal("original live download binding already consumed"));
        }
        let dispatch = self
            .service
            .store
            .dispatch_guard()
            .map_err(super::persist)?;
        binding.check(self.service.store, &dispatch, false)?;
        if stop.is_cancelled() {
            return Err(refusal("original download is stopped"));
        }
        self.live_download = Some(binding);
        self.stop = stop;
        Ok(())
    }
    fn check_live_download(&self, dispatch: &DispatchGuard<'_>, full: bool) -> Result<()> {
        if let Some(binding) = self.live_download {
            binding.check(self.service.store, dispatch, full)?;
        }
        Ok(())
    }
    /// Rechecks a completed live staging owner under the caller's exact Store
    /// guard. Does not resume, download, create, write or settle anything.
    pub fn revalidate_with_dispatch(&self, dispatch: &DispatchGuard<'_>) -> Result<()> {
        let original = self
            .pending_terminal
            .as_ref()
            .ok_or_else(|| refusal("original verified staging result absent"))?;
        let deadline = Instant::now() + Duration::from_secs(300);
        revalidate_original(&self.service, original, &self.stop, dispatch, deadline)?;
        self.check_live_download(dispatch, false)?;
        let expected = original
            .receipt
            .file
            .as_ref()
            .ok_or_else(|| refusal("original staged file observation absent"))?;
        self.file
            .as_ref()
            .ok_or_else(|| refusal("original artifact descriptor absent"))?
            .revalidate(
                &self.directory,
                expected,
                &original.intent.artifact.sha256,
                || revalidate_original(&self.service, original, &self.stop, dispatch, deadline),
            )
    }
    pub(super) fn verified_source(
        &mut self,
    ) -> Result<(VerifiedArtifactSource<'_>, ReleaseUpdateService<'_>)> {
        let _gate = self
            .service
            .store
            .dispatch_guard()
            .map_err(super::persist)?;
        let original = self
            .pending_terminal
            .as_ref()
            .filter(|record| record.receipt.status == ArtifactStageStatus::Verified)
            .ok_or_else(|| {
                refusal("bundle preparation requires the original live verified artifact")
            })?;
        if self.stop.is_cancelled()
            || journal::original(self.service.store, self.service.trust, self.request_id())?
                .as_ref()
                != Some(original)
        {
            return Err(refusal("original verified artifact is no longer available"));
        }
        storage::current_for_staging(&self.service, &original.intent.manifest)?;
        self.check_live_download(&_gate, false)?;
        self.directory.verify()?;
        Ok((
            VerifiedArtifactSource {
                directory: &self.directory,
                file: self
                    .file
                    .as_mut()
                    .ok_or_else(|| refusal("original artifact descriptor is absent"))?,
                original: original.clone(),
                stop: self.stop.clone(),
                live_download: self.live_download,
            },
            ReleaseUpdateService::with_native_trust(
                self.service.store,
                self.service.installed.clone(),
                self.service.trust,
            ),
        ))
    }
    pub(super) fn download_source(&self) -> Result<super::GitHubReleaseAsset> {
        let _gate = self
            .service
            .store
            .dispatch_guard()
            .map_err(super::persist)?;
        storage::original_manifest(
            self.service.store,
            self.service.trust,
            &self.claim.intent.manifest,
        )?
        .envelope
        .payload
        .download
        .ok_or_else(|| refusal("manifest format 2 with a signed download locator is required"))
    }
    pub(super) fn bind_download(
        &mut self,
        binding: super::ReleaseDownloadProvenance,
    ) -> Result<()> {
        if self.persistence_attempted || self.reserved || self.claim.intent.download.is_some() {
            return Err(refusal("staging download binding was already consumed"));
        }
        let _gate = self
            .service
            .store
            .dispatch_guard()
            .map_err(super::persist)?;
        binding.validate()?;
        binding.current_core(self.service.store)?;
        codeswitch_providers::qualification::verify_file_identity(&binding.helper)
            .map_err(|_| refusal("release DNS helper measurement changed"))?;
        self.claim.intent.download = Some(binding);
        let digest = journal::digest(&self.claim.intent)?;
        self.claim.receipt.intent_digest = digest.clone();
        self.claim
            .retained
            .last_mut()
            .ok_or_else(|| refusal("original staging identity is missing"))?
            .intent_digest = digest;
        Ok(())
    }
    pub(super) fn download_guard<T>(&self, effect: impl FnOnce() -> Result<T>) -> Result<T> {
        let _gate = self
            .service
            .store
            .dispatch_guard()
            .map_err(super::persist)?;
        if !self.reserved
            || self.pending_terminal.is_some()
            || Instant::now() >= self.deadline
            || self.stop.0.load(Ordering::Acquire)
            || journal::original(self.service.store, self.service.trust, self.request_id())?
                != Some(self.claim.clone())
            || journal::latest(self.service.store, self.service.trust)? != Some(self.claim.clone())
        {
            return Err(refusal("original release download is no longer current"));
        }
        self.claim
            .intent
            .download
            .as_ref()
            .ok_or_else(|| refusal("original download binding is missing"))?
            .current_core(self.service.store)?;
        storage::current_for_staging(&self.service, &self.claim.intent.manifest)?;
        self.check_live_download(&_gate, false)?;
        let value = effect()?;
        self.check_live_download(&_gate, false)?;
        Ok(value)
    }
    pub(super) fn download_manifest_digest(&self) -> &str {
        &self.claim.intent.manifest.digest
    }
    pub(super) fn download_intent_digest(&self) -> &str {
        &self.claim.receipt.intent_digest
    }
    pub(super) fn expected_bytes(&self) -> u64 {
        self.claim.intent.artifact.size_bytes
    }
    pub fn request_id(&self) -> Uuid {
        self.claim.intent.request_id
    }
    pub fn stop_handle(&self) -> ArtifactStageStop {
        self.stop.clone()
    }
    pub fn reserve(&mut self) -> Result<ArtifactStageReceipt> {
        let gate = self
            .service
            .store
            .dispatch_guard()
            .map_err(super::persist)?;
        if let Some(saved) =
            journal::original(self.service.store, self.service.trust, self.request_id())?
        {
            if !self.persistence_attempted || saved != self.claim {
                return Err(refusal(
                    "original staging claim differs or is no longer live",
                ));
            }
            self.reserved = true;
            return Ok(saved.receipt);
        }
        if self.reserved || Instant::now() >= self.deadline || self.stop.0.load(Ordering::Acquire) {
            return Err(refusal("original staging reservation is unavailable"));
        }
        let latest = journal::latest(self.service.store, self.service.trust)?;
        if latest.as_ref().map_or(0, |record| record.receipt.revision) != self.prior_revision {
            return Err(refusal(
                "another staging attempt advanced the original slot",
            ));
        }
        self.directory.verify()?;
        storage::current_for_staging(&self.service, &self.claim.intent.manifest)?;
        if let Some(download) = &self.claim.intent.download {
            download.current_core(self.service.store)?;
        }
        self.check_live_download(&gate, false)?;
        self.persistence_attempted = true; // Before the first persistence attempt.
        journal::commit(self.service.store, &gate, &self.claim)?;
        stage_fault(1)?;
        let saved = journal::original(self.service.store, self.service.trust, self.request_id())?
            .ok_or_else(|| refusal("original staging claim was not observed"))?;
        if saved != self.claim {
            return Err(refusal("original staging claim differs"));
        }
        self.reserved = true;
        Ok(saved.receipt)
    }
    pub fn write_chunk(&mut self, offset: u64, bytes: &[u8]) -> Result<ArtifactStageChunkReceipt> {
        if bytes.is_empty() || bytes.len() > CHUNK_BYTES {
            return Err(refusal("staging chunks must contain at most 64 KiB"));
        }
        let hash = format!("{:x}", Sha256::digest(bytes));
        if let Some(last) = &self.last_chunk {
            if last.offset == offset && last.byte_count == bytes.len() && last.sha256 == hash {
                return Ok(last.clone());
            }
        }
        if !self.reserved
            || self.pending_terminal.is_some()
            || offset != self.acknowledged
            || offset
                .checked_add(bytes.len() as u64)
                .is_none_or(|total| total > self.claim.intent.artifact.size_bytes)
        {
            return Err(refusal(
                "staging chunk does not match the original live offset and bounds",
            ));
        }
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.write_original(bytes)));
        if !matches!(result, Ok(Ok(()))) {
            self.freeze(ArtifactStageStatus::RecoveryRequired, None, None);
            return Err(refusal("artifact write outcome requires original-owner reconciliation; no transfer will be retried"));
        }
        self.acknowledged += bytes.len() as u64;
        let receipt = ArtifactStageChunkReceipt {
            request_id: self.request_id(),
            offset,
            byte_count: bytes.len(),
            sha256: hash,
            acknowledged_total: self.acknowledged,
        };
        self.last_chunk = Some(receipt.clone());
        Ok(receipt)
    }
    fn write_original(&mut self, bytes: &[u8]) -> Result<()> {
        let _gate = self
            .service
            .store
            .dispatch_guard()
            .map_err(super::persist)?;
        if journal::original(self.service.store, self.service.trust, self.request_id())?
            != Some(self.claim.clone())
            || journal::latest(self.service.store, self.service.trust)? != Some(self.claim.clone())
            || Instant::now() >= self.deadline
            || self.stop.0.load(Ordering::Acquire)
        {
            return Err(refusal("original staging owner is no longer current"));
        }
        self.directory.verify()?;
        storage::current_for_staging(&self.service, &self.claim.intent.manifest)?;
        if let Some(download) = &self.claim.intent.download {
            download.current_core(self.service.store)?;
        }
        if self.file.is_none() {
            if self.create_attempted {
                return Err(refusal("exclusive artifact creation was already attempted"));
            }
            self.create_attempted = true; // Consumed before openat, including lost outcome.
            self.file = Some(self.directory.create(
                self.request_id(),
                self.deadline,
                &self.stop.0,
                || {
                    storage::current_for_staging(&self.service, &self.claim.intent.manifest)?;
                    self.check_live_download(&_gate, false)
                },
            )?);
        }
        let service = &self.service;
        let manifest = &self.claim.intent.manifest;
        let live = self.live_download;
        self.file
            .as_mut()
            .ok_or_else(|| refusal("original artifact descriptor is absent"))?
            .write(
                &self.directory,
                bytes,
                self.acknowledged,
                self.deadline,
                &self.stop.0,
                || {
                    storage::current_for_staging(service, manifest)?;
                    if let Some(live) = live {
                        live.check(service.store, &_gate, false)?;
                    }
                    Ok(())
                },
            )
    }
    /// Finishes physical staging only. It neither settles a future transport
    /// owner nor grants extraction, publication, upgrade or rollback authority.
    pub fn finish(&mut self) -> Result<ArtifactStageReceipt> {
        if self.pending_terminal.is_none() {
            if !self.reserved || self.acknowledged != self.claim.intent.artifact.size_bytes {
                return Err(refusal(
                    "the original artifact has not received its exact signed byte count",
                ));
            }
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let service = &self.service;
                let live = self.live_download;
                let dispatch = live
                    .map(|_| service.store.dispatch_guard().map_err(super::persist))
                    .transpose()?;
                if let (Some(live), Some(dispatch)) = (live, dispatch.as_ref()) {
                    live.check(service.store, dispatch, true)?;
                }
                let result = self
                    .file
                    .as_mut()
                    .ok_or_else(|| refusal("original staged artifact is absent"))?
                    .finish(
                        &self.directory,
                        self.claim.intent.artifact.size_bytes,
                        self.deadline,
                        &self.stop.0,
                        || {
                            if let (Some(live), Some(dispatch)) = (live, dispatch.as_ref()) {
                                live.check(service.store, dispatch, false)?;
                            }
                            Ok(())
                        },
                    )?;
                if let (Some(live), Some(dispatch)) = (live, dispatch.as_ref()) {
                    live.check(service.store, dispatch, true)?;
                }
                Ok::<_, crate::Error>(result)
            }));
            match result {
                Ok(Ok((file, hash))) => {
                    let status = if hash == self.claim.intent.artifact.sha256 {
                        ArtifactStageStatus::Verified
                    } else {
                        ArtifactStageStatus::Rejected
                    };
                    self.freeze(status, Some(file), Some(hash));
                }
                _ => self.freeze(ArtifactStageStatus::RecoveryRequired, None, None),
            }
        }
        self.persist_terminal()
    }
    /// Cancellation records uncertainty/partial evidence and stops future bytes.
    /// It never deletes files or clears the original global staging fence.
    pub fn stop(&mut self) -> Result<ArtifactStageReceipt> {
        self.stop.cancel();
        if !self.reserved {
            return Err(refusal("inspect the original pending staging reservation"));
        }
        if self.pending_terminal.is_none() {
            self.freeze(ArtifactStageStatus::RecoveryRequired, None, None);
        }
        self.persist_terminal()
    }
    fn freeze(
        &mut self,
        status: ArtifactStageStatus,
        file: Option<super::StagedFileObservation>,
        hash: Option<String>,
    ) {
        if self.pending_terminal.is_some() {
            return;
        }
        let mut record = self.claim.clone();
        record.receipt.revision += 1;
        record.receipt.status = status;
        record.receipt.bytes_acknowledged = self.acknowledged;
        record.receipt.observed_sha256 = hash;
        record.receipt.file = file;
        record.receipt.observed_at_ms = super::now();
        record
            .retained
            .last_mut()
            .expect("original retained identity")
            .terminal_revision = Some(record.receipt.revision);
        self.pending_terminal = Some(record);
    }
    fn persist_terminal(&mut self) -> Result<ArtifactStageReceipt> {
        let record = self
            .pending_terminal
            .as_ref()
            .ok_or_else(|| refusal("original frozen staging result is absent"))?;
        let gate = self
            .service
            .store
            .dispatch_guard()
            .map_err(super::persist)?;
        let original =
            journal::original(self.service.store, self.service.trust, self.request_id())?;
        if original.as_ref() == Some(record) {
            return Ok(record.receipt.clone());
        }
        if original != Some(self.claim.clone())
            || journal::latest(self.service.store, self.service.trust)? != Some(self.claim.clone())
        {
            return Err(refusal("the original staging result cannot be reconciled"));
        }
        journal::commit(self.service.store, &gate, record)?;
        stage_fault(2)?;
        if journal::original(self.service.store, self.service.trust, self.request_id())?.as_ref()
            != Some(record)
        {
            return Err(refusal(
                "the original frozen staging result was not observed",
            ));
        }
        Ok(record.receipt.clone())
    }
}
#[cfg(not(test))]
fn stage_fault(_: u8) -> Result<()> {
    Ok(())
}
#[cfg(test)]
thread_local! { pub(super) static FAULT: std::cell::Cell<u8> = const { std::cell::Cell::new(0) }; }
#[cfg(test)]
fn stage_fault(boundary: u8) -> Result<()> {
    if FAULT.get() == boundary {
        FAULT.set(0);
        return Err(crate::Error::Persistence(
            "synthetic lost staging ACK".into(),
        ));
    }
    Ok(())
}
