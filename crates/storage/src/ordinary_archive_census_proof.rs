//! Fixed-row proof reads for the source lane, not a global census proof.
use super::*;
use std::time::Instant;
const META: usize = 1024 * 1024;
pub(super) struct Budget {
    began: Instant,
    bytes: usize,
    failed: bool,
}
impl Budget {
    pub fn new() -> Self {
        Self {
            began: Instant::now(),
            bytes: 0,
            failed: false,
        }
    }
    pub fn add(&mut self, bytes: usize) -> Result<()> {
        self.bytes = match self.bytes.checked_add(bytes) {
            Some(value) => value,
            None => {
                self.failed = true;
                return Err(Error::InvalidInput);
            }
        };
        self.failed |= self.bytes > 32 * 1024 * 1024
            || self.began.elapsed() > std::time::Duration::from_secs(5);
        if self.failed {
            Err(Error::InvalidInput)
        } else {
            Ok(())
        }
    }
    // Leave most of the unchanged 32 MiB / five-second limit for the next
    // proof and native publication. This only chooses a smaller page; it never
    // clears a failed budget or catches a failed read as successful coverage.
    pub(super) fn allow_batch_read(&self) -> bool {
        !self.failed
            && self.bytes < 8 * 1024 * 1024
            && self.began.elapsed() < std::time::Duration::from_secs(1)
    }
    #[cfg(test)]
    pub(super) fn spent(&self) -> usize {
        self.bytes
    }
    pub fn serialized(&mut self, value: &impl Serialize) -> Result<usize> {
        struct Count<'a>(&'a mut Budget, usize);
        impl std::io::Write for Count<'_> {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0
                    .add(bytes.len())
                    .map_err(|_| std::io::Error::other("census budget"))?;
                self.1 += bytes.len();
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut count = Count(self, 0);
        let result = serde_json::to_writer(&mut count, value);
        let bytes = count.1;
        self.add(0)?;
        result?;
        Ok(bytes)
    }
}
pub(super) fn stamp(c: &Connection) -> Result<(u64, u64)> {
    Ok((
        c.query_row("PRAGMA data_version", [], |r| r.get(0))?,
        c.total_changes(),
    ))
}
/// Precharge each fixed latest reader separately. An orphan visible head is
/// still bounded before the existing reader refuses it; missing command data
/// never skips that allocation's charge.
fn latest_bytes(c: &Connection, name: &str, b: &mut Budget) -> Result<()> {
    b.add(512)?;
    let command: Option<String> = c.query_row(
        "SELECT command_id FROM commands INDEXED BY commands_projection_revision WHERE projection_key=?1 ORDER BY CAST(json_extract(result_json,'$.revision') AS INTEGER) DESC LIMIT 1", [name], |r| text(r,0,256)) .optional()?;
    if let Some(command) = command {
        commit_engine::execution_receipts::charge_inventoried_fixed(c, name, &command, &mut |n| {
            b.add(n)
        })?;
    } else {
        let bytes: Option<usize> = c
            .query_row(
                "SELECT length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",
                [name],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(bytes) = bytes {
            if bytes > META {
                return Err(Error::InvalidInput);
            }
            b.add(bytes)?;
        }
    }
    b.add(0)
}

/// Each existing root reader accesses the current root's exact original plus
/// bounded root/head/event/previous-root metadata. Preflight before entering
/// it, including the original even when its primary has subsequently advanced.
fn root_bytes(c: &Connection, b: &mut Budget) -> Result<()> {
    b.add(512)?; // bounded command + primary selectors below
    let command: Option<String> = c
        .query_row(
            "SELECT command_id FROM request_claim_roots ORDER BY revision DESC LIMIT 1",
            [],
            |r| text(r, 0, 256),
        )
        .optional()?;
    let head_bytes: Option<usize> = c
        .query_row(
            "SELECT length(CAST(commit_digest AS BLOB)) FROM request_claim_head WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    if head_bytes.is_some_and(|bytes| bytes > 64) {
        return Err(Error::InvalidInput);
    }
    // request_claims::current_root reads at most three ROOT_BYTES=4096 JSON
    // values, one 256-byte project and fixed digest/scalar fields per call.
    b.add(3 * 4096 + 256 + 64 + 128)?;
    if let Some(command) = command {
        let primary: String = c
            .query_row(
                "SELECT projection_key FROM commands WHERE command_id=?1",
                [&command],
                |r| text(r, 0, 256),
            )
            .optional()?
            .ok_or(Error::IntegrityFailed)?;
        commit_engine::execution_receipts::original_companion::charge_original(
            c,
            &primary,
            &command,
            &mut |n| b.add(n),
        )?;
    }
    b.add(0)
}
pub(super) fn root_state(
    c: &Connection,
    key: &[u8; 32],
    b: &mut Budget,
) -> Result<Option<(Uuid, u64, String)>> {
    root_bytes(c, b)?;
    let result = request_claims::historical_root_state(c, key)?;
    if let Some((_, revision, command)) = &result {
        b.add(256)?;
        let primary: String = c
            .query_row(
                "SELECT projection_key FROM commands WHERE command_id=?1",
                [command],
                |r| text(r, 0, 256),
            )
            .optional()?
            .ok_or(Error::IntegrityFailed)?;
        commit_engine::execution_receipts::original_companion::charge_original(
            c,
            &primary,
            command,
            &mut |n| b.add(n),
        )?;
        let original = inventory::authenticated_command_projection_in(c, &primary, command)?
            .ok_or(Error::IntegrityFailed)?;
        // The request-root revision differs from its primary's revision. Root
        // authentication above binds the exact event; P/Q below authenticates
        // that actual original primary/events/schema/private footprint.
        if *revision == 0 {
            return Err(Error::IntegrityFailed);
        }
        commit_engine::execution_receipts::original_companion::authenticate_primary(
            c,
            key,
            &primary,
            command,
            &Projection {
                revision: original.result.revision,
                value: original.projection,
            },
            &mut |n| b.add(n),
        )?;
    }
    b.add(0)?;
    Ok(result)
}
fn activation_bytes(c: &Connection, b: &mut Budget) -> Result<()> {
    latest_bytes(c, publication::ACTIVATION_KEY, b)?;
    latest_bytes(c, bodies::KEY, b)
}

/// Every invocation charges all selected current/original/inventory bytes
/// before those readers allocate. No proof or charge is cached between steps.
pub(super) fn head(
    c: &Connection,
    key: &[u8; 32],
    name: &str,
    b: &mut Budget,
) -> Result<Option<AuthenticatedLatestProjection>> {
    latest_bytes(c, name, b)?;
    let Some(p) = inventory::authenticated_latest_projection_in(c, name)? else {
        return Ok(None);
    };
    if p.ownership != application().ownership {
        return Err(Error::IntegrityFailed);
    }
    b.serialized(&p.projection)?;
    commit_engine::execution_receipts::original_companion::authenticate_primary(
        c,
        key,
        name,
        &p.command_id,
        &Projection {
            revision: p.result.revision,
            value: p.projection.clone(),
        },
        &mut |n| b.add(n),
    )?;
    b.add(0)?;
    Ok(Some(p))
}
#[derive(Serialize)]
struct Selected<'a> {
    key: &'a str,
    command: Option<&'a str>,
    revision: u64,
    value: Option<&'a Value>,
}
/// Original freeze, completed identity checkpoint, optional body checkpoint,
/// and exact protected request root are the immutable boundary for this run.
/// These checks do not claim that every global inventory row was visited.
pub(super) fn boundary(
    c: &Connection,
    key: &[u8; 32],
    project: Uuid,
    run: Uuid,
    b: &mut Budget,
) -> Result<pages::Manifest> {
    let names = [STATE_KEY, identities::KEY, bodies::KEY];
    let mut proofs = Vec::with_capacity(3);
    for name in names {
        proofs.push(head(c, key, name, b)?);
    }
    // Each nested metadata API repeats selected originals. Charge every API
    // invocation explicitly in this same snapshot, not one shared allowance.
    latest_bytes(c, STATE_KEY, b)?;
    latest_bytes(c, STATE_KEY, b)?; // metadata-only attribution reauthentication
    root_bytes(c, b)?; // migration::read -> historical_root_epoch
    b.add(2 * 4096)?; // bounded latest legacy selectors + receipt headers
    activation_bytes(c, b)?; // guarded_metadata_freeze -> activation
    let freeze = source_owner::guarded_metadata_freeze(c, key)?;
    activation_bytes(c, b)?; // migration_root_state -> activation
    root_bytes(c, b)?; // migration_root_state -> historical_root_state
    latest_bytes(c, identities::KEY, b)?;
    latest_bytes(c, identities::KEY, b)?; // metadata-only attribution
    let (_, progress) = identities::read_checkpoint(c, key, &freeze)?;
    if !progress.identity_scan_complete {
        return Err(Error::RequestClaimArchiveUnavailable);
    }
    let (epoch, root_revision, root_command) =
        root_state(c, key, b)?.ok_or(Error::IntegrityFailed)?;
    if epoch != freeze.manifest.epoch {
        return Err(Error::IntegrityFailed);
    }
    let selected = names
        .into_iter()
        .zip(&proofs)
        .map(|(name, p)| Selected {
            key: name,
            command: p.as_ref().map(|p| p.command_id.as_str()),
            revision: p.as_ref().map_or(0, |p| p.result.revision),
            value: p.as_ref().map(|p| &p.projection),
        })
        .collect::<Vec<_>>();
    b.serialized(&selected)?;
    let manifest = pages::Manifest {
        epoch,
        run,
        project,
        freeze,
        root_revision,
        root_command,
        source_count: progress.observed_sources,
        source_chain: progress.observed_source_chain,
        source_guards: names
            .into_iter()
            .zip(&proofs)
            .map(|(name, p)| ProjectionGuard {
                key: name.into(),
                expected_revision: p.as_ref().map_or(0, |p| p.result.revision),
            })
            .collect(),
        boundary_digest: pages::digest(&selected)?,
    };
    manifest.validate()?;
    b.add(0)?;
    Ok(manifest)
}
pub(super) fn source(
    c: &Connection,
    key: &[u8; 32],
    m: &pages::Manifest,
    namespace: SourceNamespace,
    revision: u64,
    b: &mut Budget,
) -> Result<ArchiveSourceReceipt> {
    let label = match namespace {
        SourceNamespace::Journal => "journal",
        SourceNamespace::OutboxStages => "outbox",
    };
    let name = format!("{NAMESPACE}migration-source.{}.{label}.{revision}", m.epoch);
    let p = head(c, key, &name, b)?.ok_or(Error::IntegrityFailed)?;
    if p.result.revision != 1 {
        return Err(Error::IntegrityFailed);
    }
    commit_engine::execution_receipts::charge_inventoried_fixed(
        c,
        &name,
        &p.command_id,
        &mut |n| b.add(n),
    )?;
    let source = observations::read(c, key, &m.freeze, namespace, revision)?
        .ok_or(Error::IntegrityFailed)?;
    b.add(4096)?;
    sources::receipt_metadata_in(c, &source)?;
    if source.namespace == SourceNamespace::OutboxStages {
        // The sealed observation does not replace this source's own original
        // inventory proof. Legacy journal inputs deliberately have a different
        // ObservedLegacyReceipt contract and cannot enter this branch.
        commit_engine::execution_receipts::original_companion::charge_original(
            c,
            source.namespace.key(),
            &source.command_id,
            &mut |n| b.add(n),
        )?;
        let original = inventory::authenticated_command_projection_in(
            c,
            source.namespace.key(),
            &source.command_id,
        )?
        .ok_or(Error::IntegrityFailed)?;
        if original.result.revision != source.revision
            || original.ownership != application().ownership
        {
            return Err(Error::IntegrityFailed);
        }
    }
    b.add(0)?;
    Ok(source)
}
pub(super) fn record(
    c: &Connection,
    key: &[u8; 32],
    name: &str,
    command: &str,
    b: &mut Budget,
) -> Result<pages::Recipe> {
    commit_engine::execution_receipts::original_companion::charge_original(
        c,
        name,
        command,
        &mut |n| b.add(n),
    )?;
    let p = inventory::authenticated_command_projection_bounded_in(c, name, command, META)?
        .ok_or(Error::IntegrityFailed)?;
    let r: pages::Record = serde_json::from_value(p.projection)?;
    if r.command() != command || r.manifest.key() != name || r.revision != p.result.revision {
        return Err(Error::IntegrityFailed);
    }
    let recipe = pages::Recipe::new(r)?;
    recipe.authenticate(c, key, &mut |n| b.add(n))?;
    Ok(recipe)
}
