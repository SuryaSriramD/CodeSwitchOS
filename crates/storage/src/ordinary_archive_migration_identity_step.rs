//! Same-invocation owned identity publication recipe. No serialized replay grant.
use super::*;

struct Commands {
    root: Uuid,
    checkpoint: Uuid,
    source: Uuid,
}
impl Commands {
    fn fresh() -> Self {
        Self {
            root: Uuid::new_v4(),
            checkpoint: Uuid::new_v4(),
            source: Uuid::new_v4(),
        }
    }
}

struct Recipe {
    key: String,
    before: u64,
    command: String,
    value: Value,
    events: Vec<NewEvent>,
    inventory: CommitInventory,
}
impl Recipe {
    fn prepared(&self, extra: usize) -> Result<commit_engine::PreparedCommit<'_>> {
        commit_engine::PreparedCommit::new(
            &self.key,
            self.before,
            &self.command,
            &self.value,
            &self.events,
            &[],
            &[],
            Some(&self.inventory),
            extra,
        )
    }
    fn authenticate(&self, c: &Connection, key: &[u8; 32]) -> Result<CommitResult> {
        let prepared = self.prepared(0)?;
        commit_engine::execution_receipts::authenticate_guarded_witness(c, key, &prepared)?;
        Ok(
            inventory::authenticated_command_projection_in(c, &self.key, &self.command)?
                .ok_or(Error::IntegrityFailed)?
                .result,
        )
    }
}

pub(super) struct PreparedStep {
    epoch: Uuid,
    progress: ArchiveIdentityMigrationProgress,
    claim: Box<PreparedHistoricalClaim>,
    request: Option<Recipe>,
    checkpoint: Recipe,
    source: Option<observations::PreparedObservation>,
}
impl PreparedStep {
    pub(super) fn progress(&self) -> &ArchiveIdentityMigrationProgress {
        &self.progress
    }
    pub(super) fn prepare(
        c: &Connection,
        key_material: &[u8; 32],
        owner: Option<&ArchiveIdentitySourceOwner>,
    ) -> Result<Option<Self>> {
        // Every publication UUID exists before the first possible write. The
        // prepared owner, not a cursor or returned status, retains these IDs.
        let commands = Commands::fresh();
        let freeze = if owner.is_some() {
            super::super::source_owner::guarded_metadata_freeze(c, key_material)?
        } else {
            guarded_freeze(c, key_material)?
        };
        let (revision, mut progress) = read_checkpoint(c, key_material, &freeze)?;
        if progress.identity_scan_complete {
            return Ok(None);
        }
        let new_source = progress.source.is_none();
        let opened;
        let proof = if let Some(owner) = owner {
            owner.validate(c, key_material, &freeze, &mut progress)?;
            owner.proof()
        } else {
            opened = next_source(c, key_material, &freeze, &mut progress)?;
            &opened
        };
        let index = progress.next_identity;
        let (source_identity, count) = if let Some(owner) = owner {
            owner.identity(index)?
        } else {
            let original = sources::json_in(c, key_material, proof)?;
            identity_at(&original, proof.receipt(), &progress.manifest_digest, index)?
        };
        if let Some(owner) = owner {
            if index + u64::from(source_identity.is_some()) == count {
                owner.validate_completion(c, key_material, &freeze)?;
            }
        }
        if index > count || (index == count && index != 0) {
            return Err(Error::IntegrityFailed);
        }
        let request = source_identity.map(|value| metadata(&progress, proof.receipt(), value));
        let command = commands.root;
        let mut claim: Option<Box<PreparedHistoricalClaim>> = None;
        if let Some(request) = &request {
            match request_claims::prepare_historical_claim(
                c,
                key_material,
                freeze.manifest.epoch,
                request,
                command,
            )? {
                HistoricalClaimPreparation::New(prepared) => {
                    progress.newly_reserved_identities = progress
                        .newly_reserved_identities
                        .checked_add(1)
                        .ok_or(Error::InvalidInput)?;
                    claim = Some(prepared);
                }
                HistoricalClaimPreparation::Existing(receipt) => {
                    if !receipt.duplicate {
                        return Err(Error::IntegrityFailed);
                    }
                    // Every duplicate still independently authenticates protected
                    // original provenance; a seed never upgrades retained input.
                    let original = metadata_in(
                        c,
                        key_material,
                        request.identity.project_id,
                        request.identity.request_id,
                    )?
                    .ok_or(Error::IntegrityFailed)?;
                    if matches!(original.provenance, RequestProvenance::Live)
                        || (matches!(request.provenance, RequestProvenance::FrozenJournal { .. })
                            && matches!(
                                original.provenance,
                                RequestProvenance::RetainedInput { .. }
                            ))
                    {
                        return Err(Error::IntegrityFailed);
                    }
                }
            }
            progress.visited_identities = progress
                .visited_identities
                .checked_add(1)
                .ok_or(Error::InvalidInput)?;
        }
        if index + u64::from(request.is_some()) == count {
            match proof.receipt().namespace {
                SourceNamespace::Journal => {
                    progress.journal_after_revision = proof.receipt().revision
                }
                SourceNamespace::OutboxStages => {
                    progress.outbox_after_revision = proof.receipt().revision
                }
            }
            progress.source = None;
            progress.next_identity = 0;
        } else {
            progress.next_identity += 1;
        }
        progress.identity_scan_complete = progress.source.is_none()
            && progress.journal_after_revision == freeze.manifest.journal.through_revision
            && progress.outbox_after_revision == freeze.manifest.outbox_stages.through_revision;
        let new_identity = claim.is_some();
        let claim = match claim {
            Some(claim) => claim,
            None => Box::new(request_claims::prepare_historical_checkpoint(
                c,
                key_material,
                freeze.manifest.epoch,
                command,
            )?),
        };
        let (_, previous_root, _) = request_claims::historical_root_state(c, key_material)?
            .ok_or(Error::IntegrityFailed)?;
        let mut checkpoint = Checkpoint {
            format: INDEXED_RECORD_FORMAT,
            progress: progress.clone(),
            root_revision: previous_root.checked_add(1).ok_or(Error::InvalidInput)?,
            root_command: command,
            body_anchor: None,
            mac: String::new(),
        };
        checkpoint.mac = hex::encode(
            checkpoint_mac(key_material, &checkpoint)?
                .finalize()
                .into_bytes(),
        );
        let events = vec![claim.root_event()?];
        let application = application();
        let checkpoint = Recipe {
            key: KEY.into(),
            before: revision,
            command: if new_identity {
                commands.checkpoint
            } else {
                command
            }
            .to_string(),
            value: serde_json::to_value(checkpoint)?,
            events: if new_identity { vec![] } else { events.clone() },
            inventory: CommitInventory {
                primary: application.clone(),
                command: application.clone(),
                companions: Default::default(),
                events: if new_identity {
                    vec![]
                } else {
                    vec![application.clone()]
                },
            },
        };
        let request = if new_identity {
            let record = request.as_ref().ok_or(Error::IntegrityFailed)?;
            Some(Recipe {
                key: record.identity.request_key(),
                before: 0,
                command: command.to_string(),
                value: serde_json::to_value(record)?,
                events,
                inventory: CommitInventory {
                    primary: record.attribution(),
                    command: record.attribution(),
                    companions: Default::default(),
                    events: vec![application],
                },
            })
        } else {
            None
        };
        let source = if new_source {
            Some(observations::PreparedObservation::new(
                c,
                key_material,
                &freeze,
                proof.receipt(),
                commands.source,
            )?)
        } else {
            None
        };
        let step = Self {
            epoch: freeze.manifest.epoch,
            progress,
            claim,
            request,
            checkpoint,
            source,
        };
        step.check_budget()?;
        Ok(Some(step))
    }
    fn check_budget(&self) -> Result<()> {
        let claim_bytes = self.claim.additional_commit_bytes()?;
        let checkpoint = self.checkpoint.prepared(claim_bytes)?;
        let request_bytes = self
            .request
            .as_ref()
            .map(|r| r.prepared(0).map(|p| p.commit_bytes))
            .transpose()?
            .unwrap_or(0);
        let source_bytes = self
            .source
            .as_ref()
            .map(|s| s.commit_bytes())
            .transpose()?
            .unwrap_or(0);
        if checkpoint
            .commit_bytes
            .checked_add(claim_bytes)
            .and_then(|n| n.checked_add(request_bytes))
            .and_then(|n| n.checked_add(source_bytes))
            .is_none_or(|n| n > MAX_COMMIT_BYTES)
        {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }
    pub(super) fn apply(
        &self,
        tx: &rusqlite::Transaction<'_>,
        key: &[u8; 32],
        observer: &mut impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<()> {
        self.check_budget()?;
        self.claim.validate(tx, key)?;
        if let Some(source) = &self.source {
            source.apply(tx, key, observer)?;
        }
        let checkpoint = self
            .checkpoint
            .prepared(self.claim.additional_commit_bytes()?)?;
        if let Some(request) = &self.request {
            let receipt = request.prepared(0)?.apply(tx, key, observer)?;
            if receipt.duplicate {
                return Err(Error::IntegrityFailed);
            }
            self.claim.publish(tx, &receipt)?;
            if checkpoint.apply(tx, key, observer)?.duplicate {
                return Err(Error::IntegrityFailed);
            }
        } else {
            let receipt = checkpoint.apply(tx, key, observer)?;
            if receipt.duplicate {
                return Err(Error::IntegrityFailed);
            }
            self.claim.publish(tx, &receipt)?;
        }
        Ok(())
    }
    /// Lost acknowledgement is exact read-only recovery of every original
    /// recipe, including SQL event schemas, Q and its complete private footprint.
    /// No source journal is reparsed, no current checkpoint substitutes an original.
    fn recover(&self, c: &Connection, key: &[u8; 32]) -> Result<()> {
        let checkpoint = self.checkpoint.authenticate(c, key)?;
        let root_result = if let Some(request) = &self.request {
            request.authenticate(c, key)?
        } else {
            checkpoint
        };
        if let Some(source) = &self.source {
            source.authenticate(c, key)?;
        }
        // The immutable root row is independently tied to the same exact event;
        // a later head may advance, but cannot replace this original root.
        let event = self.claim.root_event()?;
        let (command, sequence, payload): (String, u64, String) = c.query_row(
            "SELECT command_id,event_sequence,commit_json FROM request_claim_roots WHERE revision=?1",
            [self.root_revision()?], |r| Ok((text(r,0,256)?, r.get(1)?, text(r,2,1024*1024)?)))?;
        let root_command = self
            .request
            .as_ref()
            .unwrap_or(&self.checkpoint)
            .command
            .as_str();
        if root_result.first_sequence != Some(sequence)
            || root_result.last_sequence != Some(sequence)
            || command != root_command
            || serde_json::from_str::<Value>(&payload)? != event.payload
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(())
    }
    fn root_revision(&self) -> Result<u64> {
        let checkpoint: Checkpoint = serde_json::from_value(self.checkpoint.value.clone())?;
        if checkpoint.root_command.to_string()
            != self.request.as_ref().unwrap_or(&self.checkpoint).command
        {
            return Err(Error::IntegrityFailed);
        }
        Ok(checkpoint.root_revision)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveIdentityRunPhase {
    Partial,
    Interrupted,
    CompleteIdentityCoverage,
}
/// This is historical progress only, never body coverage or native readiness.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveIdentityRunStep {
    pub progress: ArchiveIdentityMigrationProgress,
    pub phase: ArchiveIdentityRunPhase,
    pub recovered: bool,
}
/// Native cached original. It is neither Clone nor serializable. An attempted
/// publication stays here until exact read recovery; no failed attempt remints
/// its UUIDs. Reopening authenticates existing frozen checkpoints afresh.
pub struct ArchiveIdentityMigrationRun {
    instance: Uuid,
    epoch: Uuid,
    manifest: String,
    stamp: (u64, u64),
    source: Option<ArchiveIdentitySourceOwner>,
    pending: Option<PreparedStep>,
    progress: ArchiveIdentityMigrationProgress,
    phase: ArchiveIdentityRunPhase,
}
impl ArchiveIdentityMigrationRun {
    pub fn epoch(&self) -> Uuid {
        self.epoch
    }
    pub fn manifest_digest(&self) -> &str {
        &self.manifest
    }
    pub fn progress(&self) -> &ArchiveIdentityMigrationProgress {
        &self.progress
    }
    pub fn phase(&self) -> ArchiveIdentityRunPhase {
        self.phase
    }
    fn view(&self, recovered: bool) -> ArchiveIdentityRunStep {
        ArchiveIdentityRunStep {
            progress: self.progress.clone(),
            phase: self.phase,
            recovered,
        }
    }
    fn finish(&mut self, progress: ArchiveIdentityMigrationProgress) {
        if progress.source.is_none() {
            self.source = None;
        }
        self.progress = progress;
        if self.phase != ArchiveIdentityRunPhase::Interrupted {
            self.phase = if self.progress.identity_scan_complete {
                ArchiveIdentityRunPhase::CompleteIdentityCoverage
            } else {
                ArchiveIdentityRunPhase::Partial
            };
        }
        self.pending = None;
    }
}
fn stamp(c: &Connection) -> Result<(u64, u64)> {
    Ok((
        c.query_row("PRAGMA data_version", [], |r| r.get(0))?,
        c.total_changes(),
    ))
}
fn root_original(c: &Connection, revision: u64, command: &str) -> Result<(u64, NewEvent)> {
    let (stored, sequence, payload): (String, u64, String) = c.query_row(
        "SELECT command_id,event_sequence,commit_json FROM request_claim_roots WHERE revision=?1",
        [revision],
        |r| Ok((text(r, 0, 256)?, r.get(1)?, text(r, 2, 4096)?)),
    )?;
    if stored != command {
        return Err(Error::IntegrityFailed);
    }
    Ok((
        sequence,
        NewEvent::new(
            "codeswitch-request-claims",
            "native.request_claim.root.v1",
            serde_json::from_str::<Value>(&payload)?,
        ),
    ))
}
fn protected_checkpoint(
    c: &Connection,
    key: &[u8; 32],
    freeze: &ArchiveMigrationFreeze,
) -> Result<()> {
    // Native resume refuses damaged protected originals, even when older
    // inventory/head readers can still describe the checkpoint metadata.
    let frozen = inventory::authenticated_latest_projection_in(c, super::super::STATE_KEY)?
        .ok_or(Error::IntegrityFailed)?;
    let (genesis_sequence, genesis) = root_original(c, 1, &frozen.command_id)?;
    if frozen.result.revision != 1
        || frozen.result.first_sequence != Some(genesis_sequence)
        || frozen.result.last_sequence != Some(genesis_sequence)
    {
        return Err(Error::IntegrityFailed);
    }
    let events = [genesis];
    let owner = application();
    let inventory = CommitInventory {
        primary: owner.clone(),
        command: owner.clone(),
        companions: Default::default(),
        events: vec![owner.clone()],
    };
    let guards = [
        ProjectionGuard {
            key: SourceNamespace::Journal.key().into(),
            expected_revision: freeze.manifest.journal.through_revision,
        },
        ProjectionGuard {
            key: SourceNamespace::OutboxStages.key().into(),
            expected_revision: freeze.manifest.outbox_stages.through_revision,
        },
    ];
    let prepared = commit_engine::PreparedCommit::new(
        super::super::STATE_KEY,
        0,
        &frozen.command_id,
        &frozen.projection,
        &events,
        &[],
        &guards,
        Some(&inventory),
        0,
    )?;
    commit_engine::execution_receipts::authenticate_guarded_witness(c, key, &prepared)?;
    let Some(proof) = inventory::authenticated_latest_projection_in(c, KEY)? else {
        return Ok(());
    };
    let checkpoint: Checkpoint = serde_json::from_value(proof.projection.clone())?;
    // A body-copy checkpoint belongs to the separate body producer, never an
    // identity producer to be reconstructed here.
    if checkpoint.body_anchor.is_some() {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    if let Some(source) = &checkpoint.progress.source {
        observations::authenticate_original(c, key, freeze, source)?;
    }
    let root_command = checkpoint.root_command.to_string();
    let (sequence, event) = root_original(c, checkpoint.root_revision, &root_command)?;
    let separate = root_command != proof.command_id;
    let checkpoint_recipe = Recipe {
        key: KEY.into(),
        before: proof
            .result
            .revision
            .checked_sub(1)
            .ok_or(Error::IntegrityFailed)?,
        command: proof.command_id,
        value: proof.projection,
        events: if separate {
            vec![]
        } else {
            vec![event.clone()]
        },
        inventory: CommitInventory {
            primary: owner.clone(),
            command: owner.clone(),
            companions: Default::default(),
            events: if separate {
                vec![]
            } else {
                vec![owner.clone()]
            },
        },
    };
    let checkpoint_result = checkpoint_recipe.authenticate(c, key)?;
    let result = if separate {
        let name: String = c.query_row(
            "SELECT projection_key FROM commands WHERE command_id=?1",
            [&root_command],
            |r| text(r, 0, 512),
        )?;
        let original = inventory::authenticated_command_projection_in(c, &name, &root_command)?
            .ok_or(Error::IntegrityFailed)?;
        let request: ProtectedRequestRecord = serde_json::from_value(original.projection.clone())?;
        request.validate()?;
        if name != request.identity.request_key()
            || original.result.revision != 1
            || matches!(request.provenance, RequestProvenance::Live)
        {
            return Err(Error::IntegrityFailed);
        }
        Recipe {
            key: name,
            before: 0,
            command: root_command,
            value: original.projection,
            events: vec![event],
            inventory: CommitInventory {
                primary: request.attribution(),
                command: request.attribution(),
                companions: Default::default(),
                events: vec![owner],
            },
        }
        .authenticate(c, key)?
    } else {
        checkpoint_result
    };
    if result.first_sequence != Some(sequence) || result.last_sequence != Some(sequence) {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}

impl Store {
    /// Opens only an existing frozen original. No source freeze, provider,
    /// archive body write, request vacancy or activation is created here.
    pub fn open_archive_identity_migration_run(
        &self,
        dispatch: &DispatchGuard<'_>,
    ) -> Result<ArchiveIdentityMigrationRun> {
        self.dispatch_gate.validate(dispatch)?;
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let before = stamp(&tx)?;
        let freeze = guarded_freeze(&tx, &self.key)?;
        let (_, progress) = read_checkpoint(&tx, &self.key, &freeze)?;
        protected_checkpoint(&tx, &self.key, &freeze)?;
        let source = source_owner::open_in(&tx, &self.key)?;
        tx.commit()?;
        if stamp(&c)? != before {
            return Err(Error::IntegrityFailed);
        }
        Ok(ArchiveIdentityMigrationRun {
            instance: self.archive_instance,
            epoch: freeze.manifest.epoch,
            manifest: freeze.manifest.digest()?,
            stamp: before,
            source,
            pending: None,
            phase: if progress.identity_scan_complete {
                ArchiveIdentityRunPhase::CompleteIdentityCoverage
            } else {
                ArchiveIdentityRunPhase::Partial
            },
            progress,
        })
    }
    pub fn step_archive_identity_migration_run(
        &self,
        dispatch: &DispatchGuard<'_>,
        run: &mut ArchiveIdentityMigrationRun,
    ) -> Result<ArchiveIdentityRunStep> {
        self.step_identity_run_observed(dispatch, run, |_| Ok(()))
    }
    fn step_identity_run_observed(
        &self,
        dispatch: &DispatchGuard<'_>,
        run: &mut ArchiveIdentityMigrationRun,
        mut observer: impl FnMut(observation::CommitBoundary) -> Result<()>,
    ) -> Result<ArchiveIdentityRunStep> {
        self.dispatch_gate.validate(dispatch)?;
        if run.instance != self.archive_instance {
            return Err(Error::InvalidInput);
        }
        let mut c = self.lock()?;
        // Exact receipt recovery precedes source/header/stamp checks. It cannot
        // reapply a missing/ambiguous publication or authorize another step.
        if let Some(pending) = &run.pending {
            let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let observed = stamp(&tx)?;
            if observed != run.stamp {
                run.phase = ArchiveIdentityRunPhase::Interrupted;
            }
            pending.recover(&tx, &self.key)?;
            let progress = pending.progress.clone();
            tx.commit()?;
            if stamp(&c)? != observed {
                run.phase = ArchiveIdentityRunPhase::Interrupted;
            }
            run.finish(progress);
            return Ok(run.view(true));
        }
        if run.phase == ArchiveIdentityRunPhase::Interrupted {
            return Err(Error::IntegrityFailed);
        }
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if stamp(&tx)? != run.stamp {
            run.phase = ArchiveIdentityRunPhase::Interrupted;
            return Err(Error::IntegrityFailed);
        }
        // Mark before fallible source/recipe work. Only the known own commit
        // below can restore Partial/Complete; unwind, rollback or commit error
        // leaves the exact original interrupted, with its pending recipe held.
        let prior = run.phase;
        run.phase = ArchiveIdentityRunPhase::Interrupted;
        observer(observation::CommitBoundary::TransactionOpened)?;
        let freeze = super::super::source_owner::guarded_metadata_freeze(&tx, &self.key)?;
        if freeze.manifest.epoch != run.epoch || freeze.manifest.digest()? != run.manifest {
            return Err(Error::IntegrityFailed);
        }
        let (_, current) = read_checkpoint(&tx, &self.key, &freeze)?;
        protected_checkpoint(&tx, &self.key, &freeze)?;
        if current != run.progress {
            return Err(Error::IntegrityFailed);
        }
        if current.identity_scan_complete {
            tx.commit()?;
            if stamp(&c)? != run.stamp {
                return Err(Error::IntegrityFailed);
            }
            run.phase = ArchiveIdentityRunPhase::CompleteIdentityCoverage;
            return Ok(run.view(false));
        }
        if run.source.is_none() {
            run.source = source_owner::open_in(&tx, &self.key)?;
        }
        let pending = PreparedStep::prepare(&tx, &self.key, run.source.as_ref())?
            .ok_or(Error::IntegrityFailed)?;
        if pending.epoch != run.epoch || pending.progress.manifest_digest != run.manifest {
            return Err(Error::IntegrityFailed);
        }
        // Install original IDs/recipes before the first SQL effect. The native
        // caller retains this run independently of the waiting IPC/adapter.
        run.pending = Some(pending);
        let pending = run.pending.as_ref().ok_or(Error::IntegrityFailed)?;
        pending.apply(&tx, &self.key, &mut observer)?;
        observer(observation::CommitBoundary::BeforeCommit)?;
        tx.commit()?;
        let after = stamp(&c)?;
        if after.0 != run.stamp.0 {
            return Err(Error::IntegrityFailed);
        }
        // Only this successful own transaction may advance total_changes.
        run.stamp = after;
        run.phase = prior;
        observer(observation::CommitBoundary::Committed)?;
        let progress = run
            .pending
            .as_ref()
            .ok_or(Error::IntegrityFailed)?
            .progress
            .clone();
        run.finish(progress);
        Ok(run.view(false))
    }
}

#[cfg(test)]
#[path = "ordinary_archive_migration_identity_step_tests.rs"]
mod tests;
