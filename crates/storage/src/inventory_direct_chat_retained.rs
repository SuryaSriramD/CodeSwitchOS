//! Fixed retained receipt namespaces also discover owners after all mutable
//! locators and original bodies have been lost. Range jumps skip revisions of
//! an already observed UUID, never a new UUID or a malformed namespace member.
use super::*;
const COMMAND_PREFIX: &str = "direct-chat-writer:";
const COMMAND_END: &str = "direct-chat-writer;";
const REGISTRATION_PREFIX: &str = "project-run-registration:v1:";
const REGISTRATION_END: &str = "project-run-registration:v1;";
const ASSOCIATION_PREFIX: &str = "project.run.association.v1.";
const SOURCES: [&str;3]=[
    "SELECT command_id FROM commands WHERE command_id>=?1 AND command_id<?2 AND command_id>=?3 ORDER BY command_id LIMIT 1",
    "SELECT record_id FROM data_inventory_records WHERE record_kind='command' AND record_id>=?1 AND record_id<?2 AND record_id>=?3 ORDER BY record_id LIMIT 1",
    "SELECT command_id FROM data_inventory_commits WHERE command_id>=?1 AND command_id<?2 AND command_id>=?3 ORDER BY command_id LIMIT 1",
];
fn group(command: &str) -> Option<(String, String)> {
    let tail = command.strip_prefix(COMMAND_PREFIX)?;
    let raw = tail.get(..36)?;
    let uuid = Uuid::parse_str(raw)
        .ok()
        .filter(|v| !v.is_nil() && v.to_string() == raw)?;
    if tail.as_bytes().get(36) != Some(&b':') {
        return None;
    }
    Some((
        format!("{PREFIX}{uuid}"),
        format!("{COMMAND_PREFIX}{uuid};"),
    ))
}
pub(super) fn observe(
    c: &Connection,
    known: &mut BTreeSet<String>,
    budget: &mut ReadBudget,
) -> Result<Vec<Value>> {
    let mut anchors = vec![];
    for (prefix, end) in [
        (COMMAND_PREFIX, COMMAND_END),
        (REGISTRATION_PREFIX, REGISTRATION_END),
    ] {
        for (source, sql) in SOURCES.iter().enumerate() {
            let exclusive = sql.replace(">=?3", ">?3");
            let reverse = sql
                .replace("ORDER BY record_id LIMIT", "ORDER BY record_id DESC LIMIT")
                .replace(
                    "ORDER BY command_id LIMIT",
                    "ORDER BY command_id DESC LIMIT",
                );
            let mut after = prefix.to_owned();
            let mut inclusive = true;
            loop {
                budget.check()?;
                let command = c
                    .query_row(
                        if inclusive { sql } else { &exclusive },
                        params![prefix, end, &after],
                        |r| bounded_text(r, 0, 256),
                    )
                    .optional()?;
                let Some(command) = command else {
                    break;
                };
                let (name, last, next, inclusive_next) = if let Some((name, end)) = (prefix
                    == COMMAND_PREFIX)
                    .then(|| group(&command))
                    .flatten()
                {
                    let start = command
                        .get(..COMMAND_PREFIX.len() + 37)
                        .ok_or(Error::IntegrityFailed)?;
                    let last = c.query_row(&reverse, params![start, &end, start], |r| {
                        bounded_text(r, 0, 256)
                    })?;
                    (name, last, end, true)
                } else if let Some(run) = command
                    .strip_prefix(REGISTRATION_PREFIX)
                    .and_then(canonical_uuid)
                {
                    (
                        format!("{PREFIX}{run}"),
                        command.clone(),
                        command.clone(),
                        false,
                    )
                } else {
                    // Keep malformed retained IDs visible without interpreting them
                    // as a valid native run. The domain must classify them unknown.
                    (
                        format!(
                            "{PREFIX}unrecognized.{}",
                            hex::encode(Sha256::digest(command.as_bytes()))
                        ),
                        command.clone(),
                        command.clone(),
                        false,
                    )
                };
                known.insert(name.clone());
                if known.len() > MAX_WRITERS {
                    return Err(Error::InvalidInput);
                }
                budget.add(command.len() + last.len() + name.len())?;
                let first_state = command_state(c, Some(&command), budget)?;
                let last_state = if last == command {
                    Value::Null
                } else {
                    command_state(c, Some(&last), budget)?
                };
                anchors.push(serde_json::json!([
                    prefix,
                    source,
                    name,
                    first_state,
                    last_state
                ]));
                after = next;
                inclusive = inclusive_next;
            }
        }
    }
    Ok(anchors)
}
fn canonical_uuid(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value)
        .ok()
        .filter(|v| !v.is_nil() && v.to_string() == value)
}
pub(super) fn include_associations(
    events: &[CapturedNativeEvent],
    known: &mut BTreeSet<String>,
) -> Result<()> {
    for captured in events {
        let stream = &captured.event().project_id;
        let name = match stream
            .strip_prefix(ASSOCIATION_PREFIX)
            .and_then(canonical_uuid)
        {
            Some(run) => format!("{PREFIX}{run}"),
            None => format!(
                "{PREFIX}unrecognized.{}",
                hex::encode(Sha256::digest(stream.as_bytes()))
            ),
        };
        known.insert(name);
        if known.len() > MAX_WRITERS {
            return Err(Error::InvalidInput);
        }
    }
    Ok(())
}
#[cfg(test)]
#[path = "inventory_direct_chat_retained_tests.rs"]
mod tests;

/// Settlement needs every retained original in this UUID family, not just the
/// first/last lexical IDs. A bounded discovery range is not a latest-head proof.
pub(super) fn family(
    c: &Connection,
    name: &str,
    latest: &AuthenticatedLatestProjection,
    budget: &mut ReadBudget,
) -> Result<(bool, Value)> {
    let Some(run) = name.strip_prefix(PREFIX).and_then(canonical_uuid) else {
        return Ok((false, Value::Null));
    };
    let start = format!("{COMMAND_PREFIX}{run}:");
    let end = format!("{COMMAND_PREFIX}{run};");
    let mut after = start.clone();
    let mut inclusive = true;
    let mut states = vec![];
    let mut revisions = BTreeSet::new();
    let mut complete = true;
    loop {
        budget.check()?;
        let mut next: Option<String> = None;
        for sql in SOURCES {
            let exclusive = sql.replace(">=?3", ">?3");
            let candidate = c
                .query_row(
                    if inclusive { sql } else { &exclusive },
                    params![&start, &end, &after],
                    |r| bounded_text(r, 0, 256),
                )
                .optional()?;
            match candidate {
                Some(candidate) if next.as_ref().is_none_or(|value| candidate < *value) => {
                    next = Some(candidate)
                }
                _ => {}
            }
        }
        let Some(id) = next else {
            break;
        };
        if states.len() == MAX_WRITERS {
            complete = false;
            break;
        }
        let revision = id.strip_prefix(&start).and_then(|value| {
            value
                .parse::<u64>()
                .ok()
                .filter(|n| *n > 0 && *n <= i64::MAX as u64 && n.to_string() == value)
        });
        let proof = match authenticated_command_projection_in(c, name, &id) {
            Ok(value) => value,
            Err(Error::IntegrityFailed | Error::IdempotencyConflict) => None,
            Err(error) => return Err(error),
        };
        let proven = if let (Some(revision), Some(proof)) = (revision, proof) {
            budget.add(
                serde_json::to_vec(&(&proof.projection, &proof.result, &proof.ownership))?.len(),
            )?;
            let valid = proof.result.revision == revision
                && revision <= latest.result.revision
                && proof.ownership == latest.ownership;
            revisions.insert(revision);
            valid
        } else {
            false
        };
        complete &= proven;
        states.push(command_state(c, Some(&id), budget)?);
        after = id;
        inclusive = false;
    }
    // Native writer commits have exactly one positive primary revision per
    // original ID. Missing intermediate receipts, including fully removed ones,
    // cannot silently become authenticated contiguous owner history.
    complete &= latest.result.revision <= MAX_WRITERS as u64
        && revisions.len() as u64 == latest.result.revision
        && revisions.iter().copied().eq(1..=latest.result.revision);
    Ok((complete, serde_json::json!([complete, states])))
}
