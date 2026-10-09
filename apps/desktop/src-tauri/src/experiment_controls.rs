//! Explicit IPC around the original retained experiment owner. See the wire v1
//! contract. This module accepts no physical paths, actor, flags or frames.
use crate::{experiment_broker as broker, DesktopState};
use codeswitch_orchestrator::experiment_workspace::{
    ExperimentPositiveControlRequest, ExperimentRestrictedCanaryRequest,
};
use serde::{de, Deserialize, Deserializer, Serialize};
use std::{fmt, sync::Arc};
use tauri::State;
use uuid::Uuid;

const INVALID: &str = "The experiment request is invalid. Keep the original command identity.";
const RUNTIME: &str = "Experiment preparation and history require ready encrypted storage.";
const ACTION: &str =
    "The experiment reply is uncertain. Read status and preserve the exact request.";
const STATUS: &str = "Experiment status is unavailable. No action was requested by this read.";
const HISTORY: &str =
    "Experiment history could not be verified. No action was requested by this read.";
const STOP: &str =
    "Stop could not be confirmed for this experiment. Read status and retry the same identity.";
const MAX_SAFE: u64 = 9_007_199_254_740_991;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
struct WireUuid(Uuid);
impl<'de> Deserialize<'de> for WireUuid {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl de::Visitor<'_> for Visitor {
            type Value = WireUuid;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a canonical nonnil UUID")
            }
            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                canonical_uuid(value)
                    .map(WireUuid)
                    .ok_or_else(|| E::custom(INVALID))
            }
        }
        d.deserialize_str(Visitor)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
struct WireDigest(String);
impl<'de> Deserialize<'de> for WireDigest {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl de::Visitor<'_> for Visitor {
            type Value = WireDigest;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a lowercase SHA-256 digest")
            }
            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                if digest_valid(value) {
                    Ok(WireDigest(value.into()))
                } else {
                    Err(E::custom(INVALID))
                }
            }
        }
        d.deserialize_str(Visitor)
    }
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PrepareRequest {
    command_id: WireUuid,
    expected_capacity_revision: u64,
}
impl PrepareRequest {
    fn validated(self) -> Result<broker::PrepareExperiment, String> {
        if self.expected_capacity_revision != 0 {
            return Err(INVALID.into());
        }
        Ok(broker::PrepareExperiment {
            command_id: self.command_id.0,
            expected_capacity_revision: 0,
        })
    }
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PositiveRequest {
    experiment_id: WireUuid,
    command_id: WireUuid,
    expected_intent_revision: u64,
    expected_intent_digest: WireDigest,
}
impl PositiveRequest {
    fn validated(self) -> Result<(Uuid, ExperimentPositiveControlRequest), String> {
        if self.expected_intent_revision != 1 {
            return Err(INVALID.into());
        }
        Ok((
            self.experiment_id.0,
            ExperimentPositiveControlRequest {
                command_id: self.command_id.0,
                expected_intent_revision: self.expected_intent_revision,
                expected_intent_digest: self.expected_intent_digest.0,
            },
        ))
    }
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RestrictedRequest {
    experiment_id: WireUuid,
    command_id: WireUuid,
    expected_intent_revision: u64,
    expected_intent_digest: WireDigest,
    expected_positive_revision: u64,
    expected_positive_digest: WireDigest,
}
impl RestrictedRequest {
    fn validated(self) -> Result<(Uuid, ExperimentRestrictedCanaryRequest), String> {
        if self.expected_intent_revision != 1 || self.expected_positive_revision != 2 {
            return Err(INVALID.into());
        }
        Ok((
            self.experiment_id.0,
            ExperimentRestrictedCanaryRequest {
                command_id: self.command_id.0,
                expected_intent_revision: self.expected_intent_revision,
                expected_intent_digest: self.expected_intent_digest.0,
                expected_positive_revision: self.expected_positive_revision,
                expected_positive_digest: self.expected_positive_digest.0,
            },
        ))
    }
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StopRequest {
    experiment_id: WireUuid,
}

// Exhaustive conversions deliberately decouple wire serialization from the
// private broker DTO. An added native phase must receive an explicit wire name.
macro_rules! wire_enum {
    ($name:ident, $source:ident, $($variant:ident),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
        #[serde(rename_all = "camelCase")]
        enum $name { $($variant),+ }
        impl From<broker::$source> for $name {
            fn from(v: broker::$source) -> Self {
                match v { $(broker::$source::$variant => Self::$variant),+ }
            }
        }
    };
}
wire_enum!(
    Phase,
    ExperimentPhase,
    Checking,
    Preparing,
    Prepared,
    PositiveRunning,
    PositiveObserved,
    RestrictedRunning,
    RestrictedObserved,
    PersistencePending,
    Stopped,
    PreflightUnavailable,
    ReservationUncertain,
    HistoryOnly,
    ReconciliationRequired
);
wire_enum!(
    Issue,
    ExperimentIssue,
    SigningUnavailable,
    CandidateUnavailable,
    CandidateMismatch,
    Stopped,
    Persistence,
    ReservationUncertain,
    HistoricalReservation,
    OwnerLost,
    NativeUncertain,
    SourceUnavailable
);
wire_enum!(
    EvidencePhase,
    EvidencePhase,
    Reserved,
    Intent,
    AllocationStarted,
    AllocationObserved,
    PreparationStarted,
    Prepared,
    StagingStarted,
    Staged,
    Claimed,
    Observed,
    Stopped,
    ReconciliationRequired
);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct StageEvidence {
    revision: u64,
    phase: EvidencePhase,
    command_id: String,
    event_id: Uuid,
    event_sequence: u64,
    record_digest: String,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Evidence {
    reservation: Option<StageEvidence>,
    preparation: Option<StageEvidence>,
    configuration: Option<StageEvidence>,
    intent: Option<StageEvidence>,
    positive: Option<StageEvidence>,
    restricted: Option<StageEvidence>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    version: u8,
    revision: u64,
    prepare: PrepareRequest,
    experiment_id: Uuid,
    phase: Phase,
    running: bool,
    owner_retained: bool,
    stop_requested: bool,
    active_command_id: Option<Uuid>,
    positive_command_id: Option<Uuid>,
    restricted_command_id: Option<Uuid>,
    persistence_pending: bool,
    issue: Option<Issue>,
    evidence: Evidence,
    execution_available: bool,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct History {
    version: u8,
    read_core: Uuid,
    read_generation: u64,
    experiment_id: Option<Uuid>,
    volume_id: Option<Uuid>,
    workspace_id: Option<Uuid>,
    originating_core: Option<Uuid>,
    originating_generation: Option<u64>,
    evidence: Evidence,
    read_only: bool,
    execution_available: bool,
}
fn canonical_uuid(value: &str) -> Option<Uuid> {
    if value.len() != 36 {
        return None;
    }
    let id = Uuid::parse_str(value).ok()?;
    (!id.is_nil() && id.hyphenated().to_string() == value).then_some(id)
}
fn digest_valid(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn safe_positive(value: u64) -> bool {
    value > 0 && value <= MAX_SAFE
}
fn stage(v: Option<broker::StageEvidence>, maximum: u64) -> Result<Option<StageEvidence>, ()> {
    v.map(|v| {
        if v.revision == 0
            || v.revision > maximum
            || !safe_positive(v.event_sequence)
            || v.command_id.is_empty()
            || v.command_id.len() > 256
            || !v
                .command_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
            || !digest_valid(&v.record_digest)
        {
            return Err(());
        }
        Ok(StageEvidence {
            revision: v.revision,
            phase: v.phase.into(),
            command_id: v.command_id,
            event_id: canonical_uuid(&v.event_id).ok_or(())?,
            event_sequence: v.event_sequence,
            record_digest: v.record_digest,
        })
    })
    .transpose()
}
fn evidence(v: broker::ExperimentEvidence) -> Result<Evidence, ()> {
    Ok(Evidence {
        reservation: stage(v.reservation, 1)?,
        preparation: stage(v.preparation, 8)?,
        configuration: stage(v.configuration, 4)?,
        intent: stage(v.intent, 2)?,
        positive: stage(v.positive, 2)?,
        restricted: stage(v.restricted, 2)?,
    })
}
fn view(v: broker::ExperimentView) -> Result<View, ()> {
    if !safe_positive(v.revision)
        || v.prepare.expected_capacity_revision != 0
        || v.prepare.command_id.is_nil()
        || v.experiment_id.is_nil()
        || v.execution_available
        || [
            v.active_command_id,
            v.positive_command_id,
            v.restricted_command_id,
        ]
        .into_iter()
        .flatten()
        .any(|id| id.is_nil())
    {
        return Err(());
    }
    Ok(View {
        version: 1,
        revision: v.revision,
        prepare: PrepareRequest {
            command_id: WireUuid(v.prepare.command_id),
            expected_capacity_revision: 0,
        },
        experiment_id: v.experiment_id,
        phase: v.phase.into(),
        running: v.running,
        owner_retained: v.owner_retained,
        stop_requested: v.stop_requested,
        active_command_id: v.active_command_id,
        positive_command_id: v.positive_command_id,
        restricted_command_id: v.restricted_command_id,
        persistence_pending: v.persistence_pending,
        issue: v.issue.map(Into::into),
        evidence: evidence(v.evidence)?,
        execution_available: false,
    })
}
fn history(v: broker::ExperimentHistory) -> Result<History, ()> {
    if v.read_core.is_nil() || !safe_positive(v.read_generation) || v.execution_available {
        return Err(());
    }
    let reserved = v.evidence.reservation.is_some();
    let ids = [
        v.experiment_id,
        v.volume_id,
        v.workspace_id,
        v.originating_core,
    ];
    if reserved {
        if ids.into_iter().any(|v| v.is_none_or(|id| id.is_nil()))
            || v.originating_generation.is_none_or(|n| !safe_positive(n))
        {
            return Err(());
        }
    } else if ids.into_iter().any(|v| v.is_some())
        || v.originating_generation.is_some()
        || v.evidence.preparation.is_some()
        || v.evidence.configuration.is_some()
        || v.evidence.intent.is_some()
        || v.evidence.positive.is_some()
        || v.evidence.restricted.is_some()
    {
        return Err(());
    }
    Ok(History {
        version: 1,
        read_core: v.read_core,
        read_generation: v.read_generation,
        experiment_id: v.experiment_id,
        volume_id: v.volume_id,
        workspace_id: v.workspace_id,
        originating_core: v.originating_core,
        originating_generation: v.originating_generation,
        evidence: evidence(v.evidence)?,
        read_only: true,
        execution_available: false,
    })
}

async fn background<T: Send + 'static>(
    error: &'static str,
    run: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(run)
        .await
        .map_err(|_| error.to_string())?
        .map_err(|_| error.to_string())
}
fn current_experiment(broker: &broker::DesktopExperimentBroker, id: Uuid) -> Result<(), String> {
    // The broker has one nonreplaceable lane. This read cannot authorize a new
    // stage: enqueue still checks its immutable command, exact digest and phase.
    if broker
        .status()
        .map_err(|_| ACTION)?
        .is_some_and(|v| v.experiment_id == id)
    {
        Ok(())
    } else {
        Err(ACTION.into())
    }
}
fn status_for(broker: &broker::DesktopExperimentBroker) -> Result<Option<View>, String> {
    broker
        .status()
        .map_err(|_| STATUS)?
        .map(view)
        .transpose()
        .map_err(|_| STATUS.into())
}
fn stop_for(
    broker: &broker::DesktopExperimentBroker,
    request: StopRequest,
) -> Result<View, String> {
    let result = broker.stop(request.experiment_id.0).map_err(|_| STOP)?;
    view(result).map_err(|_| STOP.into())
}

#[tauri::command]
pub(crate) async fn prepare_native_experiment(
    state: State<'_, DesktopState>,
    request: PrepareRequest,
) -> Result<View, String> {
    let request = request.validated()?;
    // Admission and native owner capture occur before the actual retained
    // experiment worker. There is no detached outer preparation task.
    view(state.experiment.prepare(
        &state.native_activity,
        || state.startup.runtime().map_err(|_| RUNTIME.into()),
        request,
    )?)
    .map_err(|_| ACTION.into())
}
#[tauri::command]
pub(crate) async fn run_experiment_positive_control(
    state: State<'_, DesktopState>,
    request: PositiveRequest,
) -> Result<View, String> {
    let (id, request) = request.validated()?;
    current_experiment(&state.experiment, id)?;
    view(state.experiment.positive(request).map_err(|_| ACTION)?).map_err(|_| ACTION.into())
}
#[tauri::command]
pub(crate) async fn run_experiment_restricted_canary(
    state: State<'_, DesktopState>,
    request: RestrictedRequest,
) -> Result<View, String> {
    let (id, request) = request.validated()?;
    current_experiment(&state.experiment, id)?;
    view(state.experiment.restricted(request).map_err(|_| ACTION)?).map_err(|_| ACTION.into())
}
#[tauri::command]
pub(crate) async fn get_native_experiment_status(
    state: State<'_, DesktopState>,
) -> Result<Option<View>, String> {
    status_for(&state.experiment)
}
#[tauri::command]
pub(crate) async fn get_native_experiment_history(
    state: State<'_, DesktopState>,
) -> Result<History, String> {
    let runtime = state.startup.runtime().map_err(|_| RUNTIME)?;
    let broker = Arc::clone(&state.experiment);
    background(HISTORY, move || {
        history(broker.history(&runtime)?).map_err(|_| HISTORY.into())
    })
    .await
}
#[tauri::command]
pub(crate) async fn stop_native_experiment(
    state: State<'_, DesktopState>,
    request: StopRequest,
) -> Result<View, String> {
    stop_for(&state.experiment, request)
}

#[cfg(test)]
#[path = "experiment_controls_tests.rs"]
mod tests;
