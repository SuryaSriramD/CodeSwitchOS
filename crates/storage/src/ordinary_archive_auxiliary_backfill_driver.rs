//! One auxiliary step in the original frozen-stamp driver. No census rebuild,
//! journal reparse, separate progress ledger or live command allocation.
use super::*;
impl Store {
    pub(super) fn step_auxiliary_backfill_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        blobs: &BlobStore,
        run: &mut ArchiveDomainBackfillRun,
        validate: impl FnOnce(&accounting::ArchiveDomainAccountingRecord) -> Result<bool>,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveDomainBackfillStep> {
        let started = std::time::Instant::now();
        self.dispatch_gate.validate(dispatch)?;
        blobs.validate_application_key(&self.key)?;
        run.census.authenticate(self)?;
        if run.pending.is_some() {
            return Err(Error::IntegrityFailed);
        }
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before = stamp(&tx)?;
        // An exact committed attempt remains readable before any private source
        // access. Drift interrupts future work, never erases this old receipt.
        if let Some((index, pending)) = &run.pending_auxiliary {
            if run.selected.get(run.progress.visited_records) != Some(index) {
                return Err(Error::IntegrityFailed);
            }
            if let Some(receipt) = pending.recover_original(&tx, &self.key)? {
                tx.commit()?;
                if before != run.stamp || stamp(&c)? != before {
                    run.progress.phase = ArchiveDomainBackfillPhase::Interrupted;
                }
                run.advance(true);
                return Ok(ArchiveDomainBackfillStep {
                    progress: run.progress.clone(),
                    receipt: None,
                    auxiliary_receipt: Some(receipt),
                });
            }
        }
        if run.progress.phase == ArchiveDomainBackfillPhase::Interrupted || before != run.stamp {
            run.progress.phase = ArchiveDomainBackfillPhase::Interrupted;
            return Err(Error::IntegrityFailed);
        }
        let index = *run
            .selected
            .get(run.progress.visited_records)
            .ok_or(Error::IntegrityFailed)?;
        let entry = run
            .census
            .records()
            .get(index)
            .ok_or(Error::IntegrityFailed)?;
        if !matches!(
            entry.record().kind,
            ArchiveDomainKind::Handoff | ArchiveDomainKind::FailoverPolicy
        ) {
            return Err(Error::IntegrityFailed);
        }
        if entry.has_origin() {
            let receipt = auxiliary::retained_receipt(&tx, &self.key, &run.census, entry)?
                .ok_or(Error::IntegrityFailed)?;
            tx.commit()?;
            if stamp(&c)? != before {
                run.progress.phase = ArchiveDomainBackfillPhase::Interrupted;
            }
            run.advance(true);
            return Ok(ArchiveDomainBackfillStep {
                progress: run.progress.clone(),
                receipt: None,
                auxiliary_receipt: Some(receipt),
            });
        }
        if run.pending_auxiliary.is_none() {
            let prepared = auxiliary::prepare_retained(&tx, &self.key, &run.census, entry)?;
            run.pending_auxiliary = Some((index, prepared));
        }
        let (pending_index, pending) = run
            .pending_auxiliary
            .as_ref()
            .ok_or(Error::IntegrityFailed)?;
        if *pending_index != index {
            return Err(Error::IntegrityFailed);
        }
        inventory::validate_direct_chat_writer_keys_in(&tx, &self.key, &run.writers)?;
        inventory::validate_anchored_projection_in(&tx, &self.key, &run.activity)?;
        request_claims::active_lifecycle(&tx, &pending.lifecycle)?;
        for version in entry.versions() {
            if started.elapsed() > std::time::Duration::from_secs(5) {
                return Err(Error::InvalidInput);
            }
            if blobs.get(&version.record().body)? != version.canonical_body() {
                return Err(Error::IntegrityFailed);
            }
        }
        if !validate(entry)? {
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
            .writes
            .iter()
            .map(OwnedOriginWrite::prepared)
            .collect::<Result<Vec<_>>>()?;
        let bytes = writes.iter().try_fold(0usize, |sum, w| {
            sum.checked_add(w.commit_bytes).ok_or(Error::InvalidInput)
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
            pending
                .recover_original(&tx, &self.key)?
                .ok_or(Error::IntegrityFailed)
        })();
        drop(writes);
        let mut receipt = match applied {
            Ok(receipt) => receipt,
            Err(error) => {
                tx.rollback()?;
                let after = stamp(&c)?;
                if after.0 == before.0 {
                    run.stamp = after;
                } else {
                    run.progress.phase = ArchiveDomainBackfillPhase::Interrupted;
                }
                return Err(error);
            }
        };
        let expected = stamp(&tx)?;
        if expected.0 != before.0 {
            return Err(Error::IntegrityFailed);
        }
        tx.commit()?;
        run.stamp = expected;
        if stamp(&c)? != expected {
            run.progress.phase = ArchiveDomainBackfillPhase::Interrupted;
        }
        observer(observation::CommitBoundary::Committed)?;
        run.advance(true);
        receipt.receipt.duplicate = false;
        Ok(ArchiveDomainBackfillStep {
            progress: run.progress.clone(),
            receipt: None,
            auxiliary_receipt: Some(receipt),
        })
    }
}
