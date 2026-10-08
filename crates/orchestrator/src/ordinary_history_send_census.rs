//! Retained send starts are independent of chat bodies and phase. Even a fully
//! authenticated fourth stage is not evidence of Fresh custody or settlement.
use super::*;
use codeswitch_storage::{OrdinarySendStartFamily, OrdinarySendStartObservation};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrdinarySendStartStage {
    OriginRetained,
    WriterAttempted,
    RegistrationAttempted,
    PublicationAttempted,
    StartupAttempted,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrdinarySendStartEntry {
    RetainedOriginal {
        identity: RequestIdentity,
        original_core: (Uuid, u64),
        stage: OrdinarySendStartStage,
    },
    RecoveryRequired {
        retained_key: String,
    },
}
/// Original native read snapshot only. No Clone, Serde, dispatch/release method
/// or constructor from the copied entries. Independent global continuity and
/// writer/worker/account custody gates remain required by any caller.
pub struct NativeOrdinarySendStarts {
    captured: OrdinarySendStartObservation,
    core: (Uuid, u64),
    entries: Vec<OrdinarySendStartEntry>,
}
impl NativeOrdinarySendStarts {
    pub fn entries(&self) -> &[OrdinarySendStartEntry] {
        &self.entries
    }
}
fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn valid_original(value: &Original) -> Result<()> {
    value.identity.validate().map_err(persist)?;
    ensure(
        value.format == 1
            && !value.core_instance.is_nil()
            && value.core_generation > 0
            && value.core_generation <= i64::MAX as u64
            && !value.epoch.is_nil()
            && !value.activation_id.is_nil()
            && value.lifecycle_revision <= i64::MAX as u64
            && value.working_copy.project_id == value.identity.project_id
            && !value.working_copy.working_copy_id.is_empty()
            && value.working_copy.working_copy_id.len() <= 256
            && valid_hash(&value.working_copy.root_generation)
            && value.root.is_absolute()
            && !value.root.as_os_str().is_empty()
            && value.header_body.size > 0
            && value.turn_body.size > 0
            && value.header_body.size <= 8 * 1024 * 1024
            && value.turn_body.size <= 8 * 1024 * 1024
            && valid_hash(&value.header_body.hash)
            && valid_hash(&value.turn_body.hash),
    )?;
    ensure(serde_json::to_vec(value).map_err(persist)?.len() <= MAX_ORIGIN_BYTES)
}
fn valid_startup(record: &Record) -> Result<()> {
    match (&record.startup, record.stage) {
        (None, Stage::ProviderStartupClaimed)
        | (
            Some(_),
            Stage::OriginRetained
            | Stage::WriterReservationClaimed
            | Stage::RunRegistrationClaimed
            | Stage::ArchivePublicationClaimed,
        ) => ensure(false),
        (None, _) => Ok(()),
        (Some(value), Stage::ProviderStartupClaimed) => {
            let p = &value.profile;
            ensure(
                value.format == 1
                    && !value.startup_id.is_nil()
                    && !p.profile_id.is_nil()
                    && !p.template_id.is_nil()
                    && !p.qualification_receipt.is_nil()
                    && !p.credential_precedence_receipt.is_nil()
                    && p.runtime.path.is_absolute()
                    && p.runtime.size_bytes > 0
                    && valid_hash(&p.runtime.sha256)
                    && valid_hash(&p.launch_digest)
                    && p.project_policy_revision > 0
                    && p.signed_policy.generation > 0
                    && valid_hash(&p.signed_policy.digest)
                    && p.expires_at_ms > 0
                    && serde_json::to_vec(value).map_err(persist)?.len() <= MAX_ORIGIN_BYTES,
            )
        }
    }
}
fn parsed(
    family: &OrdinarySendStartFamily,
) -> Result<(Original, Stage, BTreeMap<u64, serde_json::Value>)> {
    ensure(family.retained_family_complete())?;
    let latest = family
        .latest()
        .ok_or_else(|| invalid("Original native send head is unproven."))?;
    let last: Record = serde_json::from_value(latest.projection.clone()).map_err(persist)?;
    valid_original(&last.original)?;
    valid_startup(&last)?;
    let original = &last.original;
    ensure(
        family.key() == key(original.identity.request_id)
            && last.revision == last.stage.revision()
            && latest.command_id == command(original.identity.request_id, last.revision)
            && latest.result.revision == last.revision
            && latest.ownership == ownership(original.identity.project_id)
            && family.commands().len() as u64 == last.revision,
    )?;
    let mut events = BTreeMap::new();
    for (index, captured) in family.commands().iter().enumerate() {
        let proof = captured.proof();
        let value: Record = serde_json::from_value(proof.projection.clone()).map_err(persist)?;
        valid_startup(&value)?;
        let revision = index as u64 + 1;
        let expected_owner = ownership(original.identity.project_id);
        ensure(
            value.original == *original
                && value.revision == revision
                && value.stage == stage(revision)?
                && proof.result.revision == revision
                && proof.ownership == expected_owner
                && captured.projection_ownership() == &expected_owner
                && captured.command_id() == command(original.identity.request_id, revision)
                && captured.events().len() == 1,
        )?;
        let event = &captured.events()[0];
        let row = event.event();
        ensure(
            event.schema_version() == 1
                && event.ownership() == Some(&expected_owner)
                && row.project_id == format!("{COMMAND}{}", original.identity.request_id)
                && row.kind == value.stage.event()
                && row.payload == proof.projection
                && proof.result.first_sequence == Some(row.sequence)
                && proof.result.last_sequence == Some(row.sequence)
                && events
                    .insert(row.sequence, serde_json::to_value(row).map_err(persist)?)
                    .is_none(),
        )?;
    }
    ensure(family.commands().last().is_some_and(|v| {
        v.proof().projection == latest.projection && v.proof().result == latest.result
    }))?;
    Ok((last.original, last.stage, events))
}
fn classify(captured: &OrdinarySendStartObservation) -> Result<Vec<OrdinarySendStartEntry>> {
    let mut entries = Vec::new();
    let mut expected_events = BTreeMap::new();
    let mut identities = BTreeMap::<Uuid, Vec<usize>>::new();
    let mut keys = Vec::new();
    for family in captured.families() {
        keys.push(family.key().to_owned());
        match parsed(family) {
            Ok((original, stage, events)) => {
                let index = entries.len();
                identities
                    .entry(original.identity.turn_id)
                    .or_default()
                    .push(index);
                let mut collision = false;
                for (seq, value) in events {
                    collision |= expected_events.insert(seq, value).is_some();
                }
                if collision {
                    entries.push(OrdinarySendStartEntry::RecoveryRequired {
                        retained_key: family.key().into(),
                    });
                } else {
                    entries.push(OrdinarySendStartEntry::RetainedOriginal {
                        identity: original.identity,
                        original_core: (original.core_instance, original.core_generation),
                        stage: match stage {
                            Stage::OriginRetained => OrdinarySendStartStage::OriginRetained,
                            Stage::WriterReservationClaimed => {
                                OrdinarySendStartStage::WriterAttempted
                            }
                            Stage::RunRegistrationClaimed => {
                                OrdinarySendStartStage::RegistrationAttempted
                            }
                            Stage::ArchivePublicationClaimed => {
                                OrdinarySendStartStage::PublicationAttempted
                            }
                            Stage::ProviderStartupClaimed => {
                                OrdinarySendStartStage::StartupAttempted
                            }
                        },
                    });
                }
            }
            Err(_) => entries.push(OrdinarySendStartEntry::RecoveryRequired {
                retained_key: family.key().into(),
            }),
        }
    }
    // A run identifier cannot correlate two independent requests. Preserve both
    // retained candidates; no caller may choose one by visible chat selection.
    for indexes in identities.values().filter(|v| v.len() > 1) {
        for index in indexes {
            entries[*index] = OrdinarySendStartEntry::RecoveryRequired {
                retained_key: keys[*index].clone(),
            };
        }
    }
    let mut seen = BTreeSet::new();
    for event in captured.events() {
        let row = event.event();
        let matches = event.schema_version() == 1
            && event.ownership().is_some()
            && expected_events.get(&row.sequence)
                == Some(&serde_json::to_value(row).map_err(persist)?)
            && seen.insert(row.sequence);
        if !matches {
            entries.push(OrdinarySendStartEntry::RecoveryRequired {
                retained_key: format!("ordinary-send-event:{}", row.sequence),
            });
        }
    }
    if seen != expected_events.keys().copied().collect() {
        return Err(invalid("Original send event coverage is incomplete."));
    }
    Ok(entries)
}
impl CoordinatorService {
    /// Native-only global fixed-family read. Deliberately does not require the
    /// referenced project to remain visible: deleted-project starts must survive
    /// as retained obligations. No filesystem/provider operation is performed.
    pub fn ordinary_history_send_starts(
        &self,
        session: &CoreSession,
    ) -> Result<NativeOrdinarySendStarts> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        crate::working_copy::check_session(self, session)?;
        let captured = self
            .store
            .observe_ordinary_send_starts(&gate)
            .map_err(persist)?;
        let entries = classify(&captured)?;
        crate::working_copy::check_session(self, session)?;
        Ok(NativeOrdinarySendStarts {
            captured,
            core: (session.instance(), session.generation()),
            entries,
        })
    }
    pub fn revalidate_ordinary_history_send_starts(
        &self,
        session: &CoreSession,
        observation: &NativeOrdinarySendStarts,
    ) -> Result<()> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        crate::working_copy::check_session(self, session)?;
        ensure(observation.core == (session.instance(), session.generation()))?;
        self.store
            .validate_ordinary_send_starts(&gate, &observation.captured)
            .map_err(persist)?;
        ensure(classify(&observation.captured)? == observation.entries)?;
        crate::working_copy::check_session(self, session)?;
        Ok(())
    }
}
#[cfg(test)]
#[path = "ordinary_history_send_census_tests.rs"]
mod tests;
