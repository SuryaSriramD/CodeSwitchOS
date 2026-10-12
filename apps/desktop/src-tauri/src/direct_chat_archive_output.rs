//! Retained, bounded observation of one genuine native output batch. Each
//! complete frame/effect keeps its ordinal until the existing original child
//! save and authenticated reload finish. No protocol action or batch ACK lives
//! here; partial frames and unresolved requests retain the original raw batch.
use super::*;
use codeswitch_orchestrator::ordinary_history::{
    NativeOrdinaryOutputBatch, OrdinaryStartupCleanup,
};
use codeswitch_providers::{runner::ProcessStream, JsonLineDecoder};
use std::collections::VecDeque;

pub(super) const RESERVE: usize = 1024 * 1024;
const MAX_FRAME: usize = 256 * 1024;
const SLICE: usize = 8192;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Progress {
    Inspecting,
    Child,
    Held,
}

pub(super) struct Parser {
    pub(super) batch: NativeOrdinaryOutputBatch,
    pub(super) run: Uuid,
    pub(super) session: String,
    root: PathBuf,
    decoder: JsonLineDecoder,
    frames: VecDeque<Vec<u8>>,
    chunk: usize,
    offset: usize,
    frame: u64,
    effect: u64,
    turn: Option<String>,
    interrupted: bool,
}
impl Parser {
    pub(super) fn new(
        batch: NativeOrdinaryOutputBatch,
        run: Uuid,
        session: String,
        root: PathBuf,
    ) -> Result<Self> {
        checked(!run.is_nil() && !session.is_empty() && session.len() <= 1024)?;
        Ok(Self {
            batch,
            run,
            session,
            root,
            decoder: JsonLineDecoder::default(),
            frames: VecDeque::new(),
            chunk: 0,
            offset: 0,
            frame: 1,
            effect: 0,
            turn: None,
            interrupted: false,
        })
    }
    fn charge(&self) -> Result<usize> {
        let n = self
            .frames
            .iter()
            .try_fold(self.decoder.retained_bytes(), |n, f| {
                n.checked_add(f.capacity())
            })
            .ok_or(INVALID)?;
        let n = n
            .checked_add(
                self.frames
                    .capacity()
                    .checked_mul(std::mem::size_of::<Vec<u8>>())
                    .ok_or(INVALID)?,
            )
            .and_then(|n| n.checked_add(self.session.capacity()))
            .and_then(|n| n.checked_add(self.root.capacity()))
            .and_then(|n| n.checked_add(self.turn.as_ref().map_or(0, String::capacity)))
            .and_then(|n| n.checked_add(std::mem::size_of::<Self>()))
            .ok_or(INVALID)?;
        checked(n <= RESERVE / 2)?;
        Ok(n)
    }
    pub(super) fn correlation(&self) -> Result<(u64, u64, Uuid)> {
        checked(!self.interrupted && !self.frames.is_empty())?;
        let mut hash = Sha256::new();
        hash.update(b"CodeSwitchOS/original-output-child/v1\0");
        hash.update(serde_json::to_vec(self.batch.original()).map_err(|e| e.to_string())?);
        hash.update(self.batch.sequence().to_be_bytes());
        hash.update(self.frame.to_be_bytes());
        hash.update(self.effect.to_be_bytes());
        hash.update(self.frames.front().ok_or(INVALID)?);
        let digest = hash.finalize();
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&digest[..16]);
        bytes[6] = (bytes[6] & 15) | 0x80;
        bytes[8] = (bytes[8] & 63) | 0x80;
        Ok((self.frame, self.effect, Uuid::from_bytes(bytes)))
    }
    /// No cursor changes past a pending effect. Up to one small input slice is
    /// framed per call; parser errors permanently retain this original batch.
    pub(super) fn next(&mut self) -> Result<(Progress, Option<Effect>)> {
        if self.interrupted {
            return Err("Original output parsing requires recovery".into());
        }
        let result = self.next_inner();
        if result.is_err() {
            self.interrupted = true;
        }
        result
    }
    fn next_inner(&mut self) -> Result<(Progress, Option<Effect>)> {
        if self.frames.is_empty() {
            if let Some(chunk) = self.batch.output().chunks.get(self.chunk) {
                if chunk.stream == ProcessStream::Stderr {
                    self.chunk += 1;
                    self.offset = 0;
                    return Ok((Progress::Inspecting, None));
                }
                // The existing decoder may allocate one Vec per tiny line plus
                // both temporary/retained frame queues. Reserve their worst
                // slice expansion before letting it allocate.
                checked(
                    self.charge()?
                        .checked_add(SLICE * 64)
                        .is_some_and(|n| n <= RESERVE),
                )?;
                let end = self.offset.saturating_add(SLICE).min(chunk.bytes.len());
                let frames = self
                    .decoder
                    .push(&chunk.bytes[self.offset..end])
                    .map_err(|_| "Original provider frame is invalid or oversized")?;
                self.frames.extend(frames);
                if self.decoder.pending_bytes() > MAX_FRAME
                    || self.frames.iter().any(|f| f.len() > MAX_FRAME)
                {
                    return Err("Original provider frame exceeds the retained child limit".into());
                }
                self.offset = end;
                if end == chunk.bytes.len() {
                    self.chunk += 1;
                    self.offset = 0;
                }
                self.charge()?;
                if self.frames.is_empty() {
                    return Ok((Progress::Inspecting, None));
                }
            } else {
                // Carry is retained. Even complete capture is not permission to
                // release the batch or infer that provider effects settled.
                if self.decoder.pending_bytes() > 0
                    && matches!(
                        self.batch.output().cleanup,
                        OrdinaryStartupCleanup::Drained {
                            stream_complete: true,
                            ..
                        }
                    )
                {
                    return Err("Original provider stream ended within a frame".into());
                }
                return Ok((Progress::Held, None));
            }
        }
        let value = budget::parse(self.frames.front().ok_or(INVALID)?, self.charge()?)?;
        checked(value.is_object())?;
        let (count, unresolved) = inspect_frame(&value, &self.session, &mut self.turn)?;
        if self.effect >= count {
            if unresolved {
                return Err(
                    "Original provider action remains unresolved; the output batch stays held"
                        .into(),
                );
            }
            self.frames.pop_front();
            self.frame = self.frame.checked_add(1).ok_or(INVALID)?;
            self.effect = 0;
            return Ok((Progress::Inspecting, None));
        }
        let effect = if self.effect == 0 {
            Effect::ProtocolObservation {
                source_event_id: Some(self.correlation()?.2.to_string()),
                value,
            }
        } else {
            provider::codex_item::completed(&self.root, &value["params"]["item"]).ok_or(INVALID)?
        };
        Ok((Progress::Child, Some(effect)))
    }
    pub(super) fn complete_child(&mut self, frame: u64, effect: u64, source: Uuid) -> Result<()> {
        checked(self.correlation()? == (frame, effect, source))?;
        self.effect = self.effect.checked_add(1).ok_or(INVALID)?;
        Ok(())
    }
}
fn identifier(value: &Value) -> Result<&str> {
    let id = value.as_str().ok_or(INVALID)?;
    checked(!id.is_empty() && id.len() <= 1024)?;
    Ok(id)
}
/// Fixed correlated first-turn reply and notification identities. Merely seeing
/// an item cannot adopt its turn. Unknown requests remain explicit blockers.
fn inspect_frame(value: &Value, session: &str, turn: &mut Option<String>) -> Result<(u64, bool)> {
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
#[path = "direct_chat_archive_output_budget.rs"]
mod budget;
#[cfg(test)]
#[path = "direct_chat_archive_output_tests.rs"]
mod tests;

// Same bounded decoder used by the fixed native-installed DTO composition.
pub(super) fn decode_native_frame(bytes: &[u8]) -> Result<Value> {
    checked(bytes.len() <= MAX_FRAME)?;
    budget::parse(bytes, 0)
}
