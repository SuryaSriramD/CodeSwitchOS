//! Exact replay of protected blocker-control page ownership. Immutable staged
//! intermediate pages are part of the actual historical producer transaction;
//! a final-root-only walk would omit them. This is content accounting only.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
const LIMIT: usize = 4096;
const PAGE_PREFIX: &str = "ordinary.archive.v1.blocker-page.";
const COMMAND_PREFIX: &str = "archive-blocker-page:";
const META: usize = 1024 * 1024;
fn raw(row: &rusqlite::Row<'_>, column: usize, limit: usize) -> rusqlite::Result<String> {
    let value = row.get_ref(column)?.as_str()?;
    if value.len() > limit {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(value.to_owned())
}
fn retained_keys(
    c: &Connection,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<BTreeSet<String>> {
    let mut result = BTreeSet::new();
    for (sql, command) in [
        ("SELECT projection_key FROM projections WHERE projection_key>=?1 AND projection_key<?2 UNION SELECT record_id FROM data_inventory_records WHERE record_kind='projection' AND record_id>=?1 AND record_id<?2 UNION SELECT projection_key FROM commands WHERE projection_key>=?1 AND projection_key<?2 ORDER BY 1 LIMIT ?3", false),
        ("SELECT command_id FROM commands WHERE command_id>=?1 AND command_id<?2 UNION SELECT record_id FROM data_inventory_records WHERE record_kind='command' AND record_id>=?1 AND record_id<?2 UNION SELECT command_id FROM data_inventory_commits WHERE command_id>=?1 AND command_id<?2 ORDER BY 1 LIMIT ?3", true),
    ] {
        let (prefix, upper) = if command { (COMMAND_PREFIX, "archive-blocker-page;") } else { (PAGE_PREFIX, "ordinary.archive.v1.blocker-page/") };
        let mut statement = c.prepare(sql)?;
        let mut rows = statement.query(params![prefix, upper, LIMIT as u64 + 1])?;
        while let Some(row) = rows.next()? {
            let value = raw(row, 0, 256)?; charge(value.len())?;
            let digest = value.strip_prefix(prefix).ok_or(Error::IntegrityFailed)?;
            if !hash(digest) { return Err(Error::IntegrityFailed); }
            result.insert(format!("{PAGE_PREFIX}{digest}"));
            if result.len() > LIMIT { return Err(Error::InvalidInput); }
        }
    }
    // A second original under an already-known page key must not disappear
    // through set deduplication. Only the fixed immutable page command exists
    // for this native family; malformed/foreign aliases remain evidence.
    let mut statement = c.prepare("SELECT projection_key,command_id FROM commands WHERE projection_key>=?1 AND projection_key<?2 ORDER BY projection_key,command_id LIMIT ?3")?;
    let mut rows = statement.query(params![
        PAGE_PREFIX,
        "ordinary.archive.v1.blocker-page/",
        LIMIT as u64 + 1
    ])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let name = raw(row, 0, 256)?;
        let command = raw(row, 1, 256)?;
        charge(name.len() + command.len())?;
        count += 1;
        if count > LIMIT {
            return Err(Error::InvalidInput);
        }
        let suffix = name
            .strip_prefix(PAGE_PREFIX)
            .ok_or(Error::IntegrityFailed)?;
        if !hash(suffix) || command != format!("{COMMAND_PREFIX}{suffix}") {
            return Err(Error::IntegrityFailed);
        }
    }
    Ok(result)
}
fn charge_parent(
    c: &Connection,
    revision: u64,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    let mut q = c.prepare("SELECT length(CAST(projection_json AS BLOB)) FROM commands INDEXED BY commands_projection_revision WHERE projection_key=?1 AND CAST(json_extract(result_json,'$.revision') AS INTEGER)=?2 LIMIT 2")?;
    let sizes = q
        .query_map(params![KEY, revision], |r| r.get::<_, usize>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if sizes.len() != 1 {
        return Err(Error::IntegrityFailed);
    }
    if sizes[0] > META {
        return Err(Error::InvalidInput);
    }
    charge(sizes[0])
}
fn authenticate_parent(
    c: &Connection,
    key: &[u8; 32],
    proof: &AuthenticatedCommandProjection,
    record: &BodyCheckpoint,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    let first = proof.result.first_sequence.ok_or(Error::IntegrityFailed)?;
    let last = proof.result.last_sequence.ok_or(Error::IntegrityFailed)?;
    let count = if record.binding_digest.is_some() {
        2
    } else {
        1
    };
    if last.checked_sub(first).and_then(|n| n.checked_add(1)) != Some(count) {
        return Err(Error::IntegrityFailed);
    }
    let mut events = Vec::new();
    let mut owners = Vec::new();
    for sequence in first..=last {
        let (project, kind, body, schema): (String, String, String, u32) = c.query_row(
            "SELECT project_id,kind,payload_json,schema_version FROM events WHERE sequence=?1",
            [sequence],
            |r| {
                Ok((
                    raw(r, 0, 256)?,
                    raw(r, 1, 256)?,
                    raw(r, 2, META)?,
                    r.get(3)?,
                ))
            },
        )?;
        charge(project.len() + kind.len() + body.len())?;
        if schema != 1 {
            return Err(Error::IntegrityFailed);
        }
        let owner = if sequence == last {
            if project != "codeswitch-request-claims" || kind != "native.request_claim.root.v1" {
                return Err(Error::IntegrityFailed);
            }
            application()
        } else {
            let expected = record.project_id.ok_or(Error::IntegrityFailed)?;
            if project != expected.to_string() || kind != "ordinary.archive.publication.v1" {
                return Err(Error::IntegrityFailed);
            }
            // Reconstruct the actual original inventory recipe, including
            // body edges on historical body publications. The protected P/Q
            // fingerprint below authenticates this exact attribution; current
            // body availability or a recreated mapping cannot substitute it.
            let owner = inventory::retained_attribution_in(
                c,
                InventoryRecordKind::Event,
                &sequence.to_string(),
            )?;
            if owner.ownership != InventoryOwnership::project(project.clone()) {
                return Err(Error::IntegrityFailed);
            }
            owner
        };
        events.push(NewEvent::new(project, kind, serde_json::from_str(&body)?));
        owners.push(owner);
    }
    let inventory = CommitInventory {
        primary: application(),
        command: application(),
        companions: Default::default(),
        events: owners,
    };
    let command = record.publication_id.to_string();
    let prepared = commit_engine::PreparedCommit::new(
        KEY,
        proof
            .result
            .revision
            .checked_sub(1)
            .ok_or(Error::IntegrityFailed)?,
        &command,
        &proof.projection,
        &events,
        &[],
        &[],
        Some(&inventory),
        0,
    )?;
    commit_engine::execution_receipts::authenticate_guarded_witness_charged(
        c, key, &prepared, charge,
    )
}
fn authenticated_page_value(
    c: &Connection,
    key: &[u8; 32],
    name: &str,
    command: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<Value> {
    // Charge both actual current and original body before the metadata reader
    // allocates either. Every repeated tree access enters this reader again.
    for (sql, selector) in [
        (
            "SELECT length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",
            name,
        ),
        (
            "SELECT length(CAST(projection_json AS BLOB)) FROM commands WHERE command_id=?1",
            command,
        ),
    ] {
        let length: usize = c.query_row(sql, [selector], |r| r.get(0))?;
        if length > 128 * 1024 {
            return Err(Error::InvalidInput);
        }
        charge(length)?;
    }
    commit_engine::execution_receipts::charge_inventoried_fixed(c, name, command, charge)?;
    let current =
        inventory::authenticated_latest_projection_in(c, name)?.ok_or(Error::IntegrityFailed)?;
    if current.command_id != command
        || current.result.revision != 1
        || current.ownership != application().ownership
    {
        return Err(Error::IntegrityFailed);
    }
    let inventory = CommitInventory {
        primary: application(),
        command: application(),
        companions: Default::default(),
        events: vec![],
    };
    let prepared = commit_engine::PreparedCommit::new(
        name,
        0,
        command,
        &current.projection,
        &[],
        &[],
        &[],
        Some(&inventory),
        0,
    )?;
    commit_engine::execution_receipts::authenticate_guarded_witness_charged(
        c, key, &prepared, charge,
    )?;
    Ok(current.projection)
}
fn authenticate_page(
    c: &Connection,
    key: &[u8; 32],
    page: &publication::historical::HistoricalMetadata,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    if authenticated_page_value(c, key, &page.key, &page.command, charge)? != page.value {
        return Err(Error::IntegrityFailed);
    }
    Ok(())
}

fn same(a: &Accounting, b: &Accounting) -> Result<bool> {
    Ok(serde_json::to_value(a)? == serde_json::to_value(b)?)
}

pub(in crate::ordinary_archive) fn capture_blocker_controls(
    c: &Connection,
    key: &[u8; 32],
    freeze: &ArchiveMigrationFreeze,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<(BTreeSet<String>, String)> {
    let budget = std::cell::RefCell::new(charge);
    let mut charge = |n| (budget.borrow_mut())(n);
    let retained = retained_keys(c, &mut charge)?;
    let protected =
        commit_engine::execution_receipts::retained_archive_blocker_pages(c, key, &mut charge)?;
    let (through, _, _, _) = current(c, key, freeze)?;
    if through > LIMIT as u64 {
        return Err(Error::InvalidInput);
    }
    let manifest = freeze.manifest.digest()?;
    let mut digest = Sha256::new();
    digest.update(b"CodeSwitchOS/ordinary-archive/blocker-control-census/v1\0");
    digest.update(manifest.as_bytes());
    let mut known = BTreeMap::<String, String>::new();
    let mut previous: Option<(u64, BodyCheckpoint)> = None;
    for revision in 1..=through {
        charge_parent(c, revision, &mut charge)?;
        let (proof, record) = original_at(c, key, revision)?;
        if record.progress.manifest_digest != manifest {
            return Err(Error::IntegrityFailed);
        }
        // Every original source/control step is authenticated, including the
        // source publication later referenced by accounting. Historical schema
        // membership alone never supplies the post-anchor P/Q witness.
        authenticate_parent(c, key, &proof, &record, &mut charge)?;
        let bytes =
            serde_json::to_vec(&(&record.publication_id, &proof.projection, &proof.result))?;
        charge(bytes.len())?;
        digest.update(bytes);
        if let Some(accounting) = &record.accounting {
            let (prior_revision, prior) = previous.as_ref().ok_or(Error::IntegrityFailed)?;
            if *prior_revision + 1 != revision || prior.progress != record.progress {
                return Err(Error::IntegrityFailed);
            }
            let reader = |name: &str, command: &str| {
                authenticated_page_value(c, key, name, command, &mut |n| (budget.borrow_mut())(n))
            };
            let mut pages = Pages::with_reader(c, freeze.manifest.epoch, &manifest, &reader);
            let mut expected = if let Some(prior) = &prior.accounting {
                prior.clone()
            } else {
                let validation = prior
                    .validation
                    .as_ref()
                    .filter(|v| v.sources_complete)
                    .ok_or(Error::IntegrityFailed)?;
                Accounting {
                    format: 1,
                    progress: ArchiveBlockerAccountingProgress {
                        manifest_digest: manifest.clone(),
                        through_publication_revision: *prior_revision,
                        through_publication_command: prior.publication_id,
                        after_publication_revision: 0,
                        accounted_quarantines: 0,
                        expected_quarantines: prior.progress.quarantined_items,
                        complete: false,
                    },
                    source_coverage_digest: validation.body_coverage_digest.clone(),
                    ledger: None,
                    scopes: None,
                }
            };
            if record.activation.is_some() {
                if prior.accounting.is_none() || !expected.progress.complete {
                    return Err(Error::IntegrityFailed);
                }
                // Activation retains the exact existing control roots; it adds
                // no page and never supplies replacement ownership decisions.
            } else if let Some(resolution) = &record.resolution {
                if !expected.progress.complete || prior.accounting.is_none() {
                    return Err(Error::IntegrityFailed);
                }
                let mut value = ledger(c, key, &pages, &expected, resolution.original_quarantine)?;
                if value
                    .latest_resolution
                    .as_ref()
                    .is_none_or(|v| !v.outcome.resolved())
                {
                    for scope in value.scope.keys() {
                        let old = count(&pages, &expected.scopes, &scope)?;
                        expected.scopes = pages.set(
                            &expected.scopes,
                            TreeKind::Scopes,
                            scope,
                            EntryValue::Count(old.checked_sub(1).ok_or(Error::IntegrityFailed)?),
                        )?;
                    }
                }
                value.scope = outcome_scope(
                    &resolution.state.outcome,
                    resolution.project_id,
                    resolution.conversation_id,
                );
                value.latest_resolution = Some(resolution.state.clone());
                if !resolution.state.outcome.resolved() {
                    for scope in value.scope.keys() {
                        let old = count(&pages, &expected.scopes, &scope)?;
                        expected.scopes = pages.set(
                            &expected.scopes,
                            TreeKind::Scopes,
                            scope,
                            EntryValue::Count(old.checked_add(1).ok_or(Error::IntegrityFailed)?),
                        )?;
                    }
                }
                expected.ledger = pages.set(
                    &expected.ledger,
                    TreeKind::Quarantines,
                    value.original_publication.to_string(),
                    EntryValue::Quarantine(value),
                )?;
            } else {
                if expected.progress.complete {
                    return Err(Error::IntegrityFailed);
                }
                let next = expected
                    .progress
                    .after_publication_revision
                    .checked_add(1)
                    .ok_or(Error::IntegrityFailed)?;
                charge_parent(c, next, &mut charge)?;
                let (original_proof, original) = original_at(c, key, next)?;
                if original.accounting.is_some() || original.progress.manifest_digest != manifest {
                    return Err(Error::IntegrityFailed);
                }
                if let Some(reason) = original.quarantine {
                    let source = original.source.as_ref().ok_or(Error::IntegrityFailed)?;
                    charge(
                        usize::try_from(source.serialized_bytes)
                            .map_err(|_| Error::InvalidInput)?,
                    )?;
                    let item =
                        items::open_for_accounting(c, key, freeze, source, original.item_ordinal)?;
                    if item.source() != source || item_digest(&item)? != original.item_digest {
                        return Err(Error::IntegrityFailed);
                    }
                    let value = ArchiveQuarantineAccountingRecord {
                        original_publication: original.publication_id,
                        original_revision: original_proof.result.revision,
                        source_digest: source_digest(source)?,
                        item_digest: original.item_digest,
                        reason,
                        scope: scope(&item, reason),
                        latest_resolution: None,
                    };
                    let id = value.original_publication.to_string();
                    if pages
                        .get(&expected.ledger, TreeKind::Quarantines, &id)?
                        .is_some()
                    {
                        return Err(Error::IntegrityFailed);
                    }
                    for scope in value.scope.keys() {
                        let old = count(&pages, &expected.scopes, &scope)?;
                        expected.scopes = pages.set(
                            &expected.scopes,
                            TreeKind::Scopes,
                            scope,
                            EntryValue::Count(old.checked_add(1).ok_or(Error::IntegrityFailed)?),
                        )?;
                    }
                    expected.ledger = pages.set(
                        &expected.ledger,
                        TreeKind::Quarantines,
                        id,
                        EntryValue::Quarantine(value),
                    )?;
                    expected.progress.accounted_quarantines = expected
                        .progress
                        .accounted_quarantines
                        .checked_add(1)
                        .ok_or(Error::IntegrityFailed)?;
                }
                expected.progress.after_publication_revision = next;
                expected.progress.complete = next == expected.progress.through_publication_revision;
            }
            if !same(&expected, accounting)? {
                return Err(Error::IntegrityFailed);
            }
            // pages.records includes every staged intermediate, including a
            // reused prior hash. Only these exact source-owned outputs qualify.
            for page in pages.records()? {
                let bytes = serde_json::to_vec(&page.value)?;
                charge(bytes.len())?;
                let body_digest = hex::encode(Sha256::digest(&bytes));
                if let Some(prior) = known.get(&page.key) {
                    if *prior != body_digest {
                        return Err(Error::IntegrityFailed);
                    }
                } else {
                    authenticate_page(c, key, &page, &mut charge)?;
                    if known.len() >= LIMIT {
                        return Err(Error::InvalidInput);
                    }
                    digest.update(page.key.as_bytes());
                    digest.update(&bytes);
                    known.insert(page.key, body_digest);
                }
            }
        } else if previous
            .as_ref()
            .is_some_and(|(_, p)| p.accounting.is_some())
        {
            return Err(Error::IntegrityFailed);
        }
        previous = Some((revision, record));
        charge(0)?;
    }
    let keys: BTreeSet<_> = known.into_keys().collect();
    if retained != keys || protected != keys {
        return Err(Error::IntegrityFailed);
    }
    Ok((keys, hex::encode(digest.finalize())))
}

#[cfg(test)]
#[path = "ordinary_archive_blocker_control_budget_tests.rs"]
mod budget_tests;
