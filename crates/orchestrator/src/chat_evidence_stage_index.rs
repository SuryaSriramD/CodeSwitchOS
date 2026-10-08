//! A frozen legacy prefix followed by one live stage segment. Global ordering
//! remains stable; neither an index row nor an empty page proves unused input.
use super::*;
use codeswitch_storage::AuthenticatedCommandProjection;

const LIVE: &str = "ordinary-chat.outbox-stage.v2";

pub(super) struct StageIndex {
    legacy: u64,
    live: u64,
    activated: bool,
}
pub(super) struct OriginalStage {
    pub stage: Stage,
    pub global_revision: u64,
}
impl StageIndex {
    pub(super) fn read(service: &CoordinatorService, gate: &DispatchGuard<'_>) -> Result<Self> {
        let activation = service
            .store
            .read_archive_activation_with_dispatch(gate)
            .map_err(persist)?;
        let legacy = authenticated_head(service, INDEX)?;
        let live = authenticated_head(service, LIVE)?;
        if let Some(activation) = &activation {
            if activation.frozen_outbox_through_revision() != legacy {
                return Err(invalid("The original frozen evidence prefix changed."));
            }
        } else if live != 0 {
            return Err(invalid(
                "Live evidence staging has no authenticated archive activation.",
            ));
        }
        let head = Self {
            legacy,
            live,
            activated: activation.is_some(),
        };
        head.through()?;
        Ok(head)
    }
    pub(super) fn through(&self) -> Result<u64> {
        self.legacy
            .checked_add(self.live)
            .filter(|value| *value <= i64::MAX as u64)
            .ok_or_else(|| invalid("Evidence staging order exceeds its supported range."))
    }
    pub(super) fn append_head(&self) -> (&'static str, u64) {
        if self.activated {
            (LIVE, self.live)
        } else {
            (INDEX, self.legacy)
        }
    }
    fn checked_original(
        &self,
        original: AuthenticatedCommandProjection,
        command: Uuid,
        live: bool,
    ) -> Result<OriginalStage> {
        if original.ownership != application_attribution().ownership
            || original.result.first_sequence.is_some()
            || original.result.last_sequence.is_some()
            || original.result.revision == 0
            || original.result.revision > if live { self.live } else { self.legacy }
            || (live && !self.activated)
        {
            return Err(invalid(
                "Original evidence staging ownership or order changed.",
            ));
        }
        let stage: Stage = serde_json::from_value(original.projection).map_err(persist)?;
        validate_stage(&stage)?;
        if stage.command_id != command {
            return Err(invalid("Original evidence staging identity changed."));
        }
        let global_revision = if live {
            self.legacy
                .checked_add(original.result.revision)
                .ok_or_else(|| invalid("Evidence staging order overflowed."))?
        } else {
            original.result.revision
        };
        Ok(OriginalStage {
            stage,
            global_revision,
        })
    }
    pub(super) fn original(
        &self,
        service: &CoordinatorService,
        command: Uuid,
    ) -> Result<Option<OriginalStage>> {
        if command.is_nil() {
            return Err(invalid("Evidence delivery identity is missing."));
        }
        // Command IDs are global primary keys. A wrong-namespace result means
        // an authenticated original exists; only the exact live namespace is
        // then eligible. No other error is downgraded to absence or retried.
        match service
            .store
            .authenticated_command_projection(INDEX, &stage_key(command))
        {
            Ok(Some(original)) => self.checked_original(original, command, false).map(Some),
            Ok(None) => Ok(None),
            Err(codeswitch_storage::Error::IdempotencyConflict) if self.activated => {
                let original = service
                    .store
                    .authenticated_command_projection(LIVE, &stage_key(command))
                    .map_err(persist)?
                    .ok_or_else(|| invalid("Original evidence staging disappeared."))?;
                self.checked_original(original, command, true).map(Some)
            }
            Err(error) => Err(persist(error)),
        }
    }
    pub(super) fn page(
        &self,
        service: &CoordinatorService,
        after: u64,
        through: u64,
        limit: usize,
    ) -> Result<Vec<OriginalStage>> {
        if !(1..=16).contains(&limit) || after > through || through > self.through()? {
            return Err(invalid("Evidence recovery bounds changed."));
        }
        let mut result = Vec::with_capacity(limit);
        let mut next = after;
        for (key, offset, end) in [
            (INDEX, 0, self.legacy),
            (LIVE, self.legacy, self.through()?),
        ] {
            if next >= through || result.len() == limit {
                break;
            }
            let stop = through.min(end);
            if next >= stop {
                continue;
            }
            if next < offset {
                return Err(invalid("Evidence recovery is missing the original prefix."));
            }
            let local_after = next - offset;
            let local_through = stop - offset;
            let page = service
                .store
                .command_ids_page(
                    key,
                    (local_after > 0).then_some(local_after),
                    Some(local_through),
                    limit - result.len(),
                )
                .map_err(persist)?;
            for entry in page.entries {
                let revision = offset
                    .checked_add(entry.revision)
                    .ok_or_else(|| invalid("Evidence staging order overflowed."))?;
                if next.checked_add(1) != Some(revision) || revision > stop {
                    return Err(invalid(
                        "Evidence recovery is missing an original stage receipt.",
                    ));
                }
                let command = entry
                    .command_id
                    .strip_prefix("ordinary-chat.outbox-stage:")
                    .and_then(|text| Uuid::parse_str(text).ok())
                    .filter(|id| stage_key(*id) == entry.command_id)
                    .ok_or_else(|| invalid("Evidence stage locator is inconsistent."))?;
                let original = self
                    .original(service, command)?
                    .ok_or_else(|| invalid("Original stage receipt is unavailable."))?;
                if original.global_revision != revision {
                    return Err(invalid("Evidence stage locator order changed."));
                }
                result.push(original);
                next = revision;
            }
            if result.len() < limit && next != stop {
                return Err(invalid(
                    "Evidence recovery is missing an original stage receipt.",
                ));
            }
        }
        if after < through && result.is_empty() {
            return Err(invalid(
                "Evidence recovery is missing an original stage receipt.",
            ));
        }
        Ok(result)
    }
}
fn authenticated_head(service: &CoordinatorService, key: &str) -> Result<u64> {
    let Some(head) = service
        .store
        .authenticated_latest_projection(key)
        .map_err(persist)?
    else {
        return Ok(0);
    };
    if head.ownership != application_attribution().ownership
        || head.result.first_sequence.is_some()
        || head.result.last_sequence.is_some()
    {
        return Err(invalid("Evidence staging head has foreign ownership."));
    }
    let stage: Stage = serde_json::from_value(head.projection).map_err(persist)?;
    validate_stage(&stage)?;
    if head.command_id != stage_key(stage.command_id) {
        return Err(invalid("Evidence staging head lost its original identity."));
    }
    Ok(head.result.revision)
}

#[cfg(test)]
#[path = "chat_evidence_stage_index_tests.rs"]
mod tests;
