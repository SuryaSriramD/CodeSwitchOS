//! One configuration original's finite historical guard search. No recipe,
//! prepared write or proof escapes this invocation or its actual transaction.
use super::*;

pub(super) fn matches_original(
    _tx: &rusqlite::Transaction<'_>,
    experiment: Uuid,
    projection: &Projection,
    original: &OriginalRow,
    receipt: &Receipt,
    inventoried: bool,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    let value = &projection.value;
    let revision = projection.revision;
    let source_revision = value
        .pointer("/preparationSource/revision")
        .and_then(Value::as_u64)
        .filter(|n| (1..=8).contains(n))
        .ok_or(Error::IntegrityFailed)?;
    if experiment.is_nil() || !(1..=4).contains(&revision) {
        return Err(Error::InvalidInput);
    }
    let per_variant = original
        .projection_json
        .len()
        .checked_mul(4)
        .ok_or(Error::InvalidInput)?;
    // Keep the original first/per-variant charges. Account before allocating
    // extra retained canonical prefix/metadata and candidate byte scratch.
    charge(per_variant)?;
    // Separate bounded components stay below the existing one-row limit;
    // they still accumulate in the same byte budget before any allocation.
    charge(per_variant)?;
    charge(per_variant)?;
    charge(32 * 1024)?;
    let name = format!("qualification.experiment.configuration.v1.{experiment}");
    let command = format!("experiment-configuration:{experiment}:{revision}");
    let domain = format!("application:qualification-experiment-configuration:{experiment}");
    let workspace_key = format!("qualification.experiment.workspace.v1.{experiment}");
    let events = [NewEvent::new(
        domain,
        "experimentConfigurationObserved",
        value.clone(),
    )];
    let expected = configuration_inventory(
        experiment,
        exact_uuid(value.pointer("/identity/workspaceId"))?,
        exact_uuid(value.pointer("/identity/volumeId"))?,
    );
    let guards = |workspace_revision| {
        [
            ProjectionGuard {
                key: EXECUTION.into(),
                expected_revision: receipt.before.revision,
            },
            ProjectionGuard {
                key: workspace_key.clone(),
                expected_revision: workspace_revision,
            },
        ]
    };
    let first_guards = guards(source_revision);
    // Run every ordinary preparation predicate once, in its existing order.
    // The fixed identities, payload/event, inventory, raw projection bindings
    // and continuity quote are invariant; only one bounded guard digit varies.
    let first = PreparedCommit::new(
        &name,
        revision - 1,
        &command,
        value,
        &events,
        &[],
        &first_guards,
        inventoried.then_some(&expected),
        0,
    )?;
    if first.guards.as_slice() != first_guards.as_slice() {
        return Err(Error::IntegrityFailed);
    }
    #[cfg(test)]
    counts::add(0);

    // Serialize complete canonical components into a fixed array prefix. Do
    // not search/replace bytes in caller values or normalize raw bindings.
    let prefix_value = canonical_value(&serde_json::to_value((
        "guardedCommitV1",
        &name,
        revision - 1,
        value,
        &events,
    ))?);
    let mut prefix = Zeroizing::new(serde_json::to_vec(&prefix_value)?);
    if prefix.pop() != Some(b']') {
        return Err(Error::IntegrityFailed);
    }
    prefix.push(b',');
    let owned_constants = if inventoried {
        Some((
            canonical_value(&serde_json::to_value(&expected)?),
            canonical_value(&serde_json::to_value(
                first
                    .projection_bindings
                    .as_ref()
                    .ok_or(Error::IntegrityFailed)?,
            )?),
        ))
    } else {
        None
    };
    let mut continuity_bytes = None;
    let mut matches = 0usize;
    for workspace_revision in source_revision..=8 {
        if workspace_revision != source_revision {
            charge(per_variant)?;
        }
        let guard_bytes = serde_json::to_vec(&canonical_value(&serde_json::to_value(guards(
            workspace_revision,
        ))?))?;
        let capacity = prefix
            .len()
            .checked_add(guard_bytes.len())
            .and_then(|n| n.checked_add(1))
            .ok_or(Error::InvalidInput)?;
        if capacity > MAX_COMMIT_BYTES {
            return Err(Error::InvalidInput);
        }
        let mut base = Zeroizing::new(Vec::with_capacity(capacity));
        base.extend_from_slice(&prefix);
        base.extend_from_slice(&guard_bytes);
        base.push(b']');
        let base_hash = hex::encode(Sha256::digest(base.as_slice()));
        let request = owned_constants
            .as_ref()
            .map(|(inventory, bindings)| {
                serde_json::to_vec(&("inventoriedCommitV1", &base_hash, inventory, bindings))
                    .map(Zeroizing::new)
            })
            .transpose()?;
        let request = request.as_ref().map_or(base.as_slice(), |v| v.as_slice());
        let raw_bytes = request
            .len()
            .checked_add(if inventoried { base.len() } else { 0 })
            .ok_or(Error::InvalidInput)?;
        if request.len() > MAX_COMMIT_BYTES || raw_bytes > MAX_COMMIT_BYTES {
            return Err(Error::InvalidInput);
        }
        // Exact full candidate screens remain, including the legacy case
        // where request and base are identical. The first preparation already
        // checked the invariant recursive value/event redaction predicates.
        if redaction::contains_sensitive(
            std::str::from_utf8(request).map_err(|_| Error::InvalidInput)?,
        ) || redaction::contains_sensitive(
            std::str::from_utf8(&base).map_err(|_| Error::InvalidInput)?,
        ) {
            return Err(Error::SensitiveData);
        }
        let fingerprint = hex::encode(Sha256::digest(request));
        if workspace_revision == source_revision {
            // Bind the optimized encoding to this invocation's unchanged
            // compiler. Keep the exact raw-projection binding hash it made.
            if base_hash != first.base_request_hash || fingerprint != first.fingerprint {
                return Err(Error::IntegrityFailed);
            }
            continuity_bytes = Some(
                first
                    .commit_bytes
                    .checked_sub(raw_bytes)
                    .ok_or(Error::IntegrityFailed)?,
            );
        }
        // new_internal checks overflow here, but the prospective combined
        // continuity reserve's MAX cap belongs to apply, not historical reads.
        raw_bytes
            .checked_add(continuity_bytes.ok_or(Error::IntegrityFailed)?)
            .ok_or(Error::InvalidInput)?;
        #[cfg(test)]
        counts::add(1);
        if fingerprint == original.fingerprint {
            matches += 1;
        }
    }
    if matches != 1 {
        return Err(Error::IntegrityFailed);
    }
    charge(0)
}

#[cfg(test)]
pub(super) mod counts {
    use std::cell::Cell;
    thread_local! {
        static COUNTS: Cell<Option<[u32; 2]>> = const { Cell::new(None) };
    }
    pub(super) fn add(index: usize) {
        COUNTS.with(|slot| {
            if let Some(mut counts) = slot.get() {
                counts[index] = counts[index].saturating_add(1).min(128);
                slot.set(Some(counts));
            }
        });
    }
    pub(crate) fn capture<T>(call: impl FnOnce() -> T) -> (T, [u32; 2]) {
        assert!(COUNTS.replace(Some([0; 2])).is_none());
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                COUNTS.set(None);
            }
        }
        let _reset = Reset;
        let result = call();
        (result, COUNTS.take().unwrap())
    }
}
