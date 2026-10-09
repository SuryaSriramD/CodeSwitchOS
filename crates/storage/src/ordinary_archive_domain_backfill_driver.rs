//! Historical-only original driver. One complete source capture is retained;
//! each step uses connection identity/change counters instead of reparsing it.
use super::*;
use hmac::Mac;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveDomainBackfillPhase {
    Partial,
    Blocked,
    Interrupted,
    CompleteHistoricalCoverage,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveDomainBackfillProgress {
    pub epoch: Uuid,
    pub manifest_digest: String,
    pub project_id: Uuid,
    pub total_records: usize,
    pub visited_records: usize,
    pub witnessed_records: usize,
    pub blocked_records: usize,
    /// Unresolved complete-census facts outside this selected record pass.
    pub source_blockers: usize,
    pub phase: ArchiveDomainBackfillPhase,
}
pub struct ArchiveDomainBackfillStep {
    pub progress: ArchiveDomainBackfillProgress,
    pub receipt: Option<ArchiveDomainOriginBackfillReceipt>,
    pub auxiliary_receipt: Option<ArchiveAuxiliaryOriginReceipt>,
}
struct Pending {
    index: usize,
    target: ArchiveRequestDomain,
    prepared: PreparedDomainOrigin,
}
/// Native original in-memory operation, not a serialized continuation token.
/// Reopening performs a new complete authenticated census of the same frozen
/// manifest; fixed original witnesses, never a saved cursor, prove completion.
pub struct ArchiveDomainBackfillRun {
    census: accounting::ArchiveDomainOriginCensus,
    writers: DirectChatWriterKeyObservation,
    activity: AuthenticatedAnchoredProjection,
    selected: Vec<usize>,
    stamp: (u64, u64),
    pending: Option<Pending>,
    pending_auxiliary: Option<(usize, auxiliary::PreparedAuxiliaryOrigin)>,
    progress: ArchiveDomainBackfillProgress,
}
impl ArchiveDomainBackfillRun {
    pub fn progress(&self) -> &ArchiveDomainBackfillProgress {
        &self.progress
    }
    fn phase(&mut self) {
        if self.progress.phase == ArchiveDomainBackfillPhase::Interrupted {
            return;
        }
        self.progress.phase = if self.progress.visited_records < self.selected.len() {
            ArchiveDomainBackfillPhase::Partial
        } else if self.progress.blocked_records > 0 || self.progress.source_blockers > 0 {
            ArchiveDomainBackfillPhase::Blocked
        } else {
            ArchiveDomainBackfillPhase::CompleteHistoricalCoverage
        };
    }
    fn advance(&mut self, witnessed: bool) {
        self.progress.visited_records += 1;
        if witnessed {
            self.progress.witnessed_records += 1;
        } else {
            self.progress.blocked_records += 1;
        }
        self.pending = None;
        self.pending_auxiliary = None;
        self.phase();
    }
}
fn stamp(c: &Connection) -> Result<(u64, u64)> {
    Ok((
        c.query_row("PRAGMA data_version", [], |r| r.get(0))?,
        c.total_changes(),
    ))
}
fn original_receipt(
    c: &Connection,
    key: &[u8; 32],
    identity: &RequestIdentity,
    target: &ArchiveRequestDomain,
) -> Result<Option<ArchiveDomainOriginBackfillReceipt>> {
    let (kind, id, _) = target.source(identity)?;
    let name = origin_key(identity.project_id, kind, id);
    let proof = fixed_original(c, &name, &protected(identity.project_id).ownership)?;
    let Some(proof) = proof else {
        if inventory::authenticated_latest_projection_in(c, &name)?.is_some() {
            return Err(Error::IntegrityFailed);
        }
        return Ok(None);
    };
    let origin: DomainOriginRecord = serde_json::from_value(proof.projection)?;
    origin.validate()?;
    if origin.identity != *identity || origin.kind != kind || origin.domain_id != id {
        return Err(Error::IntegrityFailed);
    }
    let original = metadata_in(c, key, identity.project_id, identity.request_id)?
        .ok_or(Error::IntegrityFailed)?;
    if original.identity != *identity
        || request_claims::historical_root_epoch(c, key)? != Some(origin.epoch)
    {
        return Err(Error::IntegrityFailed);
    }
    validate_parent(
        c,
        key,
        &origin,
        matches!(original.provenance, RequestProvenance::FrozenJournal { .. }),
    )?;
    Ok(Some(ArchiveDomainOriginBackfillReceipt {
        identity: identity.clone(),
        kind,
        domain_id: id,
        original_publication_id: origin.first_publication,
        receipt: CommitResult {
            duplicate: true,
            ..proof.result
        },
    }))
}
fn target_for(
    entry: &accounting::ArchiveDomainAccountingRecord,
) -> Result<Option<ArchiveRequestDomain>> {
    let Some(original) = entry.original() else {
        return Ok(None);
    };
    match entry.record().kind {
        ArchiveDomainKind::SourceSettlement => Ok(Some(ArchiveRequestDomain::SourceSettlement)),
        ArchiveDomainKind::ParallelProposal => {
            let Some(source) = &entry.first_record().legacy_source else {
                return Ok(None);
            };
            let prefix = format!("{}:", original.identity.turn_id);
            let suffix = source
                .original_key
                .strip_prefix(&prefix)
                .ok_or(Error::IntegrityFailed)?;
            let target = ArchiveRequestDomain::ParallelProposal {
                native_request_id: suffix.into(),
            };
            if target.source(&original.identity)?.1 != entry.record().id {
                return Err(Error::IntegrityFailed);
            }
            Ok(Some(target))
        }
        _ => Ok(None),
    }
}
impl Store {
    /// Opens only an already frozen, identity-scanned historical migration.
    /// This never freezes a store, starts a producer, or grants activation.
    pub fn open_archive_domain_backfill_run(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        project: Uuid,
        writers: DirectChatWriterKeyObservation,
        activity: AuthenticatedAnchoredProjection,
    ) -> Result<ArchiveDomainBackfillRun> {
        self.dispatch_gate.validate(dispatch)?;
        blobs.validate_application_key(&self.key)?;
        if project.is_nil() {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let before = stamp(&tx)?;
        let mut census = accounting::capture(&tx, &self.key, self.archive_instance, blobs)?;
        census.seal = census.mac(&self.key)?.finalize().into_bytes().to_vec();
        inventory::validate_direct_chat_writer_keys_in(&tx, &self.key, &writers)?;
        if activity.primary_key() != "project.activity.commit-head.v1"
            || activity.companion_key() != "project.activity.registry.v1"
        {
            return Err(Error::InvalidInput);
        }
        inventory::validate_anchored_projection_in(&tx, &self.key, &activity)?;
        let selected: Vec<_> = census
            .records()
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| (entry.record().project_id == project).then_some(index))
            .collect();
        let source_blockers = census.blockers().iter().filter(|blocker| !matches!(blocker,
            accounting::ArchiveDomainAccountingBlocker::ExistingDomainNeedsOrigin { project_id, .. }
            | accounting::ArchiveDomainAccountingBlocker::AuxiliaryCommandAccountingRequired { project_id, .. }
            | accounting::ArchiveDomainAccountingBlocker::OriginalDomainAssociationUnavailable { project_id, .. }
            if *project_id == project)).count();
        let progress = ArchiveDomainBackfillProgress {
            epoch: census.epoch(),
            manifest_digest: census.manifest_digest().into(),
            project_id: project,
            total_records: selected.len(),
            visited_records: 0,
            witnessed_records: 0,
            blocked_records: 0,
            source_blockers,
            phase: ArchiveDomainBackfillPhase::Partial,
        };
        tx.commit()?;
        if stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        let mut run = ArchiveDomainBackfillRun {
            census,
            writers,
            activity,
            selected,
            stamp: before,
            pending: None,
            pending_auxiliary: None,
            progress,
        };
        run.phase();
        Ok(run)
    }
    /// Historical-only receipt read. A recovery result is not vacancy or a
    /// reusable request. Private witness loss does not erase protected identity.
    pub fn read_archive_domain_origin_backfill_receipt(
        &self,
        dispatch: &DispatchGuard<'_>,
        identity: &RequestIdentity,
        target: &ArchiveRequestDomain,
    ) -> Result<ArchiveRecordRead<ArchiveDomainOriginBackfillReceipt>> {
        self.dispatch_gate.validate(dispatch)?;
        identity.validate()?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let value = match original_receipt(&tx, &self.key, identity, target)? {
            Some(receipt) => ArchiveRecordRead::Present(receipt),
            None => ArchiveRecordRead::RecoveryRequired {
                reason: RecoveryReason::AuthenticationUnavailable,
            },
        };
        tx.commit()?;
        Ok(value)
    }
    /// One bounded record per call; the callback is trusted native DTO and
    /// original-association validation, with no Store calls or outward effects.
    /// `false` keeps this record blocked and advances observation only.
    pub fn step_archive_domain_backfill_run(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        run: &mut ArchiveDomainBackfillRun,
        validate: impl FnOnce(
            &accounting::ArchiveDomainAccountingRecord,
            &RequestIdentity,
            &ArchiveRequestDomain,
            &DirectChatWriterKeyObservation,
            &AuthenticatedAnchoredProjection,
        ) -> Result<bool>,
    ) -> Result<ArchiveDomainBackfillStep> {
        self.step_domain_backfill_observed(dispatch, blobs, run, validate, |_| Ok(()))
    }
    pub(super) fn step_domain_backfill_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        run: &mut ArchiveDomainBackfillRun,
        validate: impl FnOnce(
            &accounting::ArchiveDomainAccountingRecord,
            &RequestIdentity,
            &ArchiveRequestDomain,
            &DirectChatWriterKeyObservation,
            &AuthenticatedAnchoredProjection,
        ) -> Result<bool>,
        observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveDomainBackfillStep> {
        self.step_domain_backfill_with_auxiliary_observed(
            dispatch,
            blobs,
            run,
            validate,
            |_| Ok(false),
            observer,
        )
    }
    /// Includes historical Handoff/Policy DTO witnessing. No live alias or
    /// request vacancy result exists, and one cached source is retained.
    pub fn step_archive_domain_backfill_with_auxiliary(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        run: &mut ArchiveDomainBackfillRun,
        validate: impl FnOnce(
            &accounting::ArchiveDomainAccountingRecord,
            &RequestIdentity,
            &ArchiveRequestDomain,
            &DirectChatWriterKeyObservation,
            &AuthenticatedAnchoredProjection,
        ) -> Result<bool>,
        validate_auxiliary: impl FnOnce(&accounting::ArchiveDomainAccountingRecord) -> Result<bool>,
    ) -> Result<ArchiveDomainBackfillStep> {
        self.step_domain_backfill_with_auxiliary_observed(
            dispatch,
            blobs,
            run,
            validate,
            validate_auxiliary,
            |_| Ok(()),
        )
    }
    pub(in crate::ordinary_archive::publication::domain_origins) fn step_domain_backfill_with_auxiliary_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        run: &mut ArchiveDomainBackfillRun,
        validate: impl FnOnce(
            &accounting::ArchiveDomainAccountingRecord,
            &RequestIdentity,
            &ArchiveRequestDomain,
            &DirectChatWriterKeyObservation,
            &AuthenticatedAnchoredProjection,
        ) -> Result<bool>,
        validate_auxiliary: impl FnOnce(&accounting::ArchiveDomainAccountingRecord) -> Result<bool>,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveDomainBackfillStep> {
        let started = std::time::Instant::now();
        self.dispatch_gate.validate(dispatch)?;
        blobs.validate_application_key(&self.key)?;
        run.census.authenticate(self)?;
        if run.pending_auxiliary.is_some()
            || run
                .selected
                .get(run.progress.visited_records)
                .is_some_and(|index| {
                    matches!(
                        run.census.records()[*index].record().kind,
                        ArchiveDomainKind::Handoff | ArchiveDomainKind::FailoverPolicy
                    )
                })
        {
            return self.step_auxiliary_backfill_observed(
                dispatch,
                blobs,
                run,
                validate_auxiliary,
                observer,
            );
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before = stamp(&tx)?;
        // Pending original receipt takes precedence over source or stamp drift.
        if let Some(pending) = &run.pending {
            let origin = &pending.prepared.origin;
            if let Some(receipt) =
                original_receipt(&tx, &self.key, &origin.identity, &pending.target)?
            {
                pending
                    .prepared
                    .recover_original(&tx)?
                    .ok_or(Error::IntegrityFailed)?;
                tx.commit()?;
                if before != run.stamp || stamp(&c)? != before {
                    run.progress.phase = ArchiveDomainBackfillPhase::Interrupted;
                }
                run.advance(true);
                return Ok(ArchiveDomainBackfillStep {
                    progress: run.progress.clone(),
                    receipt: Some(receipt),
                    auxiliary_receipt: None,
                });
            }
        }
        if run.progress.phase == ArchiveDomainBackfillPhase::Interrupted || before != run.stamp {
            run.progress.phase = ArchiveDomainBackfillPhase::Interrupted;
            return Err(Error::IntegrityFailed);
        }
        if run.progress.visited_records == run.selected.len() {
            tx.commit()?;
            if stamp(&c)? != before {
                run.progress.phase = ArchiveDomainBackfillPhase::Interrupted;
            }
            return Ok(ArchiveDomainBackfillStep {
                progress: run.progress.clone(),
                receipt: None,
                auxiliary_receipt: None,
            });
        }
        let index = run.selected[run.progress.visited_records];
        let entry = &run.census.records()[index];
        let Some(target) = target_for(entry)? else {
            tx.commit()?;
            if stamp(&c)? != before {
                run.progress.phase = ArchiveDomainBackfillPhase::Interrupted;
            }
            run.advance(false);
            return Ok(ArchiveDomainBackfillStep {
                progress: run.progress.clone(),
                receipt: None,
                auxiliary_receipt: None,
            });
        };
        let identity = &entry.original().ok_or(Error::IntegrityFailed)?.identity;
        if entry.has_origin() {
            let receipt = original_receipt(&tx, &self.key, identity, &target)?
                .ok_or(Error::IntegrityFailed)?;
            tx.commit()?;
            if stamp(&c)? != before {
                run.progress.phase = ArchiveDomainBackfillPhase::Interrupted;
            }
            run.advance(true);
            return Ok(ArchiveDomainBackfillStep {
                progress: run.progress.clone(),
                receipt: Some(receipt),
                auxiliary_receipt: None,
            });
        }
        if run.pending.is_none() {
            let prepared = prepare_in(&tx, &self.key, &run.census, entry, &target)?;
            run.pending = Some(Pending {
                index,
                target,
                prepared,
            });
        }
        let pending = run.pending.as_ref().ok_or(Error::IntegrityFailed)?;
        if pending.index != index {
            return Err(Error::IntegrityFailed);
        }
        inventory::validate_direct_chat_writer_keys_in(&tx, &self.key, &run.writers)?;
        inventory::validate_anchored_projection_in(&tx, &self.key, &run.activity)?;
        request_claims::active_lifecycle(&tx, &pending.prepared.lifecycle)?;
        // Blobs are outside SQLite. Reauthenticate every selected original
        // version without reopening/reparsing any full legacy journal.
        for version in entry.versions() {
            if started.elapsed() > std::time::Duration::from_secs(5) {
                return Err(Error::InvalidInput);
            }
            if blobs.get(&version.record().body)? != version.canonical_body() {
                return Err(Error::IntegrityFailed);
            }
        }
        if !validate(
            entry,
            identity,
            &pending.target,
            &run.writers,
            &run.activity,
        )? {
            tx.commit()?;
            if stamp(&c)? != before {
                run.progress.phase = ArchiveDomainBackfillPhase::Interrupted;
            }
            run.advance(false);
            return Ok(ArchiveDomainBackfillStep {
                progress: run.progress.clone(),
                receipt: None,
                auxiliary_receipt: None,
            });
        }
        if started.elapsed() > std::time::Duration::from_secs(5) {
            return Err(Error::InvalidInput);
        }
        let writes = pending
            .prepared
            .writes
            .iter()
            .map(OwnedOriginWrite::prepared)
            .collect::<Result<Vec<_>>>()?;
        let bytes = writes.iter().try_fold(0usize, |n, w| {
            n.checked_add(w.commit_bytes).ok_or(Error::InvalidInput)
        })?;
        if bytes > MAX_COMMIT_BYTES {
            return Err(Error::InvalidInput);
        }
        writes[0].check_batch_dependencies(&[&writes[1]])?;
        let applied = (|| {
            observer(observation::CommitBoundary::TransactionOpened)?;
            for write in &writes {
                if write.apply(&tx, &self.key, &mut observer)?.duplicate {
                    return Err(Error::IntegrityFailed);
                }
            }
            observer(observation::CommitBoundary::BeforeCommit)?;
            original_receipt(&tx, &self.key, identity, &pending.target)?
                .ok_or(Error::IntegrityFailed)
        })();
        drop(writes);
        let receipt = match applied {
            Ok(receipt) => receipt,
            Err(error) => {
                tx.rollback()?;
                let after = stamp(&c)?;
                // Confirmed rollback changes only this connection's change
                // counter. An external commit still invalidates the run.
                if after.0 == before.0 {
                    run.stamp = after
                } else {
                    run.progress.phase = ArchiveDomainBackfillPhase::Interrupted
                }
                return Err(error);
            }
        };
        let expected = stamp(&tx)?;
        if expected.0 != before.0 {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        // Only this exact known transaction may advance the stamp. Never bind
        // an unrelated post-commit mutation into the cached source authority.
        run.stamp = expected;
        if stamp(&c)? != expected {
            run.progress.phase = ArchiveDomainBackfillPhase::Interrupted;
        }
        observer(observation::CommitBoundary::Committed)?;
        run.advance(true);
        Ok(ArchiveDomainBackfillStep {
            progress: run.progress.clone(),
            auxiliary_receipt: None,
            receipt: Some(ArchiveDomainOriginBackfillReceipt {
                receipt: CommitResult {
                    duplicate: false,
                    ..receipt.receipt
                },
                ..receipt
            }),
        })
    }
}

#[path = "ordinary_archive_auxiliary_backfill_driver.rs"]
mod auxiliary_driver;
