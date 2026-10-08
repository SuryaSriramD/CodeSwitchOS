//! Explicit conversation navigation through the existing saved plan selection.
//! The actual background job retains its lock and request permit after a lost reply.
use super::{DesktopRuntime, DesktopState};
use codeswitch_orchestrator::{
    conversations::{
        ConversationCatalogView, ConversationListRequest, ConversationReceipt, ConversationRequest,
    },
    execution::CoreSession,
    service::CoordinatorService,
};
use serde::Serialize;
#[cfg(test)]
use std::fs::File;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, OnceLock,
};
use tauri::State;

const FAILED: &str = "Conversation records could not be verified. Refresh the project or recover the original request.";
const BUSY: &str =
    "A conversation request is still finishing. Recover its saved outcome before retrying.";
const INTERRUPTED: &str =
    "The conversation reply was interrupted. Recover the original request before starting another.";
const REQUEST_BYTES: usize = 64 * 1024;
const RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_SAFE_INTEGER: u64 = (1u64 << 53) - 1;
static ACTIVE: OnceLock<Arc<AtomicBool>> = OnceLock::new();

struct Permit(Arc<AtomicBool>);
impl Permit {
    fn acquire(active: &Arc<AtomicBool>) -> Result<Self, String> {
        active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| BUSY.to_string())?;
        Ok(Self(Arc::clone(active)))
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

// Fields drop in this order: database/session handles, then original application
// lock, then the permit allowing the next receipt read or mutation.
struct Job {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    _application_lock: crate::application_lock::ApplicationLockLease,
    _permit: Permit,
}
impl Job {
    fn prepare(runtime: Arc<Mutex<DesktopRuntime>>, permit: Permit) -> Result<Self, String> {
        let held = runtime.lock().map_err(|_| FAILED)?;
        Ok(Self {
            service: Arc::clone(&held.service),
            session: Arc::clone(&held.execution_session),
            _application_lock: held._application_lock.try_clone().map_err(|_| FAILED)?,
            _permit: permit,
        })
    }
    fn execute<T: Serialize>(
        self,
        operation: impl FnOnce(&CoordinatorService, &CoreSession) -> codeswitch_orchestrator::Result<T>,
    ) -> Result<T, String> {
        let response = operation(&self.service, &self.session).map_err(|_| FAILED)?;
        checked_json(&response, RESPONSE_BYTES)?;
        Ok(response)
    }
}

// Streaming validation bounds serialized bytes and prevents silently rounded
// u64 revisions in JavaScript without allocating another response-sized buffer.
fn checked_json(value: &impl Serialize, limit: usize) -> Result<(), String> {
    struct Sink {
        used: usize,
        limit: usize,
        string: bool,
        escape: bool,
        number: Option<u64>,
    }
    impl std::io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let invalid = || std::io::Error::other("conversation serialization bound");
            self.used = self
                .used
                .checked_add(bytes.len())
                .filter(|n| *n <= self.limit)
                .ok_or_else(invalid)?;
            for &byte in bytes {
                if self.string {
                    if self.escape {
                        self.escape = false;
                    } else if byte == b'\\' {
                        self.escape = true;
                    } else if byte == b'"' {
                        self.string = false;
                    }
                } else if byte.is_ascii_digit() {
                    let number = self
                        .number
                        .unwrap_or(0)
                        .checked_mul(10)
                        .and_then(|n| n.checked_add(u64::from(byte - b'0')))
                        .filter(|n| *n <= MAX_SAFE_INTEGER)
                        .ok_or_else(invalid)?;
                    self.number = Some(number);
                } else {
                    if matches!(byte, b'-' | b'.' | b'+')
                        || (self.number.is_some() && matches!(byte, b'e' | b'E'))
                    {
                        return Err(invalid());
                    }
                    self.number = None;
                    self.string = byte == b'"';
                }
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(
        Sink {
            used: 0,
            limit,
            string: false,
            escape: false,
            number: None,
        },
        value,
    )
    .map_err(|_| FAILED.to_string())
}

async fn run<T: Serialize + Send + 'static>(
    state: State<'_, DesktopState>,
    operation: impl FnOnce(&CoordinatorService, &CoreSession) -> codeswitch_orchestrator::Result<T>
        + Send
        + 'static,
) -> Result<T, String> {
    let permit = Permit::acquire(ACTIVE.get_or_init(|| Arc::new(AtomicBool::new(false))))?;
    let job = Job::prepare(state.startup.runtime()?, permit)?;
    tauri::async_runtime::spawn_blocking(move || job.execute(operation))
        .await
        .map_err(|_| INTERRUPTED.to_string())?
}

#[tauri::command]
pub async fn get_conversation_catalog(
    state: State<'_, DesktopState>,
    request: ConversationListRequest,
) -> Result<ConversationCatalogView, String> {
    checked_json(&request, REQUEST_BYTES)?;
    run(state, move |service, session| {
        service.conversation_catalog(session, &request)
    })
    .await
}

#[tauri::command]
pub async fn change_conversation(
    state: State<'_, DesktopState>,
    request: ConversationRequest,
) -> Result<ConversationReceipt, String> {
    checked_json(&request, REQUEST_BYTES)?;
    run(state, move |service, session| {
        service.change_conversation(session, &request)
    })
    .await
}

#[tauri::command]
pub async fn get_conversation_receipt(
    state: State<'_, DesktopState>,
    request: ConversationRequest,
) -> Result<Option<ConversationReceipt>, String> {
    checked_json(&request, REQUEST_BYTES)?;
    run(state, move |service, session| {
        service.conversation_receipt(session, &request)
    })
    .await
}

#[cfg(test)]
#[path = "conversations_tests.rs"]
mod tests;
