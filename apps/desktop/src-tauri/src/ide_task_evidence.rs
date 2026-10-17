//! Native task control and observation routing. Request replies stay on the
//! reader thread; Store writes and private ACK delivery use a separate consumer.
use super::*;
use codeswitch_orchestrator::native_process_evidence::{
    AppendNativeProcessObservation, NativeProcessData, NativeProcessKind, NativeProcessReceipt,
    NativeTaskDefinition, PrepareNativeProcess,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskStartRequest {
    pub request_id: Uuid,
    pub session_id: Uuid,
    pub binding: WorkingCopyBinding,
    pub expected_project_id: Uuid,
    pub expected_project_revision: u64,
    pub task_id: String,
    pub version: String,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskStartView {
    pub task_run_id: Uuid,
    pub receipt: NativeProcessReceipt,
    pub persistence: &'static str,
    pub duplicate: bool,
    pub execution_available: bool,
}
#[derive(Clone)]
pub(super) struct TaskDelivery {
    request_id: Uuid,
    task_id: String,
    version: String,
    project_revision: u64,
    receipt: NativeProcessReceipt,
    terminal_retained: bool,
    ack_pending: bool,
    pending_ack: Option<TaskAck>,
}
#[derive(Clone, PartialEq, Eq)]
struct TaskAck {
    run_id: Uuid,
    event_id: Uuid,
    sequence: u64,
}
impl TaskAck {
    fn wire(&self) -> serde_json::Value {
        serde_json::json!({"control":"taskAckV1","runId":self.run_id,"eventId":self.event_id,"sequence":self.sequence})
    }
}
impl TaskDelivery {
    fn view(&self, duplicate: bool) -> TaskStartView {
        TaskStartView {
            task_run_id: self.receipt.process_run_id,
            receipt: self.receipt.clone(),
            persistence: if self.ack_pending {
                "pending"
            } else {
                "retained"
            },
            duplicate,
            execution_available: false,
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TaskDefinition {
    id: String,
    label: String,
    command: String,
    args: Vec<String>,
    preview: String,
    version: String,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct TaskFrame {
    control: String,
    run_id: Uuid,
    event_id: Uuid,
    sequence: u64,
    observed_at_ms: u64,
    data: NativeProcessData,
}

pub(super) fn renderer_payload_allowed(value: &serde_json::Value) -> bool {
    value
        .get("method")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|method| method != "taskStart" && !method.starts_with("_native"))
}
pub(super) fn pending(service: &Service, error: impl std::fmt::Display) {
    if let Ok(mut state) = service.task_delivery.lock() {
        if let Some(state) = state.as_mut() {
            // A retained terminal observation needs an exact undelivered ACK,
            // not a late transport error, to make its metadata pending again.
            if !state.terminal_retained || state.pending_ack.is_some() {
                state.ack_pending = true;
            }
        }
    }
    if let Ok(mut message) = service.error.lock() {
        *message = Some(format!(
            "Task metadata remains pending: {}",
            codeswitch_storage::redact_text(&error.to_string())
        ));
    }
}
fn pending_frame(service: &Service, frame: &TaskFrame, error: impl std::fmt::Display) {
    let Ok(mut state) = service.task_delivery.lock() else {
        return;
    };
    let Some(state) = state
        .as_mut()
        .filter(|state| state.receipt.process_run_id == frame.run_id)
    else {
        return;
    };
    // Recovery may have ACKed this event while its earlier failed write was
    // returning. A late failure cannot re-dirty that event or a newer frame.
    let already_retained = frame
        .sequence
        .checked_add(2)
        .is_some_and(|revision| state.receipt.revision >= revision);
    let same_pending = state.pending_ack.as_ref().is_some_and(|ack| {
        ack.run_id == frame.run_id
            && ack.event_id == frame.event_id
            && ack.sequence == frame.sequence
    });
    if already_retained && !same_pending {
        return;
    }
    if state.terminal_retained && state.pending_ack.is_none() {
        return;
    }
    state.ack_pending = true;
    if let Ok(mut message) = service.error.lock() {
        *message = Some(format!(
            "Task metadata delivery was interrupted: {}",
            codeswitch_storage::redact_text(&error.to_string())
        ));
    }
}

fn terminal(data: &NativeProcessData) -> bool {
    matches!(
        data,
        NativeProcessData::LeaderExited { .. }
            | NativeProcessData::SpawnFailed { .. }
            | NativeProcessData::LaunchNotStarted { .. }
    )
}

pub(super) fn start_task(
    service: &Arc<Service>,
    backend: &Backend,
    request: TaskStartRequest,
) -> Result<TaskStartView, String> {
    if request.request_id.is_nil()
        || service.mode != "tools"
        || service.id != request.session_id
        || service.binding != request.binding
        || service.core_instance != backend.session.instance()
        || service.core_generation != backend.session.generation()
    {
        return Err("Task requires its original native tools service".into());
    }
    if let Some(original) = recover_original_task(service, backend, &request)? {
        return Ok(original);
    }
    let _start = service
        .task_start_gate
        .lock()
        .map_err(|_| "Task launch is unavailable")?;
    // Another original request may have been retained while this caller waited.
    if let Some(original) = recover_original_task(service, backend, &request)? {
        return Ok(original);
    }
    {
        let current = service
            .task_delivery
            .lock()
            .map_err(|_| "Task metadata unavailable")?;
        if current
            .as_ref()
            .is_some_and(|current| current.ack_pending || !current.terminal_retained)
        {
            return Err(
                "A task is active or has pending evidence. Inspect it before another launch."
                    .into(),
            );
        }
    }
    service.original.before_effect(true)?;
    let scope = Scope {
        expected_project_id: request.expected_project_id,
        expected_project_revision: request.expected_project_revision,
        working_copy: Some(request.binding.clone()),
    };
    let root = backend.resolve(&scope)?.root;
    let definition:TaskDefinition=serde_json::from_value(service.request(serde_json::json!({"method":"_nativeTaskPrepare","taskId":request.task_id,"version":request.version}))?).map_err(err)?;
    if definition.id != request.task_id
        || definition.version != request.version
        || definition.label.len() > 4096
        || definition.preview.len() > 32768
    {
        return Err("Task definition did not match the reviewed request".into());
    }
    let prepared = backend
        .service
        .prepare_native_process(
            &backend.session,
            &PrepareNativeProcess {
                request_id: request.request_id,
                project_id: request.expected_project_id,
                original_project_revision: request.expected_project_revision,
                binding: request.binding,
                kind: NativeProcessKind::NamedTask,
                canonical_cwd: root.to_str().ok_or("Task cwd must be UTF-8")?.into(),
                program: definition.command,
                args: definition.args,
                definition: Some(NativeTaskDefinition {
                    task_id: request.task_id.clone(),
                    version: request.version.clone(),
                }),
                native_service_session_id: Some(service.id),
            },
        )
        .map_err(err)?;
    if prepared.receipt.duplicate {
        return Err(format!(
            "Task request already names retained process {} and cannot execute again.",
            prepared.receipt.process_run_id
        ));
    }
    let mut delivery = TaskDelivery {
        request_id: request.request_id,
        task_id: request.task_id.clone(),
        version: request.version.clone(),
        project_revision: request.expected_project_revision,
        receipt: prepared.receipt,
        terminal_retained: false,
        ack_pending: true,
        pending_ack: None,
    };
    *service
        .task_delivery
        .lock()
        .map_err(|_| "Task metadata unavailable")? = Some(delivery.clone());
    let launch = AppendNativeProcessObservation {
        event_id: Uuid::new_v4(),
        project_id: request.expected_project_id,
        process_run_id: delivery.receipt.process_run_id,
        expected_revision: delivery.receipt.revision,
        observed_at_ms: terminal_timestamp_ms()?,
        data: NativeProcessData::LaunchIssued,
    };
    delivery.receipt = backend
        .service
        .append_native_launcher_observation(&backend.session, &launch)
        .map_err(err)?;
    *service
        .task_delivery
        .lock()
        .map_err(|_| "Task metadata unavailable")? = Some(delivery.clone());
    // No Store or reply-map lock is held while waiting for the host response.
    let reply=service.request(serde_json::json!({"method":"_nativeTaskStart","taskId":request.task_id,"version":request.version,"taskRunId":delivery.receipt.process_run_id}))?;
    if reply["taskRunId"].as_str() != Some(delivery.receipt.process_run_id.to_string().as_str())
        || reply["started"] != true
    {
        return Err("Task launch response identity is uncertain; inspect retained evidence".into());
    }
    service
        .task_delivery
        .lock()
        .map_err(|_| "Task metadata unavailable")?
        .as_ref()
        .map(|s| s.view(false))
        .ok_or_else(|| "Task metadata unavailable".into())
}

fn recover_original_task(
    service: &Service,
    backend: &Backend,
    request: &TaskStartRequest,
) -> Result<Option<TaskStartView>, String> {
    let retained = backend
        .service
        .inspect_native_process_request(
            &backend.session,
            request.expected_project_id,
            request.request_id,
        )
        .map_err(err)?;
    let Some((history, live_owner_matches)) = retained else {
        if service
            .task_delivery
            .lock()
            .map_err(|_| "Task metadata unavailable")?
            .as_ref()
            .is_some_and(|current| current.request_id == request.request_id)
        {
            return Err(
                "Original task metadata is unavailable; this request cannot launch again".into(),
            );
        }
        return Ok(None);
    };
    let descriptor = &history.intent.descriptor;
    if !live_owner_matches
        || descriptor.kind != NativeProcessKind::NamedTask
        || descriptor.binding != request.binding
        || descriptor.original_project_revision != request.expected_project_revision
        || descriptor.native_service_session_id != Some(request.session_id)
        || descriptor.definition.as_ref().is_none_or(|definition| {
            definition.task_id != request.task_id || definition.version != request.version
        })
    {
        return Err("Task request does not match its retained original owner and input; inspect history without replay".into());
    }
    let original = service
        .task_delivery
        .lock()
        .map_err(|_| "Task metadata unavailable")?
        .as_ref()
        .filter(|current| {
            current.request_id == request.request_id
                && current.receipt.process_run_id == history.intent.process_run_id
                && current.task_id == request.task_id
                && current.version == request.version
                && current.project_revision == request.expected_project_revision
        })
        .cloned()
        .ok_or_else(|| {
            format!(
                "Task request already names retained process {} and cannot execute again.",
                history.intent.process_run_id
            )
        })?;
    if original.ack_pending
        && service.original.before_effect(true).is_ok()
        && !service.stop.load(Ordering::SeqCst)
        && !service.done.load(Ordering::SeqCst)
    {
        // A duplicate terminal frame can arrive after its first ACK already
        // emptied the host queue. Retry the exact retained ACK locally first.
        // A host pending=0 status alone never settles native delivery state.
        retry_pending_ack(service, request.request_id, history.intent.process_run_id)?;
        let needs_redrive = service
            .task_delivery
            .lock()
            .map_err(|_| "Task metadata unavailable")?
            .as_ref()
            .is_some_and(|current| current.request_id == request.request_id && current.ack_pending);
        if needs_redrive {
            let reply = service.request(serde_json::json!({"method":"_nativeTaskEvidenceRetry","taskRunId":history.intent.process_run_id}))?;
            if reply["runId"].as_str() != Some(history.intent.process_run_id.to_string().as_str())
                || reply["pending"].as_u64().is_none_or(|count| {
                    count
                        > codeswitch_orchestrator::native_process_evidence::MAX_OBSERVATIONS as u64
                })
                || !reply["exhausted"].is_boolean()
                || !reply["retransmitted"].is_boolean()
            {
                return Err(
                    "Original task metadata retry response is invalid; inspect retained history"
                        .into(),
                );
            }
        }
    }
    let current = service
        .task_delivery
        .lock()
        .map_err(|_| "Task metadata unavailable")?;
    Ok(Some(
        current
            .as_ref()
            .filter(|current| current.request_id == request.request_id)
            .unwrap_or(&original)
            .view(true),
    ))
}

pub(super) fn consume(
    service: Weak<Service>,
    coordinator: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    receiver: mpsc::Receiver<TaskFrame>,
) {
    while let Ok(frame) = receiver.recv() {
        let Some(service) = service.upgrade() else {
            break;
        };
        if let Err(error) = retain_and_ack(&service, &coordinator, &session, frame.clone()) {
            pending_frame(&service, &frame, error);
        }
    }
    // A closed private control stream cannot later deliver authoritative task
    // metadata. Retain uncertainty, never infer a child result or settlement.
    let Some(service) = service.upgrade() else {
        return;
    };
    let current = service.task_delivery.lock().ok().and_then(|s| s.clone());
    if let Some(current) = current.filter(|s| !s.terminal_retained) {
        pending(&service, "The original task service control stream closed");
        if current.receipt.revision >= 2 {
            if let Ok(observed_at_ms) = terminal_timestamp_ms() {
                let input=AppendNativeProcessObservation{event_id:Uuid::new_v4(),project_id:service.binding.project_id,process_run_id:current.receipt.process_run_id,expected_revision:current.receipt.revision,observed_at_ms,data:NativeProcessData::ObservationUnknown{detail:"Original native task service control stream closed before a retained terminal observation".into()}};
                if service.original.before_effect(false).is_ok() {
                    let _ = coordinator.append_native_launcher_observation(&session, &input);
                }
            }
        }
    }
}
fn retain_and_ack(
    service: &Service,
    coordinator: &CoordinatorService,
    session: &CoreSession,
    frame: TaskFrame,
) -> Result<(), String> {
    if frame.control != "taskObservationV1"
        || frame.event_id.is_nil()
        || !(1..=4).contains(&frame.sequence)
        || matches!(frame.data, NativeProcessData::LaunchIssued)
    {
        return Err("Invalid task metadata control frame".into());
    }
    let current = service
        .task_delivery
        .lock()
        .map_err(|_| "Task metadata unavailable")?
        .clone()
        .ok_or("No native task owns this observation")?;
    if frame.run_id != current.receipt.process_run_id {
        return Err("Task metadata belongs to a different native run".into());
    }
    service.original.before_effect(false)?;
    let receipt = coordinator
        .append_packaged_task_observation(
            session,
            service.id,
            &service.binding,
            &AppendNativeProcessObservation {
                event_id: frame.event_id,
                project_id: service.binding.project_id,
                process_run_id: frame.run_id,
                expected_revision: frame.sequence + 1,
                observed_at_ms: frame.observed_at_ms,
                data: frame.data.clone(),
            },
        )
        .map_err(err)?;
    {
        let mut state = service
            .task_delivery
            .lock()
            .map_err(|_| "Task metadata unavailable")?;
        let state = state
            .as_mut()
            .filter(|s| s.receipt.process_run_id == frame.run_id)
            .ok_or("Task owner changed")?;
        if receipt.revision >= state.receipt.revision {
            state.receipt = receipt.clone();
            state.terminal_retained = terminal(&frame.data);
        }
        state.ack_pending = true;
        state.pending_ack = Some(TaskAck {
            run_id: frame.run_id,
            event_id: frame.event_id,
            sequence: frame.sequence,
        });
    }
    if terminal(&frame.data) {
        // The independent registry retains both actual handles before private
        // process ACK. Its Store pages and queue result never hold TaskDelivery
        // or delay foreground acknowledgement/new task admission.
        // Optional capacity/error is an omission; it cannot delay private ACK.
        let _optional_review = service.original.review_enqueues.submit(
            &service.original.backend,
            service.original.resources.clone(),
            Arc::clone(&service.original.stop),
            &receipt,
        );
    }
    // This bounded write never waits for an ACK or response, and holds no Store,
    // task-state, or request-reply lock. A lost ACK yields an exact host retry.
    deliver_ack(
        service,
        &TaskAck {
            run_id: frame.run_id,
            event_id: frame.event_id,
            sequence: frame.sequence,
        },
    )
}
fn retry_pending_ack(service: &Service, request_id: Uuid, run_id: Uuid) -> Result<(), String> {
    let ack = service
        .task_delivery
        .lock()
        .map_err(|_| "Task metadata unavailable")?
        .as_ref()
        .filter(|current| {
            current.request_id == request_id && current.receipt.process_run_id == run_id
        })
        .ok_or("Original task metadata owner changed; inspect retained history")?
        .pending_ack
        .clone();
    if let Some(ack) = ack {
        deliver_ack(service, &ack)?;
    }
    Ok(())
}
fn deliver_ack(service: &Service, ack: &TaskAck) -> Result<(), String> {
    write_ack(service, &ack.wire())?;
    if let Ok(mut state) = service.task_delivery.lock() {
        if let Some(state) = state.as_mut().filter(|state| {
            state.receipt.process_run_id == ack.run_id && state.pending_ack.as_ref() == Some(ack)
        }) {
            state.pending_ack = None;
            state.ack_pending = false;
        }
    }
    Ok(())
}

fn write_ack(service: &Service, value: &serde_json::Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(value).map_err(err)?;
    bytes.push(b'\n');
    let deadline = Instant::now() + Duration::from_millis(500);
    let mut input = loop {
        match service.input.try_lock() {
            Ok(input) => break input,
            Err(std::sync::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10))
            }
            _ => return Err("Task acknowledgment input is unavailable".into()),
        }
    };
    let input = input.as_mut().ok_or("Original task input is closed")?;
    let mut offset = 0;
    while offset < bytes.len() {
        if Instant::now() >= deadline {
            return Err("Task acknowledgment delivery is pending".into());
        }
        // Fixed original metadata ACK only; no positive process request.
        service.original.before_effect(false)?;
        match input.write(&bytes[offset..]) {
            Ok(0) => return Err("Task control stream closed".into()),
            Ok(n) => offset += n,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.kind() == std::io::ErrorKind::Interrupted =>
            {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(error) => return Err(err(error)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ide_workspace::tests::Fixture;

    #[test]
    fn duplicate_terminal_ack_failure_recovers_original_ack_with_empty_host_queue() {
        let fixture = Fixture::new();
        std::fs::create_dir(fixture.root.join(".vscode")).unwrap();
        std::fs::write(fixture.root.join(".vscode/tasks.json"), serde_json::to_vec(&serde_json::json!({"tasks":[{
            "type":"process", "label":"ack-proof", "command":"/bin/sh", "args":["-c", "printf x >> ack-task-count; exit 7"]
        }]})).unwrap()).unwrap();
        let broker = IdeServiceBroker::default();
        let view = broker
            .start(
                fixture.backend(),
                ServiceStart {
                    scope: fixture.scope.clone(),
                    mode: "tools".into(),
                },
                super::super::tests::resources(),
            )
            .unwrap();
        let service = broker.service(view.session_id, &view.binding).unwrap();
        let language = broker
            .start(
                fixture.backend(),
                ServiceStart {
                    scope: fixture.scope.clone(),
                    mode: "language".into(),
                },
                super::super::tests::resources(),
            )
            .unwrap();
        let definitions = broker
            .service(language.session_id, &language.binding)
            .unwrap()
            .request(serde_json::json!({"method":"tasks"}))
            .unwrap();
        let version = definitions[0]["version"].as_str().unwrap().to_owned();
        let request_id = Uuid::new_v4();
        let request = || TaskStartRequest {
            request_id,
            session_id: view.session_id,
            binding: view.binding.clone(),
            expected_project_id: fixture.scope.expected_project_id,
            expected_project_revision: fixture.scope.expected_project_revision,
            task_id: "task:ack-proof".into(),
            version: version.clone(),
        };
        let started = start_task(&service, &fixture.backend, request()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(7);
        let history = loop {
            let history = fixture
                .backend
                .service
                .native_process_history(
                    &fixture.backend.session,
                    fixture.scope.expected_project_id,
                    started.task_run_id,
                )
                .unwrap();
            let retained = service
                .task_delivery
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|current| current.terminal_retained && !current.ack_pending);
            if history.phase == "leaderExited" && retained {
                break history;
            }
            assert!(Instant::now() < deadline, "Task evidence did not settle");
            std::thread::sleep(Duration::from_millis(25));
        };
        let empty = service.request(serde_json::json!({"method":"_nativeTaskEvidenceRetry", "taskRunId":started.task_run_id})).unwrap();
        assert_eq!(empty["pending"], 0);
        let original = history.observations.last().unwrap();
        let duplicate = TaskFrame {
            control: "taskObservationV1".into(),
            run_id: started.task_run_id,
            event_id: original.event_id,
            sequence: original.sequence - 1,
            observed_at_ms: original.observed_at_ms,
            data: original.data.clone(),
        };
        // The exact terminal frame was already ACKed. Simulate a queued duplicate
        // whose redundant ACK is temporarily blocked by the private control pipe.
        let input = service.input.lock().unwrap();
        let (failed_send, failed_receive) = mpsc::channel();
        let (publish_send, publish_receive) = mpsc::channel();
        let failing_service = Arc::clone(&service);
        let coordinator = Arc::clone(&fixture.backend.service);
        let session = Arc::clone(&fixture.backend.session);
        let worker = std::thread::spawn(move || {
            let failure =
                retain_and_ack(&failing_service, &coordinator, &session, duplicate.clone())
                    .unwrap_err();
            failed_send.send(()).unwrap();
            publish_receive.recv().unwrap();
            pending_frame(&failing_service, &duplicate, failure);
        });
        failed_receive.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(input);
        let pending = service
            .task_delivery
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .clone();
        assert!(pending.ack_pending && pending.terminal_retained);
        assert_eq!(
            pending.pending_ack.as_ref().unwrap().event_id,
            original.event_id
        );
        let empty = service.request(serde_json::json!({"method":"_nativeTaskEvidenceRetry", "taskRunId":started.task_run_id})).unwrap();
        assert_eq!(empty["pending"], 0);
        let recovered = start_task(&service, &fixture.backend, request()).unwrap();
        assert!(recovered.duplicate);
        assert_eq!(recovered.persistence, "retained");
        assert_eq!(recovered.task_run_id, started.task_run_id);
        // Release the old failure only after exact recovery succeeded. It must
        // not restore pending=true after the immutable ACK owner was cleared.
        publish_send.send(()).unwrap();
        worker.join().unwrap();
        let current = service
            .task_delivery
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .clone();
        assert!(!current.ack_pending && current.pending_ack.is_none());
        let after = fixture
            .backend
            .service
            .native_process_history(
                &fixture.backend.session,
                fixture.scope.expected_project_id,
                started.task_run_id,
            )
            .unwrap();
        assert_eq!(after.receipt.revision, history.receipt.revision);
        assert_eq!(after.observations.len(), history.observations.len());
        assert_eq!(
            after.observations.last().unwrap().event_id,
            original.event_id
        );
        assert_eq!(
            std::fs::read_to_string(fixture.root.join("ack-task-count")).unwrap(),
            "x"
        );
        broker.shutdown();
    }
}
