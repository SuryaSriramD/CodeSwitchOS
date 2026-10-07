//! Shared bounded observation of live and closing Codex protocol streams.
//! Final drain retains evidence but cannot dispatch tools or control replies.
use super::*;

#[derive(Default)]
pub(super) struct CodexStream {
    pub(super) queue: VecDeque<Frame>,
    pub(super) decoder: JsonLineDecoder,
    pub(super) pending: BTreeMap<String, NativeRequest>,
    messages: BTreeMap<String, (String, Instant, usize)>,
    pub(super) thread_id: Option<String>,
    pub(super) turn_id: Option<String>,
    account: String,
    pub(super) completed: bool,
    pub(super) stopped: bool,
    pub(super) failed: bool,
    pub(super) failure_class: Option<FailureClass>,
    pub(super) error: Option<String>,
    pub(super) stderr: Vec<u8>,
    pub(super) interrupt_at: Option<Instant>,
    pub(super) interrupt_requested: bool,
    pub(super) interrupt_acknowledged: bool,
    pub(super) interrupt_rejection: Option<String>,
    pub(super) terminal_turn: bool,
    // One terminal object, bounded by the existing maximum native frame size.
    terminal_completion: Option<Value>,
    pub(super) premature_completion: bool,
    pub(super) commands: codex_stop::Commands,
    pub(super) cleanup: Option<codex_stop::Cleanup>,
    pub(super) boundary: bool,
    pub(super) pending_steer: Option<(u64, Uuid, String)>,
    pub(super) steering_disabled: bool,
}

pub(super) struct CodexContext<'a> {
    pub(super) root: &'a Path,
    pub(super) prompt: &'a str,
    pub(super) native: Option<&'a NativeSession>,
    pub(super) settings: &'a super::super::models::ModelSettings,
    pub(super) profile: &'a ExecutionProfile,
    pub(super) stop: &'a AtomicBool,
}

impl CodexStream {
    pub(super) fn observe(
        &mut self,
        chunk: codeswitch_providers::runner::OutputChunk,
        context: &CodexContext<'_>,
        finalizing: bool,
        effect: &mut impl FnMut(Effect) -> Result<()>,
        project_tool: &mut impl FnMut(&str, &Value) -> Result<Value>,
    ) -> Result<()> {
        let CodexContext {
            root,
            prompt,
            native,
            settings,
            profile,
            stop,
        } = context;
        if chunk.stream == ProcessStream::Stderr {
            if self.stderr.len() < 8192 {
                self.stderr.extend_from_slice(
                    &chunk.bytes[..chunk.bytes.len().min(8192 - self.stderr.len())],
                );
            }
            return Ok(());
        }
        for bytes in self
            .decoder
            .push(&chunk.bytes)
            .map_err(|_| "Provider progress exceeded its frame limit")?
        {
            let v: Value =
                serde_json::from_slice(&bytes).map_err(|_| "Provider progress was malformed")?;
            // Exclude raw account/config/bootstrap bodies from evidence.
            if !(v.get("method").is_none()
                && matches!(v.get("id").and_then(Value::as_u64), Some(1 | 2 | 5 | 6)))
                && v.get("method").and_then(Value::as_str) != Some("account/updated")
            {
                let source = v
                    .pointer("/params/item/id")
                    .or_else(|| v.pointer("/params/itemId"))
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty() && id.len() <= 1024)
                    .map(str::to_owned);
                effect(Effect::ProtocolObservation {
                    source_event_id: source,
                    value: v.clone(),
                })?;
            }

            if v.get("method").is_none() {
                if self
                    .pending_steer
                    .as_ref()
                    .is_some_and(|(id, _, _)| v["id"].as_u64() == Some(*id))
                {
                    let (_, manifest_id, expected) =
                        self.pending_steer.take().expect("matched steering receipt");
                    if v.get("error").is_some() {
                        self.steering_disabled = true;
                        effect(Effect::Event(DemoEventKind::Status,"A shared project update is waiting for the next turn because the current input boundary closed.".into()))?;
                    } else {
                        if v.pointer("/result/turnId").and_then(Value::as_str)
                            != Some(expected.as_str())
                        {
                            return Err("Codex acknowledged shared context for another turn".into());
                        }
                        effect(Effect::ContextDelivery {
                            manifest_id,
                            acknowledged: true,
                        })?;
                    }
                    continue;
                }
                if self.interrupt_requested
                    && v["id"].as_u64() == Some(9)
                    && v.get("error").is_some()
                {
                    if self.interrupt_acknowledged || self.interrupt_rejection.is_some() {
                        return Err("Codex repeated its interrupt reply".into());
                    }
                    // Normal completion can win the race with Stop.
                    // This reply alone grants nothing: keep draining for
                    // the matching completed turn, command exits and an
                    // empty cleanup listing. Other RPC errors still fail.
                    self.interrupt_rejection = Some(safe(
                        v.pointer("/error/message")
                            .and_then(Value::as_str)
                            .unwrap_or("Codex rejected the interrupt request")
                            .as_bytes(),
                        MAX_EVENT_TEXT,
                    ));
                    continue;
                }
                if let Some(message) = v.pointer("/error/message").and_then(Value::as_str) {
                    self.failure_class = Some(classify_codex_failure(&v["error"]));
                    return Err(safe(message.as_bytes(), MAX_EVENT_TEXT));
                }
                if let Some(drain) = self
                    .cleanup
                    .as_mut()
                    .filter(|drain| drain.expects(&v["id"]))
                {
                    drain.response(&v["id"], &v["result"], &self.commands)?;
                    continue;
                }
                if finalizing && matches!(v.get("id").and_then(Value::as_u64), Some(1..=3)) {
                    return Err("Provider returned a startup reply after its input closed.".into());
                }
                match v.get("id").and_then(Value::as_u64) {
                    Some(1) => {
                        self.queue
                            .push_back(frame(json!({"method":"initialized"}), false, None));
                        self.queue.push_back(frame(
                            json!({"id":2,"method":"account/read","params":{"refreshToken":false}}),
                            false,
                            None,
                        ));
                    }
                    Some(2) => {
                        let a = &v["result"]["account"];
                        if a["type"] != "chatgpt" {
                            return Err("Sign in to Codex with your ChatGPT account. This conversation does not switch to API billing.".into());
                        }
                        self.account = account_hash(&json!({"type":a["type"],"email":a["email"]}));
                        if profile
                            .expected_account
                            .as_deref()
                            .is_some_and(|expected| expected != self.account)
                        {
                            return Err(
                                "The target account changed after handoff verification".into()
                            );
                        }
                        if let Some(n) = native {
                            n.validate(ChatProvider::Codex, root, &self.account)?;
                        }
                        let mut params = json!({"cwd":root,"modelProvider":"openai","approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":"workspace-write","config":{"sandbox_workspace_write.network_access":false}});
                        profile.codex_thread(&mut params);
                        if let Some(model) = &settings.model {
                            params["model"] = json!(model);
                        }
                        if let Some(effort) = &settings.effort {
                            params["config"]["model_reasoning_effort"] = json!(effort);
                        }
                        if let Some(n) = native {
                            params["threadId"] = json!(n.id);
                        } else {
                            params["dynamicTools"] = profile.dynamic_tools();
                        }
                        self.queue.push_back(frame(json!({"id":3,"method":if native.is_some(){"thread/resume"}else{"thread/start"},"params":params}), false, None));
                    }
                    Some(3) => {
                        let id = v
                            .pointer("/result/thread/id")
                            .and_then(Value::as_str)
                            .ok_or("Codex did not return its session identity")?
                            .to_owned();
                        if native.is_some_and(|n| n.id != id) {
                            return Err("Codex resumed a different conversation".into());
                        }
                        effect(Effect::Session(
                            NativeSession::new(
                                id.clone(),
                                ChatProvider::Codex,
                                root,
                                self.account.clone(),
                            )?
                            .with_model(v.pointer("/result/model").and_then(Value::as_str))?,
                        ))?;
                        effect(Effect::Settings {
                            model: observed_setting(v.pointer("/result/model"))?,
                            effort: observed_setting(v.pointer("/result/reasoningEffort"))?,
                        })?;
                        self.thread_id = Some(id.clone());
                        let mut params = json!({"threadId":id,"cwd":root,"approvalPolicy":"on-request","approvalsReviewer":"user","sandboxPolicy":{"type":"workspaceWrite","writableRoots":[root],"networkAccess":false,"excludeTmpdirEnvVar":false,"excludeSlashTmp":false},"input":[{"type":"text","text":prompt}]});
                        if let Some(model) = &settings.model {
                            params["model"] = json!(model);
                        }
                        profile.codex_turn(&mut params);
                        if let Some(effort) = &settings.effort {
                            params["effort"] = json!(effort);
                        }
                        self.queue.push_back(frame(
                            json!({"id":4,"method":"turn/start","params":params}),
                            true,
                            None,
                        ));
                    }
                    Some(4) => {
                        let id = v
                            .pointer("/result/turn/id")
                            .and_then(Value::as_str)
                            .ok_or("Codex did not acknowledge its turn")?;
                        valid_id(id)?;
                        if self
                            .turn_id
                            .as_deref()
                            .is_some_and(|expected| expected != id)
                        {
                            return Err("Provider started another turn unexpectedly".into());
                        }
                        self.turn_id = Some(id.into());
                        effect(Effect::Delivered(true))?;
                    }
                    Some(9) if self.interrupt_requested => {
                        if self.interrupt_acknowledged || self.interrupt_rejection.is_some() {
                            return Err("Codex repeated its interrupt reply".into());
                        }
                        self.interrupt_acknowledged = true;
                    }
                    _ => return Err("Codex returned an unexpected response identity".into()),
                }
                continue;
            }
            let method = v["method"].as_str().ok_or("Provider method is invalid")?;
            let p = &v["params"];
            if finalizing {
                let turn_identity = match method {
                    "turn/started" | "turn/completed" => Some(p.pointer("/turn/id")),
                    "item/started"
                    | "item/completed"
                    | "item/agentMessage/delta"
                    | "thread/tokenUsage/updated" => Some(p.get("turnId")),
                    _ => None,
                };
                if let Some(observed_turn) = turn_identity {
                    if self.thread_id.is_none()
                        || self.turn_id.is_none()
                        || p["threadId"].as_str() != self.thread_id.as_deref()
                        || observed_turn.and_then(Value::as_str) != self.turn_id.as_deref()
                    {
                        return Err("Final provider evidence does not match the original conversation and turn.".into());
                    }
                }
                if (v.get("id").is_some() || method == "serverRequest/resolved")
                    && (self.thread_id.is_none()
                        || p["threadId"].as_str() != self.thread_id.as_deref())
                {
                    return Err(
                        "Final provider request evidence has no matching original conversation."
                            .into(),
                    );
                }
            }
            if let Some(request_id) = v.get("id") {
                if !request_id.is_string() && !request_id.is_number() {
                    return Err("Provider request identity is invalid".into());
                }
                if p["threadId"].as_str() != self.thread_id.as_deref()
                    || p["turnId"].as_str() != self.turn_id.as_deref()
                    || bytes.len() > 32 * 1024
                {
                    return Err("Provider request does not match this live turn".into());
                }
                let stop_requested = stop.load(Ordering::Acquire);
                let accepting_actions =
                    !finalizing && !self.terminal_turn && !self.stopped && !stop_requested;
                if !accepting_actions {
                    self.stopped |= stop_requested;
                    return Err(if finalizing {
                        "Provider requested an action after its input closed. The request was retained without dispatch."
                    } else if self.stopped {
                        "Provider requested an action after Stop. The request was retained without dispatch."
                    } else {
                        "Provider requested an action after its terminal outcome. The request was retained without dispatch."
                    }.into());
                }
                if method == "item/tool/call" {
                    let name = p["tool"].as_str().ok_or("Provider tool has no name")?;
                    let result = if p.get("namespace").is_some_and(|n| !n.is_null()) {
                        Err("Unsupported project tool namespace".into())
                    } else {
                        let mut arguments = p["arguments"].clone();
                        if !profile.tool_allowed(name) {
                            return Err(
                                "The provider requested a tool outside the admitted profile".into(),
                            );
                        }
                        if name == "propose_parallel_tasks" {
                            if let Some(args) = arguments.as_object_mut() {
                                args.insert(
                                    "_nativeRequestId".into(),
                                    Value::String(
                                        serde_json::to_string(request_id)
                                            .map_err(|_| "Invalid native request identity")?,
                                    ),
                                );
                            }
                        }
                        project_tool(name, &arguments)
                    };
                    let (mut success, mut text) = match result {
                        Ok(value) => (
                            true,
                            serde_json::to_string(&value)
                                .map_err(|_| "Project context could not be encoded")?,
                        ),
                        Err(error) => (false, error),
                    };
                    if text.len() > 64 * 1024 {
                        success = false;
                        text="Project context page exceeds the response limit. Request fewer entries using read_context.".into();
                    }
                    self.queue.push_back(frame(json!({"id":request_id,"result":{"success":success,"contentItems":[{"type":"inputText","text":text}]}}),false,None));
                    continue;
                }
                if self.pending.len() >= 64 {
                    return Err("Provider requested too many pending decisions".into());
                }
                if profile.verifier
                    || (profile.deny_commands && method == "item/commandExecution/requestApproval")
                    || (profile.deny_file_writes && method == "item/fileChange/requestApproval")
                {
                    self.queue.push_back(frame(
                        json!({"id":request_id,"result":{"decision":"decline"}}),
                        false,
                        None,
                    ));
                    continue;
                }
                let kind = match method {
                    "item/commandExecution/requestApproval" => "command",
                    "item/fileChange/requestApproval" => "file",
                    "item/tool/requestUserInput" => "questions",
                    _ => {
                        self.queue.push_back(frame(json!({"id":request_id,"error":{"code":-32601,"message":"This client does not support this request"}}), false, None));
                        continue;
                    }
                };
                if self.pending.values().any(|r| r.wire_id == *request_id) {
                    return Err("Provider repeated a pending request".into());
                }
                let questions: Vec<InputQuestion> = if kind == "questions" {
                    let q: Vec<InputQuestion> = serde_json::from_value(p["questions"].clone())
                        .map_err(|_| "Provider questions are invalid")?;
                    validate_input_questions(&q)
                        .map_err(|_| "Provider questions exceed supported limits")?;
                    if q.iter().any(|q| q.is_secret) {
                        return Err("This provider requested a secret answer; answer through its own trusted flow.".into());
                    }
                    q
                } else {
                    vec![]
                };
                let text = if kind == "questions" {
                    "Answer to continue".into()
                } else {
                    let raw = serde_json::to_string_pretty(p)
                        .map_err(|_| "Provider request details are unavailable")?;
                    if raw.len() > MAX_EVENT_TEXT {
                        return Err("Provider permission details exceed the review limit".into());
                    }
                    safe(raw.as_bytes(), MAX_EVENT_TEXT)
                };
                let id = Uuid::new_v4().to_string();
                effect(Effect::Request(PendingRequest {
                    id: id.clone(),
                    kind: kind.into(),
                    text,
                    questions,
                    state: RequestState::Awaiting,
                    response: None,
                    command_id: None,
                }))?;
                self.pending.insert(
                    id.clone(),
                    NativeRequest {
                        wire_id: request_id.clone(),
                        app_id: id,
                        approval: kind != "questions",
                    },
                );
                continue;
            }
            if let Some(id) = p.get("threadId").and_then(Value::as_str) {
                if self
                    .thread_id
                    .as_deref()
                    .is_some_and(|expected| expected != id)
                {
                    return Err("Provider event belongs to another conversation".into());
                }
            }
            if let Some(id) = p.get("turnId").and_then(Value::as_str) {
                if self
                    .turn_id
                    .as_deref()
                    .is_some_and(|expected| expected != id)
                {
                    return Err("Provider event belongs to another turn".into());
                }
            }
            if matches!(method, "item/started" | "item/completed")
                && (p["threadId"].as_str() != self.thread_id.as_deref()
                    || p["turnId"].as_str() != self.turn_id.as_deref())
            {
                return Err(
                    "Provider item is missing its live conversation or turn identity".into(),
                );
            }
            match method {
                "turn/started" => {
                    if let Some(id) = p.pointer("/turn/id").and_then(Value::as_str) {
                        valid_id(id)?;
                        if self
                            .turn_id
                            .as_deref()
                            .is_some_and(|expected| expected != id)
                        {
                            return Err("Provider started another turn unexpectedly".into());
                        }
                        self.turn_id = Some(id.into());
                    }
                }
                "item/agentMessage/delta" => {
                    let id = p["itemId"]
                        .as_str()
                        .ok_or("Streamed message identity is missing")?;
                    valid_id(id)?;
                    let delta = p["delta"].as_str().ok_or("Streamed message is invalid")?;
                    if !self.messages.contains_key(id) && self.messages.len() >= 16 {
                        return Err("Too many concurrent streamed messages".into());
                    }
                    let message = self
                        .messages
                        .entry(id.into())
                        .or_insert_with(|| (String::new(), Instant::now(), 0));
                    if message.0.len() + delta.len() > 256 * 1024 {
                        return Err("Streamed message exceeded its size limit".into());
                    }
                    message.0.push_str(delta);
                    if message.0.len() - message.2 >= 256
                        || message.1.elapsed() >= Duration::from_millis(100)
                    {
                        effect(Effect::StreamMessage {
                            id: id.into(),
                            text: message.0.clone(),
                            complete: false,
                        })?;
                        message.1 = Instant::now();
                        message.2 = message.0.len();
                    }
                }
                "item/completed" => {
                    self.boundary = true;
                    let item = &p["item"];
                    match item["type"].as_str() {
                        Some("agentMessage") => {
                            if let Some(text) = item["text"].as_str() {
                                if let Some(id) = item["id"].as_str() {
                                    self.messages.remove(id);
                                    effect(Effect::StreamMessage {
                                        id: id.into(),
                                        text: text.into(),
                                        complete: true,
                                    })?;
                                } else {
                                    effect(Effect::Event(DemoEventKind::Message, text.into()))?;
                                }
                            }
                        }
                        Some("commandExecution") => {
                            self.commands.finish(item)?;
                            effect(Effect::CommandCompleted {
                                command: item["command"].as_str().unwrap_or("Command").into(),
                                output: item["aggregatedOutput"].as_str().unwrap_or("").into(),
                                exit_code: item["exitCode"].as_i64(),
                            })?;
                        }
                        Some("fileChange") => {
                            let paths = item["changes"]
                                .as_array()
                                .map(|a| {
                                    a.iter()
                                        .filter_map(|v| v["path"].as_str())
                                        .filter_map(|p| relative_changed_path(root, p))
                                        .take(64)
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default();
                            let text = if paths.is_empty() {
                                "Provider reported file changes; no in-project paths were available.".into()
                            } else {
                                paths.join("\n")
                            };
                            effect(Effect::FilesChanged { text, paths })?;
                        }
                        _ => {}
                    }
                }
                "item/started" => {
                    if p["item"]["type"] == "commandExecution" {
                        self.commands.start(&p["item"])?;
                        effect(Effect::Event(
                            DemoEventKind::Status,
                            format!(
                                "Running {}",
                                p["item"]["command"].as_str().unwrap_or("a command")
                            ),
                        ))?;
                    }
                }
                "thread/tokenUsage/updated" => {
                    let u = &p["tokenUsage"]["last"];
                    if let (Some(input), Some(output)) =
                        (u["inputTokens"].as_u64(), u["outputTokens"].as_u64())
                    {
                        effect(Effect::Usage(DemoUsage {
                            input_tokens: input,
                            output_tokens: output,
                            cached_input_tokens: u["cachedInputTokens"].as_u64().unwrap_or(0),
                        }))?;
                    }
                }
                "serverRequest/resolved" => {
                    let id = self
                        .pending
                        .iter()
                        .find(|(_, r)| r.wire_id == p["requestId"])
                        .map(|(id, _)| id.clone());
                    if let Some(id) = id {
                        cancel_codex_reply(&mut self.queue, &id)?;
                        self.pending.remove(&id);
                        effect(Effect::Resolved(id))?;
                    }
                }
                "turn/completed" => {
                    if p.pointer("/turn/id").and_then(Value::as_str) != self.turn_id.as_deref() {
                        return Err("Codex completed an unexpected turn".into());
                    }
                    if self
                        .terminal_completion
                        .as_ref()
                        .is_some_and(|prior| prior != &p["turn"])
                    {
                        return Err("Codex changed the original turn's terminal outcome.".into());
                    }
                    if !matches!(
                        p["turn"]["status"].as_str(),
                        Some("completed" | "interrupted" | "failed")
                    ) {
                        return Err("Codex returned an invalid terminal turn status.".into());
                    }
                    self.terminal_completion = Some(p["turn"].clone());
                    self.terminal_turn = true;
                    match p["turn"]["status"].as_str() {
                        Some("completed") => self.completed = true,
                        Some("interrupted") => {
                            self.stopped = true;
                            self.interrupt_at.get_or_insert_with(Instant::now);
                        }
                        _ => {
                            self.failed = true;
                            self.failure_class = Some(classify_codex_failure(&p["turn"]["error"]));
                            self.error = Some(
                                p.pointer("/turn/error/message")
                                    .and_then(Value::as_str)
                                    .unwrap_or("Codex could not finish this turn")
                                    .into(),
                            );
                        }
                    }
                }
                "error" => {
                    let message = p
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("Codex reported an error")
                        .to_owned();
                    if finalizing || self.terminal_turn {
                        return Err(message);
                    }
                    self.error = Some(message);
                }
                "account/updated" if self.thread_id.is_some() => {
                    return Err("The provider account changed during this response".into())
                }
                _ => {}
            }
        }
        Ok(())
    }
}
