//! Immutable provenance for one exact native frame/effect and its original
//! receipt tuple. This read-only type is not coverage, ACK, or release authority.
use super::*;
use crate::chat_evidence::{AppendChatEvidence, ChatEvidenceData, RawChatEvidenceInput};
use codeswitch_providers::{runner::ProcessStream, JsonLineDecoder};
use serde_json::Value;
type ParseResult<T> = std::result::Result<T, String>;
const RESERVE: usize = 1024 * 1024;
const INVALID: &str = "Original native output frame differs";
fn checked(value: bool) -> ParseResult<()> {
    if value {
        Ok(())
    } else {
        Err(INVALID.into())
    }
}
#[path = "ordinary_history_output_child_budget.rs"]
mod budget;
#[path = "ordinary_history_output_inspection.rs"]
mod inspection;
pub use inspection::NativeOrdinaryOutputInspection;
pub(super) fn inspect_batch(
    batch: &NativeOrdinaryOutputBatch,
    session: &str,
    selected: &[(u64, u64, Uuid)],
) -> Result<NativeOrdinaryOutputInspection> {
    inspection::inspect(batch, session, selected)
}
pub struct NativeOrdinaryOutputChildSource {
    batch: NativeOrdinaryOutputBatch,
    correlation: (u64, u64, Uuid),
    publication: Uuid,
    input_digest: [u8; 32],
    observation: Uuid,
}
impl NativeOrdinaryOutputChildSource {
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
    }
    pub fn correlation(&self) -> (u64, u64, Uuid) {
        self.correlation
    }
}
pub(super) fn digest(request: &AppendChatEvidence) -> Result<[u8; 32]> {
    let bytes = serde_json::to_vec(request).map_err(persist)?;
    ensure(bytes.len() <= RESERVE)?;
    Ok(Sha256::digest(bytes).into())
}
pub(super) fn from_native_codec(
    batch: &NativeOrdinaryOutputBatch,
    correlation: (u64, u64, Uuid),
    prepared: &crate::ordinary_history::PreparedOrdinaryHistoryUpdate,
    evidence: &AppendChatEvidence,
    observation: Uuid,
) -> Result<NativeOrdinaryOutputChildSource> {
    Ok(NativeOrdinaryOutputChildSource {
        batch: NativeOrdinaryOutputBatch {
            retained: Arc::clone(&batch.retained),
        },
        correlation,
        publication: prepared.publication_id(),
        input_digest: digest(evidence)?,
        observation,
    })
}
fn source_uuid(
    batch: &NativeOrdinaryOutputBatch,
    frame: u64,
    effect: u64,
    bytes: &[u8],
) -> Result<Uuid> {
    let mut hash = Sha256::new();
    hash.update(b"CodeSwitchOS/original-output-child/v1\0");
    hash.update(serde_json::to_vec(batch.original()).map_err(persist)?);
    hash.update(batch.sequence().to_be_bytes());
    hash.update(frame.to_be_bytes());
    hash.update(effect.to_be_bytes());
    hash.update(bytes);
    let hash = hash.finalize();
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    bytes[6] = (bytes[6] & 15) | 0x80;
    bytes[8] = (bytes[8] & 63) | 0x80;
    Ok(Uuid::from_bytes(bytes))
}
pub(super) fn frame(
    batch: &NativeOrdinaryOutputBatch,
    session: &str,
    selected: u64,
    effect: u64,
) -> Result<(Uuid, Value, Vec<u8>)> {
    ensure(
        (1..=65536).contains(&selected) && effect <= 1 && batch.retained_bytes() <= 2 * RESERVE,
    )?;
    let mut decoder = JsonLineDecoder::default();
    let mut ordinal = 0u64;
    let mut turn = None;
    for chunk in &batch.output().chunks {
        if chunk.stream != ProcessStream::Stdout {
            continue;
        }
        for slice in chunk.bytes.chunks(8192) {
            ensure(
                decoder
                    .retained_bytes()
                    .checked_add(8192 * 64)
                    .is_some_and(|n| n <= RESERVE),
            )?;
            let frames = decoder.push(slice).map_err(persist)?;
            let metadata = frames
                .capacity()
                .checked_mul(std::mem::size_of::<Vec<u8>>())
                .and_then(|n| n.checked_add(decoder.retained_bytes()))
                .ok_or_else(|| invalid(INVALID))?;
            let held = frames
                .iter()
                .try_fold(metadata, |n, f| n.checked_add(f.capacity()))
                .ok_or_else(|| invalid(INVALID))?;
            for bytes in &frames {
                ensure(bytes.len() <= 256 * 1024)?;
                ordinal = ordinal.checked_add(1).ok_or_else(|| invalid(INVALID))?;
                let value = budget::parse(
                    bytes,
                    held.checked_add(bytes.len())
                        .ok_or_else(|| invalid(INVALID))?,
                )
                .map_err(|e| invalid(&e))?;
                ensure(value.is_object())?;
                let (count, unresolved) =
                    inspect_frame(&value, session, &mut turn).map_err(|e| invalid(&e))?;
                if ordinal == selected {
                    ensure(effect < count)?;
                    return Ok((
                        source_uuid(batch, ordinal, effect, bytes)?,
                        value,
                        bytes.clone(),
                    ));
                }
                ensure(!unresolved)?;
            }
        }
    }
    Err(invalid(
        "The selected complete native frame is unavailable.",
    ))
}
pub(super) fn matching_input(
    request: &AppendChatEvidence,
    value: &Value,
    correlation: (u64, u64, Uuid),
) -> Result<()> {
    ensure(request.command_id == correlation.2 && request.observations.len() == 1)?;
    let item = &request.observations[0];
    let hash = Sha256::digest(
        format!(
            "codeswitch-chat-evidence-v1:retained-native-output-child:{}",
            correlation.2
        )
        .as_bytes(),
    );
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    ensure(
        item.event_id == Uuid::from_bytes(bytes)
            && item.source_event_id.as_deref() == Some(correlation.2.to_string().as_str())
            && !item.normalized_pre_redacted,
    )?;
    if correlation.1 == 0 {
        let summary: String = value
            .get("method")
            .or_else(|| value.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("response")
            .chars()
            .take(256)
            .collect();
        ensure(
            matches!(&item.data,ChatEvidenceData::ProviderObservation{name,summary:actual} if name=="providerProtocol" && actual==&summary),
        )?;
        ensure(
            matches!(&item.raw,RawChatEvidenceInput::Captured{value:actual,pre_redacted:false} if actual==value),
        )
    } else {
        ensure(value["params"]["item"]["type"] == "agentMessage")?;
        ensure(
            matches!(&item.data,ChatEvidenceData::AssistantMessage{text,complete:true} if Some(text.as_str())==value["params"]["item"]["text"].as_str()),
        )?;
        ensure(matches!(
            &item.raw,
            RawChatEvidenceInput::Unavailable { .. }
        ))
    }
}
impl CoordinatorService {
    /// Freeze actual native frame/effect provenance and the exact receipt tuple
    /// before any child write. Tool/request effects still require their consumer.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_ordinary_history_output_child_source(
        &self,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        batch: &NativeOrdinaryOutputBatch,
        prepared: &crate::ordinary_history::PreparedOrdinaryHistoryUpdate,
        request: &AppendChatEvidence,
        observation: &NativeOrdinarySendObservation,
        frame_ordinal: u64,
        effect_ordinal: u64,
    ) -> Result<NativeOrdinaryOutputChildSource> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let (run, native_session, _) = self
            .ordinary_output_source_with_dispatch(&gate, session, owner, batch)?
            .ok_or_else(|| invalid("Original input is incomplete."))?;
        ensure(
            prepared.identity() == owner.identity()
                && request.identity.project_id == owner.identity().project_id
                && request.identity.conversation_id == owner.identity().conversation_id
                && request.identity.turn_id == owner.identity().turn_id
                && request.identity.originating_request_id == owner.identity().request_id
                && request.identity.run_id == Some(run)
                && request.identity.provider == Provider::Codex
                && request.identity.native_session_id.as_deref() == Some(native_session.as_str()),
        )?;
        crate::chat_evidence::validate_request(request)?;
        let input_digest = digest(request)?;
        let (source, value, _bytes) = frame(batch, &native_session, frame_ordinal, effect_ordinal)?;
        let correlation = (frame_ordinal, effect_ordinal, source);
        matching_input(request, &value, correlation)?;
        Ok(NativeOrdinaryOutputChildSource {
            batch: NativeOrdinaryOutputBatch {
                retained: Arc::clone(&batch.retained),
            },
            correlation,
            publication: prepared.publication_id(),
            input_digest,
            observation: observation.prepared_output_allocation(
                owner,
                batch,
                if effect_ordinal == 0 {
                    None
                } else {
                    value["params"]["item"]["text"].as_str()
                },
            )?,
        })
    }
    /// Read only, including on duplicate calls. Crossed children from the same
    /// batch fail their frozen tuple before any completion consumer can use it.
    #[allow(clippy::too_many_arguments)]
    pub fn observe_ordinary_history_output_child_source(
        &self,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        source: &NativeOrdinaryOutputChildSource,
        prepared: &crate::ordinary_history::PreparedOrdinaryHistoryUpdate,
        request: &AppendChatEvidence,
        observation: &NativeOrdinarySendObservation,
    ) -> Result<()> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.observe_output_child_source_with_dispatch(
            &gate,
            session,
            owner,
            source,
            prepared,
            request,
            observation,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn observe_output_child_source_with_dispatch(
        &self,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        source: &NativeOrdinaryOutputChildSource,
        prepared: &crate::ordinary_history::PreparedOrdinaryHistoryUpdate,
        request: &AppendChatEvidence,
        observation: &NativeOrdinarySendObservation,
    ) -> Result<()> {
        ensure(
            source.publication == prepared.publication_id()
                && source.input_digest == digest(request)?,
        )?;
        observation.completed_output_allocation(owner, &source.batch, source.observation)?;
        self.observe_output_receipts_with_dispatch(
            gate,
            session,
            owner,
            &source.batch,
            prepared,
            request,
            observation,
        )
    }
}
fn identifier(value: &Value) -> ParseResult<&str> {
    let id = value.as_str().ok_or(INVALID)?;
    checked(!id.is_empty() && id.len() <= 1024)?;
    Ok(id)
}
/// Fixed correlated first-turn reply and notification identities. Merely seeing
/// an item cannot adopt its turn. Unknown requests remain explicit blockers.
fn inspect_frame(
    value: &Value,
    session: &str,
    turn: &mut Option<String>,
) -> ParseResult<(u64, bool)> {
    let Some(method) = value.get("method") else {
        checked(value["id"] == 4 && value.get("error").is_none() && value.get("result").is_some())?;
        let id = identifier(&value["result"]["turn"]["id"])?;
        checked(turn.as_deref().is_none_or(|old| old == id))?;
        *turn = Some(id.into());
        return Ok((1, false));
    };
    let method = identifier(method)?;
    let p = &value["params"];
    checked(p["threadId"].as_str() == Some(session))?;
    if method == "turn/started" {
        let id = identifier(&p["turn"]["id"])?;
        checked(turn.as_deref().is_none_or(|old| old == id))?;
        *turn = Some(id.into());
    } else {
        let id = if method == "turn/completed" {
            &p["turn"]["id"]
        } else {
            &p["turnId"]
        };
        checked(turn.as_deref().is_some_and(|old| id.as_str() == Some(old)))?;
    }
    if value.get("id").is_some() {
        return Ok((1, true));
    }
    match method {
        "item/completed" => {
            identifier(&p["item"]["id"])?;
            let kind = identifier(&p["item"]["type"])?;
            Ok((
                if matches!(kind, "agentMessage" | "commandExecution" | "fileChange") {
                    2
                } else {
                    1
                },
                kind != "agentMessage",
            ))
        }
        "turn/started"
        | "item/agentMessage/delta"
        | "thread/tokenUsage/updated"
        | "turn/completed" => Ok((1, false)),
        // Started tools, resolved requests and unknown methods need their exact
        // native request/effect consumer before this batch can progress.
        _ => Ok((1, true)),
    }
}
