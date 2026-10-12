//! Official Claude Code native conversation transport.
use super::*;

pub fn claude_account(tools: &Tools, program: &Path) -> Result<String> {
    claude_account_with_stop(tools, program, &AtomicBool::new(false))
}

pub fn claude_account_with_stop(
    tools: &Tools,
    program: &Path,
    stop: &AtomicBool,
) -> Result<String> {
    let output = super::super::run_child(
        tools,
        program,
        &tools.home,
        &["auth".into(), "status".into(), "--json".into()],
        Duration::from_secs(8),
        16384,
        stop,
        |_| Ok(()),
    )?;
    let v: Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| "Claude account status was unavailable")?;
    if output.code != Some(0)
        || output.uncertain
        || v["loggedIn"] != true
        || v["authMethod"] != "claude.ai"
        || v["apiProvider"] != "firstParty"
    {
        return Err("Sign in through the official Claude Code app using `claude auth login`, then refresh. This connection does not switch to API billing.".into());
    }
    if v["email"].as_str().is_none_or(str::is_empty) {
        return Err(
            "Claude did not report an account identity. Check its sign-in before continuing."
                .into(),
        );
    }
    Ok(account_hash(
        &json!({"email":v["email"],"orgId":v["orgId"],"authMethod":v["authMethod"]}),
    ))
}

/// Claude Code 2.1.283 replays its normalized user message. A single text
/// block is the same exact input representation as a string, but concatenated,
/// mixed, changed, foreign or prematurely replayed input is not a receipt.
fn exact_input_replay(
    value: &Value,
    input_id: &str,
    session_id: &str,
    prompt: &str,
    fully_written: bool,
) -> Result<bool> {
    codeswitch_providers::ordinary_runtime_owner::exact_claude_input_replay(
        value,
        input_id,
        session_id,
        prompt,
        fully_written,
    )
    .map_err(|error| error.to_string())
}

/// Pinned Claude Code 2.1.283 queued-command metadata. Even a terminal state
/// proves neither exact input receipt, result delivery, tool success nor settlement.
/// Foreign command UUIDs can describe provider-owned control/internal commands.
fn command_lifecycle_event_id<'a>(value: &'a Value, session_id: &str) -> Result<&'a str> {
    let invalid = || "Claude returned invalid command lifecycle metadata".to_owned();
    if value.as_object().is_none_or(|object| object.len() != 5)
        || value["type"] != "command_lifecycle"
        || value["session_id"] != session_id
        || !matches!(
            value["state"].as_str(),
            Some("queued" | "started" | "completed" | "cancelled" | "discarded" | "refused")
        )
    {
        return Err(invalid());
    }
    for field in ["command_uuid", "uuid"] {
        let id = value[field].as_str().ok_or_else(invalid)?;
        if id.len() != 36 || Uuid::parse_str(id).is_err() {
            return Err(invalid());
        }
    }
    value["uuid"].as_str().ok_or_else(invalid)
}

/// Unsupported frames remain rejected. Diagnostic labels expose only bounded
/// protocol identifiers, never the frame body, session, request or credential data.
fn unsupported_progress(value: &Value) -> String {
    fn identifier(value: Option<&Value>) -> &str {
        match value {
            None => "<missing>",
            Some(Value::String(text))
                if !text.is_empty()
                    && text.len() <= 64
                    && text.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-')
                    }) =>
            {
                if codeswitch_storage::screen_bytes(text.as_bytes()).is_err() {
                    "<redacted>"
                } else {
                    text
                }
            }
            Some(Value::String(_)) => "<invalid>",
            Some(_) => "<non-string>",
        }
    }
    format!(
        "Claude returned unsupported progress (type={}; subtype={})",
        identifier(value.get("type")),
        identifier(value.get("subtype")),
    )
}

struct ClaudeRequest {
    wire_id: String,
    input: Value,
    tool_use_id: Option<String>,
    questions: Vec<InputQuestion>,
    approval: bool,
}
fn permission_response(request_id: &str, response: Value) -> Value {
    json!({"type":"control_response","response":{"subtype":"success","request_id":request_id,"response":response}})
}
/// With --replay-user-messages, Claude 2.1.283 also echoes successful host
/// control responses. Only a response fully written by this transport may be
/// recognized as a replay; an echo never grants permission or confirms an effect.
#[derive(Default)]
struct ClaudeControlReplies {
    initialize_written: bool,
    initialize_received: bool,
    interrupt_written: bool,
    interrupt_received: bool,
    sent_responses: BTreeMap<String, String>,
}
#[derive(Debug, PartialEq)]
enum ClaudeControlReply {
    Initialized,
    Interrupted,
    Replayed,
}
impl ClaudeControlReplies {
    fn written(&mut self, bytes: &[u8], init_id: &str, interrupt_id: &str) -> Result<()> {
        let value: Value =
            serde_json::from_slice(bytes).map_err(|_| "Invalid retained Claude host frame")?;
        match value["type"].as_str() {
            Some("control_request") if value["request_id"] == init_id => {
                self.initialize_written = true;
            }
            Some("control_request") if value["request_id"] == interrupt_id => {
                self.interrupt_written = true;
            }
            Some("control_response") => {
                let response = &value["response"];
                let id = response["request_id"]
                    .as_str()
                    .ok_or("Invalid retained Claude response identity")?;
                if id == init_id || id == interrupt_id {
                    return Err("Claude reused a host control request identity".into());
                }
                let digest = account_hash(response);
                if let Some(prior) = self.sent_responses.get(id) {
                    if prior != &digest {
                        return Err(
                            "Claude host response identity was reused with different content"
                                .into(),
                        );
                    }
                } else {
                    if self.sent_responses.len() >= 512 {
                        return Err(
                            "Claude exceeded this turn's retained control response limit".into(),
                        );
                    }
                    self.sent_responses.insert(id.into(), digest);
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn receive(
        &mut self,
        response: &Value,
        init_id: &str,
        interrupt_id: &str,
    ) -> Result<ClaudeControlReply> {
        let id = response["request_id"]
            .as_str()
            .ok_or("Claude control response has no request identity")?;
        if id == init_id {
            if !self.initialize_written
                || self.initialize_received
                || response["subtype"] != "success"
            {
                return Err("Claude initialization was rejected, premature, or repeated".into());
            }
            self.initialize_received = true;
            return Ok(ClaudeControlReply::Initialized);
        }
        if id == interrupt_id {
            if !self.interrupt_written
                || self.interrupt_received
                || response["subtype"] != "success"
            {
                return Err(
                    "Claude interruption response was rejected, premature, or repeated".into(),
                );
            }
            self.interrupt_received = true;
            return Ok(ClaudeControlReply::Interrupted);
        }
        match self.sent_responses.get(id) {
            Some(digest) if digest == &account_hash(response) => Ok(ClaudeControlReply::Replayed),
            Some(_) => Err("Claude replayed changed host response content".into()),
            None => Err(
                "Claude replied to an unknown host request (no fully written matching response)"
                    .into(),
            ),
        }
    }
}
fn questions(input: &Value) -> Result<Vec<InputQuestion>> {
    let raw = input["questions"]
        .as_array()
        .ok_or("Claude returned invalid questions")?;
    let values = raw
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let options = value["options"].as_array().map(|items| {
                items
                    .iter()
                    .map(|item| codeswitch_providers::session::InputQuestionOption {
                        label: item["label"].as_str().unwrap_or_default().into(),
                        description: item["description"].as_str().unwrap_or_default().into(),
                    })
                    .collect()
            });
            InputQuestion {
                id: format!("question-{index}"),
                header: value["header"].as_str().unwrap_or("Question").into(),
                question: value["question"].as_str().unwrap_or_default().into(),
                is_other: true,
                is_secret: false,
                options,
            }
        })
        .collect::<Vec<_>>();
    validate_input_questions(&values)
        .map_err(|_| "Claude's questions exceed the supported review limits")?;
    let unique = values
        .iter()
        .map(|question| question.question.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    if unique.len() != values.len() {
        return Err("Claude returned duplicate question text".into());
    }
    Ok(values)
}
/// In-process SDK MCP server: the CLI transports JSON-RPC, while the host retains
/// project/run authority. No renderer-provided project root or request ID is trusted.
#[derive(Default)]
struct ClaudeMcp {
    calls: BTreeMap<String, (Value, Value)>,
    profile: ExecutionProfile,
}
impl ClaudeMcp {
    fn handle(
        &mut self,
        data: &Value,
        active: bool,
        namespace: &str,
        project_tool: &mut impl FnMut(&str, &Value) -> Result<Value>,
    ) -> Result<Value> {
        let message = &data["message"];
        let rpc_id = message.get("id").cloned().unwrap_or(Value::Null);
        let failure = |code: i32, text: &str| json!({"jsonrpc":"2.0","id":rpc_id,"error":{"code":code,"message":text}});
        if data["server_name"] != "codeswitchos" {
            return Ok(failure(-32601, "Unknown native project server"));
        }
        if !message.is_object()
            || message["jsonrpc"] != "2.0"
            || serde_json::to_vec(message)
                .map_err(|_| "Invalid MCP request")?
                .len()
                > 32 * 1024
        {
            return Ok(failure(
                -32600,
                "Invalid or oversized native project request",
            ));
        }
        let method = message["method"].as_str().unwrap_or_default();
        if rpc_id.is_null() {
            return if matches!(
                method,
                "notifications/initialized" | "notifications/cancelled"
            ) {
                Ok(json!({"jsonrpc":"2.0","result":{}}))
            } else {
                Ok(failure(
                    -32600,
                    "Native project request identity is missing",
                ))
            };
        }
        if !rpc_id.is_string() && !rpc_id.is_i64() && !rpc_id.is_u64() {
            return Ok(failure(-32600, "Invalid native project request identity"));
        }
        let key = serde_json::to_string(&rpc_id).map_err(|_| "Invalid MCP request identity")?;
        if key.len() > 256 {
            return Ok(failure(
                -32600,
                "Native project request identity is too long",
            ));
        }
        if let Some((original, response)) = self.calls.get(&key) {
            if original != message {
                return Err(
                    "Claude reused a native project request identity for different input".into(),
                );
            }
            return Ok(response.clone());
        }
        if self.calls.len() >= 256 {
            return Ok(failure(
                -32000,
                "Native project request limit reached for this turn",
            ));
        }
        let result = match method {
            "initialize" => {
                let requested = message["params"]["protocolVersion"]
                    .as_str()
                    .unwrap_or("2024-11-05");
                let version = if ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"]
                    .contains(&requested)
                {
                    requested
                } else {
                    "2024-11-05"
                };
                json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"codeswitchos","version":"0.1.0"}})
            }
            "ping" => json!({}),
            "tools/list" => {
                let mut definitions = self.profile.dynamic_tools();
                for definition in definitions
                    .as_array_mut()
                    .ok_or("Invalid native tool catalog")?
                {
                    definition
                        .as_object_mut()
                        .ok_or("Invalid native tool definition")?
                        .remove("type");
                }
                json!({"tools":definitions})
            }
            "tools/call" => {
                let name = message["params"]["name"].as_str().unwrap_or_default();
                let mut arguments = message["params"]["arguments"].clone();
                let result = if !active {
                    Err("Native project tools require an active user turn".into())
                } else if !self.profile.tool_allowed(name) {
                    Err("Unknown native project tool".into())
                } else if !arguments.is_object() {
                    Err("Native project arguments must be an object".into())
                } else if arguments.get("_nativeRequestId").is_some() {
                    Err("Native request identity cannot be supplied in tool arguments".into())
                } else {
                    if name == "propose_parallel_tasks" {
                        arguments["_nativeRequestId"] = json!(account_hash(
                            &json!({"nativeSessionTurn":namespace,"mcpRequest":rpc_id})
                        ));
                    }
                    project_tool(name, &arguments)
                };
                let (failed, mut text) = match result {
                    Ok(value) => (
                        false,
                        serde_json::to_string(&value)
                            .map_err(|_| "Native project result could not be encoded")?,
                    ),
                    Err(error) => (true, error),
                };
                if text.len() > 128 * 1024 {
                    text = "Native project result exceeds this turn's result limit; request a smaller context page.".into();
                    json!({"content":[{"type":"text","text":text}],"isError":true})
                } else {
                    json!({"content":[{"type":"text","text":text}],"isError":failed})
                }
            }
            _ => return Ok(failure(-32601, "Unsupported native project method")),
        };
        let response = json!({"jsonrpc":"2.0","id":rpc_id,"result":result});
        self.calls.insert(key, (message.clone(), response.clone()));
        Ok(response)
    }
}
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn run_claude(
    tools: &Tools,
    root: &Path,
    prompt: &str,
    native: Option<&NativeSession>,
    stop: &AtomicBool,
    effect: impl FnMut(Effect) -> Result<()>,
    replies: impl FnMut() -> Result<Vec<(String, RequestReply)>>,
    project_tool: impl FnMut(&str, &Value) -> Result<Value>,
) -> Result<Outcome> {
    run_claude_with_settings(
        tools,
        root,
        prompt,
        native,
        &super::super::models::ModelSettings::default(),
        stop,
        effect,
        replies,
        project_tool,
    )
}
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn run_claude_with_settings(
    tools: &Tools,
    root: &Path,
    prompt: &str,
    native: Option<&NativeSession>,
    settings: &super::super::models::ModelSettings,
    stop: &AtomicBool,
    effect: impl FnMut(Effect) -> Result<()>,
    replies: impl FnMut() -> Result<Vec<(String, RequestReply)>>,
    project_tool: impl FnMut(&str, &Value) -> Result<Value>,
) -> Result<Outcome> {
    run_claude_profile(
        tools,
        root,
        prompt,
        native,
        settings,
        stop,
        effect,
        replies,
        project_tool,
        ExecutionProfile::synthetic_fixture(tools, root, ChatProvider::Claude)?,
    )
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_claude_profile(
    tools: &Tools,
    root: &Path,
    prompt: &str,
    native: Option<&NativeSession>,
    settings: &super::super::models::ModelSettings,
    stop: &AtomicBool,
    mut effect: impl FnMut(Effect) -> Result<()>,
    mut replies: impl FnMut() -> Result<Vec<(String, RequestReply)>>,
    mut project_tool: impl FnMut(&str, &Value) -> Result<Value>,
    profile: ExecutionProfile,
) -> Result<Outcome> {
    profile.check_connection()?;
    let program = ChatProvider::Claude
        .program(tools)
        .ok_or("Claude Code is unavailable")?;
    let account = claude_account(tools, &program)?;
    if profile
        .expected_account
        .as_deref()
        .is_some_and(|expected| expected != account)
    {
        return Err("The target account changed after handoff verification".into());
    }
    if let Some(session) = native {
        session.validate(ChatProvider::Claude, root, &account)?;
    }
    let id = native
        .map(|s| s.id.clone())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let input_id = Uuid::new_v4().to_string();
    let init_id = Uuid::new_v4().to_string();
    let interrupt_id = Uuid::new_v4().to_string();
    let mut args = [
        "--print",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--replay-user-messages",
        "--permission-mode",
        "acceptEdits",
        "--permission-prompts",
        "host",
        "--permission-prompt-tool",
        "stdio",
        "--restricted",
        "--tools",
        "Read,Glob,Grep,Edit,Write,Bash,AskUserQuestion",
        "--allowedTools",
        "mcp__codeswitchos__read_project_activity,mcp__codeswitchos__read_context,mcp__codeswitchos__propose_parallel_tasks",
        "--settings",
        "{\"permissions\":{\"ask\":[\"Bash\"]}}",
        "--safe-mode",
        "--disable-slash-commands",
        "--no-chrome",
        "--setting-sources",
        "",
        "--strict-mcp-config",
        "--mcp-config",
        "{\"mcpServers\":{\"codeswitchos\":{\"type\":\"sdk\",\"name\":\"codeswitchos\"}}}",
        if native.is_some() {
            "--resume"
        } else {
            "--session-id"
        },
        &id,
    ]
    .map(OsString::from)
    .to_vec();
    if let Some(model) = &settings.model {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(effort) = &settings.effort {
        args.extend(["--effort".into(), effort.into()]);
    }
    profile.claude_arguments(&mut args);
    let mut runner =
        OrdinaryRuntimeOwner::spawn_legacy(&profile.command_spec(tools, program, root, args)?)
            .map_err(|_| "Claude could not start")?;
    let mut queue = VecDeque::from([frame(
        json!({"type":"control_request","request_id":init_id,"request":{"subtype":"initialize","hooks":null}}),
        false,
        None,
    )]);
    let mut control_replies = ClaudeControlReplies::default();
    let mut decoder = JsonLineDecoder::default();
    let mut mcp = ClaudeMcp {
        profile: profile.clone(),
        ..ClaudeMcp::default()
    };
    let mcp_namespace = format!("{id}:{input_id}");
    let mut pending = BTreeMap::<String, ClaudeRequest>::new();
    let mut tool_uses = BTreeMap::<String, (String, String)>::new();
    let mut messages = BTreeMap::<String, String>::new();
    let mut current_message = None::<String>;
    let mut initialized = false;
    let mut observed_session = false;
    let mut submitted = false;
    let mut input_fully_written = false;
    let mut acknowledged = false;
    let mut completed = false;
    let mut failed = false;
    let mut stopped = false;
    let mut protocol_ok = true;
    let mut error = None;
    let mut failure_signals = failure::ClaudeSignals::default();
    let mut terminal_failure = None;
    let mut stderr = Vec::new();
    let mut interrupt_at = None;
    let deadline = Instant::now() + tools.timeout;
    let execution = (|| -> Result<()> {
        loop {
            if Instant::now() >= deadline {
                return Err(
                    "Claude response timed out. Review its project changes before continuing."
                        .into(),
                );
            }
            if stop.load(Ordering::Acquire) && interrupt_at.is_none() {
                stopped = true;
                interrupt_at = Some(Instant::now());
                if queue.front().is_some_and(|f| f.offset > 0) {
                    return Err("Claude input was interrupted during a partial write. Its outcome requires review.".into());
                }
                queue.clear();
                if initialized {
                    let mut interrupt = frame(
                        json!({"type":"control_request","request_id":interrupt_id,"request":{"subtype":"interrupt"}}),
                        false,
                        None,
                    );
                    interrupt.cleanup = true;
                    queue.push_back(interrupt);
                } else {
                    break;
                }
            }
            if interrupt_at.is_some_and(|at| at.elapsed() > Duration::from_millis(750)) {
                break;
            }
            if !stopped {
                for (app_id, reply) in replies()? {
                    let Some(request) = pending.get(&app_id) else {
                        effect(Effect::Resolved(app_id))?;
                        continue;
                    };
                    let response = match reply {
                        RequestReply::Approval { decision } => {
                            if decision == ApprovalDecision::ApproveOnce {
                                json!({"behavior":"allow","updatedInput":request.input})
                            } else {
                                json!({"behavior":"deny","message":"The developer declined this request."})
                            }
                        }
                        RequestReply::Questions { answers } => {
                            let mut input = request.input.clone();
                            let mut mapped = serde_json::Map::new();
                            for question in &request.questions {
                                let answer = answers
                                    .get(&question.id)
                                    .ok_or("An answer does not match this Claude request")?;
                                mapped.insert(question.question.clone(), json!(answer));
                            }
                            input["answers"] = Value::Object(mapped);
                            json!({"behavior":"allow","updatedInput":input})
                        }
                    };
                    let denied_control = request.approval && response["behavior"] == "deny";
                    let mut response = frame(
                        permission_response(&request.wire_id, response),
                        false,
                        Some(app_id),
                    );
                    response.cleanup = denied_control;
                    queue.push_back(response);
                }
            }
            if let Some(next) = queue.front_mut() {
                let end = (next.offset + 16 * 1024).min(next.bytes.len());
                match profile.write_input(next.cleanup, stop, || {
                    runner.try_write_legacy(&next.bytes[next.offset..end])
                })? {
                    Ok(0) => return Err("Claude input closed before delivery completed".into()),
                    Ok(count) => {
                        next.offset += count;
                        if next.delivery {
                            submitted = true;
                        }
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => return Err("Claude input delivery could not be confirmed".into()),
                }
                if next.offset == next.bytes.len() {
                    let sent = queue.pop_front().expect("queued frame");
                    control_replies.written(&sent.bytes, &init_id, &interrupt_id)?;
                    if sent.delivery {
                        input_fully_written = true;
                        effect(Effect::Delivered(false))?;
                    }
                    if let Some(request) = sent.request {
                        effect(Effect::RequestWritten(request))?;
                    }
                }
            }
            let exited = runner
                .poll()
                .map_err(|_| "Claude process observation failed")?
                .is_some();
            for chunk in runner.take_stream_chunks() {
                if chunk.stream == ProcessStream::Stderr {
                    if stderr.len() < 8192 {
                        stderr.extend_from_slice(
                            &chunk.bytes[..chunk.bytes.len().min(8192 - stderr.len())],
                        );
                    }
                    continue;
                }
                for bytes in decoder
                    .push(&chunk.bytes)
                    .map_err(|_| "Claude progress exceeded its frame limit")?
                {
                    let value: Value = serde_json::from_slice(&bytes)
                        .map_err(|_| "Claude returned malformed progress")?;

                    if matches!(
                        value.get("type").and_then(Value::as_str),
                        Some("assistant" | "user" | "result" | "stream_event" | "rate_limit_event")
                    ) {
                        let source = value
                            .get("uuid")
                            .or_else(|| value.pointer("/message/id"))
                            .and_then(Value::as_str)
                            .filter(|id| !id.is_empty() && id.len() <= 1024)
                            .map(str::to_owned);
                        effect(Effect::ProtocolObservation {
                            source_event_id: source,
                            value: value.clone(),
                        })?;
                    }

                    if value
                        .get("session_id")
                        .and_then(Value::as_str)
                        .is_some_and(|seen| seen != id)
                    {
                        return Err("Claude progress belongs to a different session".into());
                    }
                    match value["type"].as_str() {
                        Some("command_lifecycle") => {
                            let event_id = command_lifecycle_event_id(&value, &id)?;
                            effect(Effect::ProtocolObservation {
                                source_event_id: Some(event_id.to_owned()),
                                value: value.clone(),
                            })?;
                            // Retention only. Do not derive input acknowledgment,
                            // native session, command results or turn settlement.
                        }
                        Some("control_response") => {
                            match control_replies.receive(
                                &value["response"],
                                &init_id,
                                &interrupt_id,
                            )? {
                                ClaudeControlReply::Initialized => {
                                    initialized = true;
                                    queue.push_back(frame(codeswitch_providers::ordinary_runtime_owner::claude_user_message(&id, &input_id, prompt),true,None));
                                }
                                ClaudeControlReply::Interrupted | ClaudeControlReply::Replayed => {}
                            }
                        }
                        Some("system") if value["subtype"] == "init" => {
                            if !initialized {
                                return Err(
                                    "Claude began before initializing its host transport".into()
                                );
                            }
                            effect(Effect::Session(
                                NativeSession::new(
                                    id.clone(),
                                    ChatProvider::Claude,
                                    root,
                                    account.clone(),
                                )?
                                .with_model(value["model"].as_str())?,
                            ))?;
                            effect(Effect::Settings {
                                model: observed_setting(value.get("model"))?,
                                effort: observed_setting(value.get("effort"))?,
                            })?;
                            observed_session = true;
                        }
                        Some("user") => {
                            if exact_input_replay(
                                &value,
                                &input_id,
                                &id,
                                prompt,
                                input_fully_written,
                            )? && !acknowledged
                            {
                                acknowledged = true;
                                effect(Effect::Delivered(true))?;
                            }
                            if let Some(blocks) = value["message"]["content"].as_array() {
                                for block in blocks {
                                    if block["type"] == "tool_result" {
                                        if let Some(tool_id) = block["tool_use_id"].as_str() {
                                            let matching = pending
                                                .iter()
                                                .filter(|(_, request)| {
                                                    request.tool_use_id.as_deref() == Some(tool_id)
                                                })
                                                .map(|(id, _)| id.clone())
                                                .collect::<Vec<_>>();
                                            for request in matching {
                                                pending.remove(&request);
                                                effect(Effect::Resolved(request))?;
                                            }
                                            if let Some((name, path)) = tool_uses.remove(tool_id) {
                                                if name == "Bash" {
                                                    let output = block["content"]
                                                        .as_str()
                                                        .map(str::to_owned)
                                                        .unwrap_or_else(|| {
                                                            block["content"].to_string()
                                                        });
                                                    effect(Effect::CommandCompleted {
                                                        command: path.clone(),
                                                        output: safe(
                                                            output.as_bytes(),
                                                            MAX_EVENT_TEXT,
                                                        ),
                                                        exit_code: block
                                                            .get("exit_code")
                                                            .and_then(Value::as_i64)
                                                            .or_else(|| {
                                                                block
                                                                    .get("exitCode")
                                                                    .and_then(Value::as_i64)
                                                            }),
                                                    })?;
                                                }
                                                if block["is_error"] != true
                                                    && ["Edit", "Write"].contains(&name.as_str())
                                                {
                                                    if let Some(path) =
                                                        relative_changed_path(root, &path)
                                                    {
                                                        effect(Effect::FilesChanged {
                                                            text: format!("{name}: {path}"),
                                                            paths: vec![path],
                                                        })?;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Some("stream_event") => {
                            let event = &value["event"];
                            match event["type"].as_str() {
                                Some("message_start") => {
                                    let key = event["message"]["id"]
                                        .as_str()
                                        .ok_or("Claude streamed a message without identity")?;
                                    valid_id(key)?;
                                    current_message = Some(key.into());
                                    messages.entry(key.into()).or_default();
                                }
                                Some("content_block_delta")
                                    if event["delta"]["type"] == "text_delta" =>
                                {
                                    let key = current_message.as_ref().ok_or(
                                        "Claude streamed text before its message identity",
                                    )?;
                                    let text =
                                        messages.get_mut(key).ok_or("Unknown Claude message")?;
                                    text.push_str(
                                        event["delta"]["text"]
                                            .as_str()
                                            .ok_or("Invalid Claude text delta")?,
                                    );
                                    if text.len() > MAX_EVENT_TEXT {
                                        return Err(
                                            "Claude response exceeds the display limit".into()
                                        );
                                    }
                                    effect(Effect::StreamMessage {
                                        id: key.clone(),
                                        text: text.clone(),
                                        complete: false,
                                    })?;
                                }
                                _ => {}
                            }
                        }
                        Some("assistant") => {
                            if input_fully_written {
                                failure_signals.assistant(&value, &id);
                            }
                            if let Some(blocks) = value["message"]["content"].as_array() {
                                let text = blocks
                                    .iter()
                                    .filter(|block| block["type"] == "text")
                                    .filter_map(|block| block["text"].as_str())
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                if !text.is_empty() {
                                    let key = value["message"]["id"]
                                        .as_str()
                                        .map(str::to_owned)
                                        .or_else(|| current_message.clone())
                                        .unwrap_or_else(|| Uuid::new_v4().to_string());
                                    valid_id(&key)?;
                                    if text.len() > MAX_EVENT_TEXT {
                                        return Err(
                                            "Claude response exceeds the display limit".into()
                                        );
                                    }
                                    messages.insert(key.clone(), text.clone());
                                    effect(Effect::StreamMessage {
                                        id: key,
                                        text,
                                        complete: true,
                                    })?;
                                }
                                for block in blocks {
                                    if block["type"] == "tool_use" {
                                        let name = block["name"].as_str().unwrap_or("Tool");
                                        let path = block["input"]["file_path"]
                                            .as_str()
                                            .or_else(|| block["input"]["path"].as_str())
                                            .or_else(|| block["input"]["command"].as_str())
                                            .unwrap_or("");
                                        if let Some(tool_id) = block["id"].as_str() {
                                            tool_uses
                                                .insert(tool_id.into(), (name.into(), path.into()));
                                        }
                                        effect(Effect::Event(
                                            DemoEventKind::Status,
                                            format!("{name} {path}"),
                                        ))?;
                                    }
                                }
                            }
                        }
                        Some("control_request") => {
                            if value["request"]["subtype"] == "mcp_message" {
                                let wire_id = value["request_id"]
                                    .as_str()
                                    .ok_or("Claude MCP request identity is missing")?;
                                valid_id(wire_id)?;
                                // Retain the original parsed provider request before
                                // any native project dispatch. Retention failure or
                                // a Stop observed by that callback must fence it.
                                effect(Effect::ProtocolObservation {
                                    source_event_id: Some(wire_id.to_owned()),
                                    value: value.clone(),
                                })?;
                                let response = mcp.handle(
                                    &value["request"],
                                    initialized && submitted && !stopped,
                                    &mcp_namespace,
                                    &mut |name, arguments| {
                                        // Evidence retention in this poll can outlast
                                        // the loop's Stop snapshot. Never dispatch a
                                        // newly observed project effect after Stop.
                                        if stop.load(Ordering::Acquire) {
                                            Err("Original Stop requested before project tool dispatch".into())
                                        } else {
                                            project_tool(name, arguments)
                                        }
                                    },
                                )?;
                                queue.push_back(frame(
                                    permission_response(wire_id, json!({"mcp_response":response})),
                                    false,
                                    None,
                                ));
                                continue;
                            }
                            if !initialized || !submitted {
                                return Err(
                                    "Claude requested tool access before an active user turn"
                                        .into(),
                                );
                            }
                            let wire_id = value["request_id"]
                                .as_str()
                                .ok_or("Claude permission request has no identity")?;
                            valid_id(wire_id)?;
                            if pending.len() >= 8
                                || pending.values().any(|request| request.wire_id == wire_id)
                            {
                                return Err(
                                    "Claude repeated or exceeded pending permission requests"
                                        .into(),
                                );
                            }
                            let data = &value["request"];
                            if data["subtype"] != "can_use_tool" {
                                queue.push_back(frame(permission_response(wire_id,json!({"behavior":"deny","message":"This control request is not supported by CodeSwitchOS."})),false,None));
                                continue;
                            }
                            let name = data["tool_name"]
                                .as_str()
                                .ok_or("Claude requested an unnamed tool")?;
                            let input = &data["input"];
                            if !input.is_object()
                                || serde_json::to_vec(input)
                                    .map_err(|_| "Invalid tool input")?
                                    .len()
                                    > 32 * 1024
                            {
                                return Err("Claude tool details exceed the review limit".into());
                            }
                            if profile.verifier
                                || (profile.deny_commands && name == "Bash")
                                || (profile.deny_file_writes && matches!(name, "Edit" | "Write"))
                            {
                                queue.push_back(frame(permission_response(wire_id,json!({"behavior":"deny","message":"Denied by the retained native execution profile."})),false,None));
                                continue;
                            }
                            let (kind, text, questions) = match name {
                                "AskUserQuestion" => (
                                    "questions",
                                    "Claude needs your input".into(),
                                    questions(input)?,
                                ),
                                "Bash" => (
                                    "command",
                                    input["command"]
                                        .as_str()
                                        .ok_or("Claude requested an invalid command")?
                                        .to_owned(),
                                    vec![],
                                ),
                                "Edit" | "Write" => (
                                    "file",
                                    format!(
                                        "{name}: {}",
                                        serde_json::to_string_pretty(input)
                                            .map_err(|_| "Invalid edit details")?
                                    ),
                                    vec![],
                                ),
                                _ => {
                                    queue.push_back(frame(permission_response(wire_id,json!({"behavior":"deny","message":"This tool is not enabled for the coding session."})),false,None));
                                    continue;
                                }
                            };
                            let app_id = Uuid::new_v4().to_string();
                            effect(Effect::Request(PendingRequest {
                                id: app_id.clone(),
                                kind: kind.into(),
                                text,
                                questions: questions.clone(),
                                state: RequestState::Awaiting,
                                response: None,
                                command_id: None,
                            }))?;
                            pending.insert(
                                app_id,
                                ClaudeRequest {
                                    wire_id: wire_id.into(),
                                    input: input.clone(),
                                    tool_use_id: data["tool_use_id"].as_str().map(str::to_owned),
                                    questions,
                                    approval: kind != "questions",
                                },
                            );
                        }
                        Some("control_cancel_request") => {
                            let wire_id = value["request_id"]
                                .as_str()
                                .ok_or("Claude canceled an unnamed request")?;
                            let ids = pending
                                .iter()
                                .filter(|(_, request)| request.wire_id == wire_id)
                                .map(|(id, _)| id.clone())
                                .collect::<Vec<_>>();
                            for app_id in ids {
                                if queue.iter().any(|frame| {
                                    frame.request.as_ref() == Some(&app_id) && frame.offset > 0
                                }) {
                                    return Err("Claude canceled a partially delivered answer; inspect the turn before retrying".into());
                                }
                                queue.retain(|frame| frame.request.as_ref() != Some(&app_id));
                                pending.remove(&app_id);
                                effect(Effect::Resolved(app_id))?;
                            }
                        }
                        Some("rate_limit_event") => {
                            if input_fully_written {
                                failure_signals.rate_limit(&value, &id);
                            }
                        }
                        Some("result") => {
                            if !input_fully_written || !failure::claude_terminal_scope(&value, &id)
                            {
                                return Err(
                                    "Claude returned a premature or out-of-scope result".into()
                                );
                            }
                            if completed || failed {
                                return Err("Claude repeated its result".into());
                            }
                            failed = value["is_error"] == true || value["subtype"] != "success";
                            completed = !failed;
                            if failed {
                                terminal_failure = Some(failure_signals.result(&value, &id));
                                error = Some(
                                    value["result"]
                                        .as_str()
                                        .map(str::to_owned)
                                        .or_else(|| {
                                            value["errors"].as_array().map(|errors| {
                                                errors
                                                    .iter()
                                                    .filter_map(Value::as_str)
                                                    .collect::<Vec<_>>()
                                                    .join("\n")
                                            })
                                        })
                                        .unwrap_or("Claude could not finish this response".into()),
                                );
                            }
                            let usage = &value["usage"];
                            if let (Some(input), Some(output)) = (
                                usage["input_tokens"].as_u64(),
                                usage["output_tokens"].as_u64(),
                            ) {
                                effect(Effect::Usage(DemoUsage {
                                    input_tokens: input,
                                    output_tokens: output,
                                    cached_input_tokens: usage["cache_read_input_tokens"]
                                        .as_u64()
                                        .unwrap_or(0),
                                }))?;
                            }
                        }
                        Some("system" | "tool_progress" | "tool_use_summary" | "auth_status") => {}
                        _ => return Err(unsupported_progress(&value)),
                    }
                }
            }
            if completed || failed || exited {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    })();
    if let Err(failure) = execution {
        protocol_ok = false;
        error = Some(failure);
    }
    if decoder.finish().is_err() && !stopped {
        protocol_ok = false;
        error.get_or_insert_with(|| "Claude closed an incomplete progress frame".into());
    }
    if submitted && !acknowledged && !stopped {
        protocol_ok = false;
        error.get_or_insert_with(|| "Claude did not acknowledge the exact user input. Its delivery cannot be replayed safely.".into());
    }
    if submitted && !completed && !failed && !stopped {
        protocol_ok = false;
    }
    if submitted && stopped && !control_replies.interrupt_received {
        protocol_ok = false;
        error.get_or_insert_with(|| {
            "Claude did not acknowledge the original interruption. Its outcome requires review."
                .into()
        });
    }
    for app_id in pending.keys() {
        let _ = effect(Effect::Resolved(app_id.clone()));
    }
    runner.close_stdin();
    let cleanup = runner.stop_with_stream(Duration::from_millis(100), &mut |_| Ok(()));
    let settled = (protocol_ok || !submitted)
        && cleanup.is_ok_and(|result| result.stream.is_some_and(|stream| stream.complete));
    if !completed && !stopped && error.is_none() {
        error = Some(format!(
            "Claude ended before completing its response. {}",
            safe(&stderr, 2048)
        ));
    }
    Ok(Outcome {
        completed: completed && observed_session && acknowledged,
        stopped,
        settled,
        submitted,
        launched: true,
        failure_class: failure::outcome(
            completed && observed_session && acknowledged,
            stopped || stop.load(Ordering::Acquire),
            protocol_ok,
            settled,
            terminal_failure,
        ),
        error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, os::unix::fs::PermissionsExt};
    mod stop_write_tests {
        include!("direct_chat_claude_stop_write_tests.rs");
    }
    struct Fixture {
        _dir: tempfile::TempDir,
        root: PathBuf,
        tools: Tools,
    }
    impl Fixture {
        fn new(mode: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("project");
            fs::create_dir(&root).unwrap();
            let root = root.canonicalize().unwrap();
            let bin = dir.path().join(".local/bin");
            fs::create_dir_all(&bin).unwrap();
            let program = bin.join("claude");
            fs::write(
                &program,
                format!("#!/usr/bin/python3\nMODE={mode:?}\n{CLI}"),
            )
            .unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
            let tools = Tools {
                codex: None,
                git: Some("/usr/bin/git".into()),
                home: dir.path().into(),
                path: "/usr/bin:/bin".into(),
                timeout: Duration::from_secs(5),
            };
            Self {
                _dir: dir,
                root,
                tools,
            }
        }
    }
    #[test]
    fn command_lifecycle_requires_the_pinned_bounded_shape_and_session() {
        let session = Uuid::new_v4().to_string();
        let event = Uuid::new_v4().to_string();
        let original = json!({"type":"command_lifecycle","command_uuid":Uuid::new_v4(),"state":"queued","uuid":event,"session_id":session});
        for state in [
            "queued",
            "started",
            "completed",
            "cancelled",
            "discarded",
            "refused",
        ] {
            let mut value = original.clone();
            value["state"] = json!(state);
            assert_eq!(command_lifecycle_event_id(&value, &session).unwrap(), event);
        }
        for (field, value) in [
            ("type", json!("other_lifecycle")),
            ("command_uuid", json!("not-a-uuid")),
            ("command_uuid", Value::Null),
            ("uuid", json!("not-a-uuid")),
            ("uuid", json!("f".repeat(37))),
            ("uuid", json!({"secret":"must not display"})),
            ("session_id", json!(Uuid::new_v4())),
            ("session_id", Value::Null),
            ("state", json!("success")),
            ("state", json!("Completed")),
            ("state", json!(["completed"])),
            ("state", Value::Null),
        ] {
            let mut value2 = original.clone();
            value2[field] = value;
            assert_eq!(
                command_lifecycle_event_id(&value2, &session).unwrap_err(),
                "Claude returned invalid command lifecycle metadata",
                "{field}"
            );
        }
        for field in ["type", "command_uuid", "state", "uuid", "session_id"] {
            let mut missing = original.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(
                command_lifecycle_event_id(&missing, &session).is_err(),
                "missing {field}"
            );
        }
        let mut extended = original;
        extended["content"] = json!("private unexpected extension");
        assert!(command_lifecycle_event_id(&extended, &session).is_err());
    }
    #[test]
    fn command_lifecycle_is_retained_without_replacing_input_or_result_evidence() {
        for mode in [
            "lifecycle-normal",
            "lifecycle-only",
            "lifecycle-no-echo",
            "lifecycle-no-result",
        ] {
            let fixture = Fixture::new(mode);
            let mut lifecycle = 0;
            let mut ack = 0;
            let mut sessions = 0;
            let mut native_commands = 0;
            let result = run_claude(
                &fixture.tools,
                &fixture.root,
                "Exact fixture input",
                None,
                &AtomicBool::new(false),
                |effect| {
                    match effect {
                        Effect::ProtocolObservation {
                            value,
                            source_event_id,
                        } if value["type"] == "command_lifecycle" => {
                            assert_eq!(source_event_id.as_deref(), value["uuid"].as_str());
                            assert_eq!(ack, 0, "early lifecycle metadata cannot acknowledge input");
                            assert_eq!(
                                sessions, 0,
                                "early lifecycle metadata cannot open a session"
                            );
                            lifecycle += 1;
                        }
                        Effect::Delivered(true) => ack += 1,
                        Effect::Session(_) => sessions += 1,
                        Effect::Event(DemoEventKind::Command, _)
                        | Effect::CommandCompleted { .. } => native_commands += 1,
                        _ => {}
                    }
                    Ok(())
                },
                || Ok(vec![]),
                |_, _| Err("Unexpected fixture project tool".into()),
            )
            .unwrap();
            assert_eq!(lifecycle, 4, "{mode}: {:?}", result.error);
            assert_eq!(native_commands, 0, "{mode}");
            if mode == "lifecycle-normal" {
                assert!(result.completed && result.settled, "{:?}", result.error);
                assert_eq!(ack, 1);
                assert_eq!(sessions, 1);
            } else {
                assert!(
                    result.submitted && !result.completed && !result.settled,
                    "{mode}: {:?}",
                    result.error
                );
                assert_eq!(ack, if mode == "lifecycle-no-result" { 1 } else { 0 });
                assert_eq!(sessions, if mode == "lifecycle-only" { 0 } else { 1 });
            }
        }
    }
    #[test]
    fn invalid_command_lifecycle_never_acknowledges_or_qualifies_the_turn() {
        for mode in ["lifecycle-wrong-session", "lifecycle-bad-state"] {
            let fixture = Fixture::new(mode);
            let mut observations = 0;
            let mut grants = 0;
            let result = run_claude(
                &fixture.tools,
                &fixture.root,
                "Exact fixture input",
                None,
                &AtomicBool::new(false),
                |effect| {
                    if matches!(effect, Effect::ProtocolObservation { .. }) {
                        observations += 1;
                    }
                    if matches!(
                        effect,
                        Effect::Delivered(true)
                            | Effect::Session(_)
                            | Effect::Event(DemoEventKind::Command, _)
                            | Effect::CommandCompleted { .. }
                    ) {
                        grants += 1;
                    }
                    Ok(())
                },
                || Ok(vec![]),
                |_, _| Err("Unexpected fixture project tool".into()),
            )
            .unwrap();
            assert!(
                result.submitted && !result.completed && !result.settled,
                "{mode}: {:?}",
                result.error
            );
            assert_eq!(observations, 0);
            assert_eq!(grants, 0);
            assert_eq!(
                result.error.as_deref(),
                Some(if mode == "lifecycle-wrong-session" {
                    "Claude progress belongs to a different session"
                } else {
                    "Claude returned invalid command lifecycle metadata"
                })
            );
        }
    }
    #[test]
    fn unsupported_progress_diagnostic_exposes_only_bounded_protocol_identifiers() {
        let secret = "PRIVATE_BODY_MUST_NOT_APPEAR";
        let frame = json!({
            "type":"command_lifecycle", "subtype":"phase.A-2_test",
            "session_id":secret, "request_id":secret, "uuid":secret,
            "message":{"content":secret}, "credentials":{"token":secret},
            "unknown_field":secret,
        });
        let diagnostic = unsupported_progress(&frame);
        assert_eq!(
            diagnostic,
            "Claude returned unsupported progress (type=command_lifecycle; subtype=phase.A-2_test)"
        );
        assert!(!diagnostic.contains(secret));
        for field in ["type", "subtype"] {
            for (value, expected) in [
                (json!("A".repeat(64)), "A".repeat(64)),
                (json!("A".repeat(65)), "<invalid>".into()),
                (
                    json!("ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890"),
                    "<redacted>".into(),
                ),
                (
                    json!("sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890"),
                    "<redacted>".into(),
                ),
                (
                    json!("sk-ant-api03-ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890"),
                    "<redacted>".into(),
                ),
                (
                    json!("github_pat_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890"),
                    "<redacted>".into(),
                ),
                (json!("AKIA1234567890ABCDEF"), "<redacted>".into()),
                (json!("eyJabcdefgh.abcdefgh.abcdefgh"), "<redacted>".into()),
                (json!(""), "<invalid>".into()),
                (json!("private token"), "<invalid>".into()),
                (json!("private\ntoken"), "<invalid>".into()),
                (json!("private\ttoken"), "<invalid>".into()),
                (json!("private/token"), "<invalid>".into()),
                (json!("private:token"), "<invalid>".into()),
                (json!("private🦀token"), "<invalid>".into()),
                (Value::Null, "<non-string>".into()),
                (json!(true), "<non-string>".into()),
                (json!(123), "<non-string>".into()),
                (json!([secret]), "<non-string>".into()),
                (json!({"secret":secret}), "<non-string>".into()),
            ] {
                let mut changed = json!({"type":"kind","subtype":"phase","body":secret});
                changed[field] = value;
                let diagnostic = unsupported_progress(&changed);
                let (kind, subtype) = if field == "type" {
                    (expected.as_str(), "phase")
                } else {
                    ("kind", expected.as_str())
                };
                assert_eq!(
                    diagnostic,
                    format!(
                        "Claude returned unsupported progress (type={kind}; subtype={subtype})"
                    )
                );
                assert!(!diagnostic.contains(secret));
                assert!(diagnostic.len() <= 190);
            }
        }
        for shape in [json!({}), Value::Null, json!([secret]), json!(secret)] {
            assert_eq!(
                unsupported_progress(&shape),
                "Claude returned unsupported progress (type=<missing>; subtype=<missing>)"
            );
        }
    }
    #[test]
    fn input_replay_preserves_exact_identity_and_text_across_wire_representations() {
        let prompt = "Exact input 🦀\n  spacing stays  ";
        let original = json!({"type":"user","uuid":"original-input","session_id":"original-session","isReplay":true,"parent_tool_use_id":null,"message":{"role":"user","content":prompt}});
        for content in [json!(prompt), json!([{"type":"text","text":prompt}])] {
            let mut replay = original.clone();
            replay["message"]["content"] = content;
            assert!(exact_input_replay(
                &replay,
                "original-input",
                "original-session",
                prompt,
                true
            )
            .unwrap());
            assert!(exact_input_replay(
                &replay,
                "original-input",
                "original-session",
                prompt,
                false
            )
            .unwrap_err()
            .contains("fully written"));
        }
        let mut foreign = original.clone();
        foreign["uuid"] = json!("other-input");
        assert!(
            !exact_input_replay(&foreign, "original-input", "original-session", prompt, true)
                .unwrap()
        );
        for (path, value) in [
            ("/session_id", json!("other-session")),
            ("/session_id", Value::Null),
            ("/type", json!("assistant")),
            ("/message/role", json!("assistant")),
            ("/isReplay", json!(false)),
            ("/parent_tool_use_id", json!("foreign-tool")),
            ("/message/content", json!(prompt.trim())),
            ("/message/content", json!([])),
            (
                "/message/content",
                json!([{"type":"text","text":prompt}, {"type":"text","text":""}]),
            ),
            (
                "/message/content",
                json!([{"type":"text","text":prompt}, {"type":"tool_result","content":"unrelated"}]),
            ),
            (
                "/message/content",
                json!([{"type":"text","text":"changed"}]),
            ),
            (
                "/message/content",
                json!([{"type":"tool_result","text":prompt}]),
            ),
            ("/message/content", json!([prompt])),
        ] {
            let mut changed = original.clone();
            *changed.pointer_mut(path).unwrap() = value;
            assert!(
                exact_input_replay(&changed, "original-input", "original-session", prompt, true)
                    .is_err(),
                "{path}"
            );
        }
        for field in ["session_id", "isReplay"] {
            let mut missing = original.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(
                exact_input_replay(&missing, "original-input", "original-session", prompt, true)
                    .is_err(),
                "missing {field}"
            );
        }
        let mut root = original;
        root.as_object_mut().unwrap().remove("parent_tool_use_id");
        assert!(
            exact_input_replay(&root, "original-input", "original-session", prompt, true).unwrap()
        );
    }
    #[test]
    fn normalized_input_replay_is_retained_before_one_delivery_acknowledgment() {
        for mode in ["array-echo", "duplicate-echo", "conflicting-echo"] {
            let fixture = Fixture::new(mode);
            let mut raw_replays = 0;
            let mut confirmations = 0;
            let result = run_claude(
                &fixture.tools,
                &fixture.root,
                "Exact input 🦀\n  spacing stays  ",
                None,
                &AtomicBool::new(false),
                |event| {
                    match event {
                        Effect::ProtocolObservation { value, .. }
                            if value["type"] == "user" && value["isReplay"] == true =>
                        {
                            assert!(value["message"]["content"].is_array());
                            raw_replays += 1;
                        }
                        Effect::Delivered(true) => {
                            assert!(raw_replays > 0, "raw receipt must be retained first");
                            confirmations += 1;
                        }
                        _ => {}
                    }
                    Ok(())
                },
                || Ok(vec![]),
                |_, _| Err("Unexpected fixture project tool".into()),
            )
            .unwrap();
            if mode == "conflicting-echo" {
                assert!(!result.completed && !result.settled, "{:?}", result.error);
                assert_eq!(
                    result.error.as_deref(),
                    Some("Claude acknowledged different input")
                );
            } else {
                assert!(
                    result.completed && result.settled,
                    "{mode}: {:?}",
                    result.error
                );
            }
            assert_eq!(confirmations, 1, "{mode}");
            assert_eq!(
                raw_replays,
                if mode == "array-echo" { 1 } else { 2 },
                "{mode}"
            );
        }
    }
    #[test]
    fn invalid_replay_stays_uncertain_and_preserves_the_first_protocol_error() {
        for (mode, expected) in [
            ("changed-array", "Claude acknowledged different input"),
            ("mixed-array", "Claude acknowledged different input"),
            ("extra-array", "Claude acknowledged different input"),
            ("protocol-before-echo", "Claude returned unsupported progress (type=unsupported-fixture-progress; subtype=<missing>)"),
            ("protocol-before-partial", "Claude returned unsupported progress (type=unsupported-fixture-progress; subtype=<missing>)"),
            ("missing-echo", "Claude did not acknowledge the exact user input. Its delivery cannot be replayed safely."),
        ] {
            let fixture = Fixture::new(mode);
            let mut confirmed = false;
            let result = run_claude(
                &fixture.tools, &fixture.root, "Exact input", None, &AtomicBool::new(false),
                |event| { confirmed |= matches!(event, Effect::Delivered(true)); Ok(()) },
                || Ok(vec![]), |_, _| Err("Unexpected fixture project tool".into()),
            ).unwrap();
            assert!(result.submitted && !result.completed && !result.settled && !confirmed, "{mode}: {:?}", result.error);
            assert_eq!(result.error.as_deref(), Some(expected), "{mode}");
        }
    }
    #[test]
    fn control_replay_requires_exact_fully_written_response_and_never_grants_again() {
        let mut replies = ClaudeControlReplies::default();
        let allow = permission_response(
            "tool-1",
            json!({"behavior":"allow","updatedInput":{"command":"fixture"}}),
        );
        assert!(replies
            .receive(&allow["response"], "initialize", "interrupt")
            .is_err());
        let sent = frame(allow.clone(), false, None);
        replies
            .written(&sent.bytes, "initialize", "interrupt")
            .unwrap();
        for _ in 0..2 {
            assert_eq!(
                replies
                    .receive(&allow["response"], "initialize", "interrupt")
                    .unwrap(),
                ClaudeControlReply::Replayed
            );
        }
        let mut changed = allow["response"].clone();
        changed["response"]["behavior"] = json!("deny");
        assert!(replies
            .receive(&changed, "initialize", "interrupt")
            .unwrap_err()
            .contains("changed"));
        changed["request_id"] = json!("unrelated");
        assert!(replies
            .receive(&changed, "initialize", "interrupt")
            .unwrap_err()
            .contains("unknown"));
        changed["request_id"] = Value::Null;
        assert!(replies
            .receive(&changed, "initialize", "interrupt")
            .is_err());
    }
    #[test]
    fn initialization_and_interrupt_responses_require_sent_requests_and_single_success() {
        let mut replies = ClaudeControlReplies::default();
        for (id, subtype, expected) in [
            ("initialize", "initialize", ClaudeControlReply::Initialized),
            ("interrupt", "interrupt", ClaudeControlReply::Interrupted),
        ] {
            let response = json!({"subtype":"success","request_id":id});
            assert!(replies
                .receive(&response, "initialize", "interrupt")
                .is_err());
            let sent = frame(
                json!({"type":"control_request","request_id":id,"request":{"subtype":subtype}}),
                false,
                None,
            );
            replies
                .written(&sent.bytes, "initialize", "interrupt")
                .unwrap();
            assert!(replies
                .receive(
                    &json!({"subtype":"error","request_id":id}),
                    "initialize",
                    "interrupt"
                )
                .is_err());
            assert_eq!(
                replies
                    .receive(&response, "initialize", "interrupt")
                    .unwrap(),
                expected
            );
            assert!(replies
                .receive(&response, "initialize", "interrupt")
                .is_err());
        }
    }
    #[test]
    fn selected_settings_reach_claude_launch_and_resume_without_fabricated_observation() {
        let f = Fixture::new("simple");
        let settings = super::super::super::models::ModelSettings {
            model: Some("fixture-claude".into()),
            effort: Some("high".into()),
        };
        let mut session = None;
        for resume in [false, true] {
            let prior = session.clone();
            let mut observed = None;
            let outcome = run_claude_with_settings(
                &f.tools,
                &f.root,
                "Fixture message",
                prior.as_ref(),
                &settings,
                &AtomicBool::new(false),
                |effect| {
                    match effect {
                        Effect::Session(value) => session = Some(value),
                        Effect::Settings { model, effort } => observed = Some((model, effort)),
                        _ => {}
                    }
                    Ok(())
                },
                || Ok(vec![]),
                |_, _| Ok(json!({})),
            )
            .unwrap();
            assert!(outcome.completed, "{:?}", outcome.error);
            let args: Vec<String> =
                serde_json::from_slice(&fs::read(f.root.join("launch-args.json")).unwrap())
                    .unwrap();
            assert!(args.windows(2).any(|a| a == ["--model", "fixture-claude"]));
            assert!(args.windows(2).any(|a| a == ["--effort", "high"]));
            assert_eq!(args.iter().any(|a| a == "--resume"), resume);
            assert_eq!(
                observed,
                Some((Some("fixture-claude".into()), Some("high".into())))
            );
        }
    }
    #[test]
    fn structured_failure_streams_keep_quota_distinct_from_other_causes() {
        for (mode, expected) in [
            ("failure-credits", FailureClass::UsageLimit),
            ("failure-throttle", FailureClass::RateLimit),
            ("failure-limit-alone", FailureClass::RateLimit),
            ("failure-auth", FailureClass::Authentication),
            ("failure-billing", FailureClass::Billing),
            ("failure-budget", FailureClass::BudgetLimit),
            ("failure-text", FailureClass::Unknown),
            ("failure-latest-auth", FailureClass::Authentication),
            ("failure-latest-unknown", FailureClass::Unknown),
            ("failure-auth-then-rate", FailureClass::RateLimit),
            ("failure-nil-uuid", FailureClass::RateLimit),
            ("failure-subagent", FailureClass::Unknown),
            ("failure-premature", FailureClass::Unknown),
            ("failure-api-retry", FailureClass::UsageLimit),
        ] {
            let fixture = Fixture::new(mode);
            let mut delivered = vec![];
            let mut rate_events = 0;
            let outcome = run_claude(
                &fixture.tools,
                &fixture.root,
                "Exact failure fixture",
                None,
                &AtomicBool::new(false),
                |effect| {
                    match effect {
                        Effect::Delivered(value) => delivered.push(value),
                        Effect::ProtocolObservation {
                            value,
                            source_event_id,
                        } if value["type"] == "rate_limit_event" => {
                            assert_eq!(source_event_id.as_deref(), value["uuid"].as_str());
                            rate_events += 1;
                        }
                        _ => {}
                    }
                    Ok(())
                },
                || Ok(vec![]),
                |_, _| Err("No tools in failure fixtures".into()),
            )
            .unwrap();
            assert!(
                outcome.submitted && outcome.settled && !outcome.completed,
                "{mode}: {:?}",
                outcome.error
            );
            assert_eq!(outcome.failure_class, Some(expected), "{mode}");
            assert_eq!(
                delivered,
                vec![false, true],
                "{mode}: exact delivery remains separate"
            );
            if ![
                "failure-auth",
                "failure-billing",
                "failure-budget",
                "failure-text",
            ]
            .contains(&mode)
            {
                assert_eq!(rate_events, 1, "{mode}: original typed frame retained");
            }
        }
    }
    #[test]
    fn quota_frames_cannot_override_missing_terminal_acknowledgment_or_protocol_failure() {
        for mode in [
            "failure-no-terminal",
            "failure-missing-echo",
            "failure-wrong-session",
            "failure-protocol",
        ] {
            let fixture = Fixture::new(mode);
            let mut rate_events = 0;
            let outcome = run_claude(
                &fixture.tools,
                &fixture.root,
                "Exact uncertain fixture",
                None,
                &AtomicBool::new(false),
                |effect| {
                    if let Effect::ProtocolObservation { value, .. } = effect {
                        if value["type"] == "rate_limit_event" {
                            rate_events += 1;
                        }
                    }
                    Ok(())
                },
                || Ok(vec![]),
                |_, _| Err("No tools in failure fixtures".into()),
            )
            .unwrap();
            assert!(
                outcome.submitted && !outcome.settled && !outcome.completed,
                "{mode}: {:?}",
                outcome.error
            );
            assert_eq!(
                outcome.failure_class,
                Some(FailureClass::Protocol),
                "{mode}"
            );
            assert_eq!(rate_events, 1, "{mode}: source cause still retained");
        }
    }
    #[test]
    fn successful_terminal_and_independent_stop_override_earlier_quota_signals() {
        for mode in [
            "failure-success-warning",
            "failure-stop",
            "failure-terminal-stop",
        ] {
            let fixture = Fixture::new(mode);
            let stop = AtomicBool::new(false);
            let outcome = run_claude(
                &fixture.tools,
                &fixture.root,
                "Exact stop fixture",
                None,
                &stop,
                |effect| {
                    if let Effect::ProtocolObservation { value, .. } = effect {
                        if (mode == "failure-stop" && value["type"] == "rate_limit_event")
                            || (mode == "failure-terminal-stop" && value["type"] == "result")
                        {
                            stop.store(true, Ordering::Release);
                        }
                    }
                    Ok(())
                },
                || Ok(vec![]),
                |_, _| Err("No tools in failure fixtures".into()),
            )
            .unwrap();
            assert!(
                outcome.submitted && outcome.settled,
                "{mode}: {:?}",
                outcome.error
            );
            if mode == "failure-success-warning" {
                assert!(outcome.completed);
                assert_eq!(outcome.failure_class, None);
            } else {
                assert!(!outcome.completed);
                assert_eq!(outcome.failure_class, Some(FailureClass::Cancelled));
                if mode == "failure-stop" {
                    assert!(outcome.stopped);
                }
            }
        }
    }
    const CLI: &str = r#"
import sys,json,pathlib,subprocess,select,uuid
if '--version' in sys.argv: print('2.1.283 (Claude Code)');sys.exit(0)
if 'auth' in sys.argv:
 print(json.dumps({'loggedIn':True,'authMethod':'claude.ai','apiProvider':'firstParty','email':'fixture@example.test'}));sys.exit(0)
pathlib.Path('launch-args.json').write_text(json.dumps(sys.argv))
def send(value):print(json.dumps(value),flush=True)
init=json.loads(sys.stdin.readline());assert init['request']['subtype']=='initialize'
def mcp(rpc_id,method,params):
 wire='mcp-'+str(rpc_id)
 send({'type':'control_request','request_id':wire,'request':{'subtype':'mcp_message','server_name':'codeswitchos','message':{'jsonrpc':'2.0','id':rpc_id,'method':method,'params':params}}})
 reply_frame=json.loads(sys.stdin.readline());reply=reply_frame['response'];assert reply['request_id']==wire
 send(reply_frame)
 return reply['response']['mcp_response']
if MODE=='mcp':
 assert mcp(1,'initialize',{'protocolVersion':'2025-06-18'})['result']['serverInfo']['name']=='codeswitchos'
 assert len(mcp(2,'tools/list',{})['result']['tools'])==3
initial={'type':'control_response','response':{'subtype':'success','request_id':init['request_id'],'response':{}}}
if MODE=='failure-premature':
 early_sid=sys.argv[sys.argv.index('--session-id')+1]
 early=[{'type':'assistant','session_id':early_sid,'error':'rate_limit','message':{'id':'early','content':[]}}, {'type':'rate_limit_event','session_id':early_sid,'uuid':str(uuid.uuid4()),'rate_limit_info':{'status':'rejected','errorCode':'credits_required'}},initial]
 sys.stdout.write(''.join(json.dumps(event)+'\n' for event in early));sys.stdout.flush()
else:send(initial)
user=json.loads(sys.stdin.readline());sid=user['session_id'];pathlib.Path('session-id').write_text(sid)
assert user['type']=='user'
if MODE.startswith('lifecycle-'):
 for index,state in enumerate(['queued','started','completed','refused']):
  event={'type':'command_lifecycle','command_uuid':user['uuid'] if index<3 else str(uuid.uuid4()),'state':state,'uuid':str(uuid.uuid4()),'session_id':sid}
  if MODE=='lifecycle-wrong-session':event['session_id']=str(uuid.uuid4())
  if MODE=='lifecycle-bad-state':event['state']='success'
  send(event)
  if MODE in ['lifecycle-wrong-session','lifecycle-bad-state']:sys.exit(0)
 if MODE=='lifecycle-only':sys.exit(0)
send({'type':'system','subtype':'init','session_id':sid,'model':sys.argv[sys.argv.index('--model')+1] if '--model' in sys.argv else 'fixture-claude','effort':sys.argv[sys.argv.index('--effort')+1] if '--effort' in sys.argv else None})
replay={**user,'isReplay':True,'parent_tool_use_id':None,'message':dict(user['message'])}
if MODE=='wrong-echo':replay['message']['content']='wrong input'
if MODE in ['array-echo','duplicate-echo','conflicting-echo','changed-array','mixed-array','extra-array']:
 replay['message']['content']=[{'type':'text','text':user['message']['content']}]
if MODE=='changed-array':replay['message']['content'][0]['text']+=' changed'
if MODE=='mixed-array':replay['message']['content'].append({'type':'tool_result','tool_use_id':'foreign','content':'unrelated'})
if MODE=='extra-array':replay['message']['content'].append({'type':'text','text':''})
if MODE in ['protocol-before-echo','protocol-before-partial']:
 tail='{"type":' if MODE=='protocol-before-partial' else ''
 sys.stdout.write(json.dumps({'type':'unsupported-fixture-progress'})+'\n'+tail);sys.stdout.flush();sys.exit(0)
if MODE not in ['missing-echo','lifecycle-no-echo','failure-missing-echo']:send(replay)
if MODE=='lifecycle-no-result':sys.exit(0)
if MODE=='duplicate-echo':send(replay)
if MODE=='conflicting-echo':
 replay['message']['content'][0]['text']+=' changed';send(replay)
if MODE.startswith('failure-'):
 def assistant_failure(code):
  value={'type':'assistant','session_id':sid,'parent_tool_use_id':None,'message':{'id':'failure-'+str(uuid.uuid4()),'content':[]}}
  if code is not None:value['error']=code
  return value
 def limit_failure():
  return {'type':'rate_limit_event','session_id':sid,'uuid':str(uuid.uuid4()),'rate_limit_info':{'status':'rejected','errorCode':'credits_required'}}
 terminal={'type':'result','session_id':sid,'is_error':True,'subtype':'error_during_execution','errors':['Fixture failure']}
 if MODE=='failure-premature':pass
 elif MODE=='failure-text':
  value=assistant_failure(None);value['message']['content']=[{'type':'text','text':'usageLimitExceeded credits_required: your quota is exhausted'}];send(value)
 elif MODE in ['failure-auth','failure-billing']:
  send(assistant_failure('authentication_failed' if MODE=='failure-auth' else 'billing_error'))
 elif MODE=='failure-budget':terminal['subtype']='error_max_budget_usd'
 else:
  assistant=assistant_failure('rate_limit');limit=limit_failure()
  if MODE=='failure-subagent':
   assistant['parent_tool_use_id']='foreign-tool';limit['parent_tool_use_id']='foreign-tool'
  if MODE=='failure-throttle':del limit['rate_limit_info']['errorCode']
  if MODE=='failure-nil-uuid':limit['uuid']='00000000-0000-0000-0000-000000000000'
  if MODE=='failure-wrong-session':limit['session_id']=str(uuid.uuid4())
  if MODE!='failure-limit-alone':send(assistant)
  send(limit)
  if MODE in ['failure-latest-auth','failure-auth-then-rate']:send(assistant_failure('authentication_failed'))
  if MODE=='failure-latest-unknown':send(assistant_failure('unknown'))
  if MODE=='failure-auth-then-rate':send(assistant_failure('rate_limit'))
  if MODE=='failure-api-retry':send({'type':'system','subtype':'api_retry','session_id':sid,'error':'rate_limit','errorCode':'credits_required'})
  if MODE=='failure-no-terminal':sys.exit(0)
  if MODE=='failure-protocol':send({'type':'unsupported-fixture-progress'});sys.exit(0)
  if MODE=='failure-stop':
   request=json.loads(sys.stdin.readline());assert request['request']['subtype']=='interrupt'
   send({'type':'control_response','response':{'subtype':'success','request_id':request['request_id'],'response':{}}});sys.exit(0)
 if MODE=='failure-success-warning':terminal.update({'is_error':False,'subtype':'success'})
 send(terminal);sys.exit(0)
if MODE=='mcp':
 assert not mcp(3,'tools/call',{'name':'read_project_activity','arguments':{}})['result']['isError']
 proposal={'name':'propose_parallel_tasks','arguments':{'tasks':[{'id':'worker','objective':'Fixture only','dependsOn':[]}]}}
 assert not mcp(4,'tools/call',proposal)['result']['isError']
 assert not mcp(4,'tools/call',proposal)['result']['isError']
 assert mcp(5,'tools/call',{'name':'propose_parallel_tasks','arguments':{'_nativeRequestId':'spoof','tasks':[]}})['result']['isError']
if MODE in ['approve','decline','cancel','stop']:
 tool={'command':'printf approved > approved.txt','description':'Write the disposable fixture marker'}
 send({'type':'assistant','session_id':sid,'message':{'id':'message-tools','content':[{'type':'tool_use','id':'tool-command','name':'Bash','input':tool}]}})
 send({'type':'control_request','request_id':'permission-command','request':{'subtype':'can_use_tool','tool_name':'Bash','input':tool,'tool_use_id':'tool-command'}})
 if MODE=='cancel':
  send({'type':'control_cancel_request','request_id':'permission-command'})
  if select.select([sys.stdin],[],[],.15)[0]:
   line=sys.stdin.readline()
   if line:pathlib.Path('unexpected-answer').write_text(line)
 elif MODE=='stop':
  request=json.loads(sys.stdin.readline());assert request['request']['subtype']=='interrupt'
  send({'type':'control_response','response':{'subtype':'success','request_id':request['request_id'],'response':{}}});sys.exit(0)
 else:
  reply=json.loads(sys.stdin.readline());assert reply['response']['request_id']=='permission-command';decision=reply['response']['response'];assert decision['behavior']==('allow' if MODE=='approve' else 'deny')
  send(reply)
  if decision['behavior']=='allow':assert decision['updatedInput']==tool;subprocess.run(tool['command'],shell=True,check=True)
  send({'type':'user','session_id':sid,'message':{'content':[{'type':'tool_result','tool_use_id':'tool-command','content':'done'}]}})
if MODE=='approve':
 question={'questions':[{'question':'Which mode?','header':'Mode','options':[{'label':'Fast','description':'Quick'}],'multiSelect':False}]}
 send({'type':'control_request','request_id':'permission-question','request':{'subtype':'can_use_tool','tool_name':'AskUserQuestion','input':question,'tool_use_id':'tool-question'}})
 reply_frame=json.loads(sys.stdin.readline());reply=reply_frame['response'];assert reply['request_id']=='permission-question';assert reply['response']['updatedInput']['questions']==question['questions'];assert reply['response']['updatedInput']['answers']=={'Which mode?':'Fast'}
 send(reply_frame)
 pathlib.Path('edited.txt').write_text('changed')
 send({'type':'assistant','session_id':sid,'message':{'id':'message-edit','content':[{'type':'tool_use','id':'tool-edit','name':'Write','input':{'file_path':str(pathlib.Path('edited.txt').absolute()),'content':'changed'}}]}})
 send({'type':'user','session_id':sid,'message':{'content':[{'type':'tool_result','tool_use_id':'tool-edit','content':'saved'}]}})
send({'type':'stream_event','session_id':sid,'event':{'type':'message_start','message':{'id':'message-final'}}})
send({'type':'stream_event','session_id':sid,'event':{'type':'content_block_delta','delta':{'type':'text_delta','text':'Finished.'}}})
send({'type':'assistant','session_id':sid,'message':{'id':'message-final','content':[{'type':'text','text':'Finished.'}]}})
send({'type':'result','session_id':sid,'subtype':'success','is_error':False,'usage':{'input_tokens':5,'output_tokens':3}})
"#;
    #[test]
    fn duplex_approvals_questions_edits_and_resume_have_exact_receipts() {
        let fixture = Fixture::new("approve");
        let replies = RefCell::new(vec![]);
        let mut observed = None;
        let mut delivered = vec![];
        let mut written = 0;
        let mut changed = vec![];
        let mut completed_text = 0;
        let result = run_claude(
            &fixture.tools,
            &fixture.root,
            "Do the fixture",
            None,
            &AtomicBool::new(false),
            |event| {
                match event {
                    Effect::Request(request) => {
                        replies.borrow_mut().push((
                            request.id,
                            if request.kind == "questions" {
                                RequestReply::Questions {
                                    answers: BTreeMap::from([("question-0".into(), "Fast".into())]),
                                }
                            } else {
                                RequestReply::Approval {
                                    decision: ApprovalDecision::ApproveOnce,
                                }
                            },
                        ));
                    }
                    Effect::Session(session) => observed = Some(session),
                    Effect::Delivered(value) => delivered.push(value),
                    Effect::RequestWritten(_) => written += 1,
                    Effect::FilesChanged { paths, .. } => changed.extend(paths),
                    Effect::StreamMessage { complete: true, .. } => completed_text += 1,
                    _ => {}
                }
                Ok(())
            },
            || Ok(std::mem::take(&mut *replies.borrow_mut())),
            |_, _| Err("Project tools not requested by this fixture".into()),
        )
        .unwrap();
        assert!(result.completed && result.settled, "{:?}", result.error);
        assert_eq!(delivered, vec![false, true]);
        assert_eq!(written, 2);
        assert_eq!(changed, vec!["edited.txt"]);
        assert_eq!(completed_text, 1);
        assert_eq!(
            fs::read_to_string(fixture.root.join("approved.txt")).unwrap(),
            "approved"
        );
        let session = observed.unwrap();
        let resumed = run_claude(
            &fixture.tools,
            &fixture.root,
            "Continue fixture",
            Some(&session),
            &AtomicBool::new(false),
            |event| {
                if let Effect::Request(request) = event {
                    replies.borrow_mut().push((
                        request.id,
                        if request.kind == "questions" {
                            RequestReply::Questions {
                                answers: BTreeMap::from([("question-0".into(), "Fast".into())]),
                            }
                        } else {
                            RequestReply::Approval {
                                decision: ApprovalDecision::ApproveOnce,
                            }
                        },
                    ));
                }
                Ok(())
            },
            || Ok(std::mem::take(&mut *replies.borrow_mut())),
            |_, _| Err("Project tools not requested by this fixture".into()),
        )
        .unwrap();
        assert!(resumed.completed);
        assert_eq!(
            fs::read_to_string(fixture.root.join("session-id")).unwrap(),
            session.id
        );
    }
    #[test]
    fn declined_command_does_not_execute_and_canceled_request_is_never_replied_to() {
        for mode in ["decline", "cancel"] {
            let fixture = Fixture::new(mode);
            let replies = RefCell::new(vec![]);
            let mut resolved = 0;
            let result = run_claude(
                &fixture.tools,
                &fixture.root,
                "Fixture",
                None,
                &AtomicBool::new(false),
                |event| {
                    match event {
                        Effect::Request(request) if mode == "decline" => {
                            replies.borrow_mut().push((
                                request.id,
                                RequestReply::Approval {
                                    decision: ApprovalDecision::Decline,
                                },
                            ))
                        }
                        Effect::Resolved(_) => resolved += 1,
                        _ => {}
                    }
                    Ok(())
                },
                || Ok(std::mem::take(&mut *replies.borrow_mut())),
                |_, _| Err("Project tools not requested by this fixture".into()),
            )
            .unwrap();
            assert!(result.completed && result.settled, "{:?}", result.error);
            assert!(!fixture.root.join("approved.txt").exists());
            assert!(!fixture.root.join("unexpected-answer").exists());
            assert_eq!(resolved, 1);
        }
    }
    #[test]
    fn stop_interrupts_pending_permission_without_sending_approval() {
        let fixture = Fixture::new("stop");
        let stop = AtomicBool::new(false);
        let result = run_claude(
            &fixture.tools,
            &fixture.root,
            "Fixture",
            None,
            &stop,
            |event| {
                if matches!(event, Effect::Request(_)) {
                    stop.store(true, Ordering::Release);
                }
                Ok(())
            },
            || Ok(vec![]),
            |_, _| Err("Project tools not requested by this fixture".into()),
        )
        .unwrap();
        assert!(result.stopped && result.settled, "{:?}", result.error);
        assert!(!fixture.root.join("approved.txt").exists());
    }
    #[test]
    fn changed_echo_does_not_confirm_delivery_or_release_as_success() {
        let fixture = Fixture::new("wrong-echo");
        let mut confirmed = false;
        let result = run_claude(
            &fixture.tools,
            &fixture.root,
            "Fixture",
            None,
            &AtomicBool::new(false),
            |event| {
                if matches!(event, Effect::Delivered(true)) {
                    confirmed = true;
                }
                Ok(())
            },
            || Ok(vec![]),
            |_, _| Err("Project tools not requested by this fixture".into()),
        )
        .unwrap();
        assert!(!result.completed && !result.settled && !confirmed);
    }
    #[test]
    fn sdk_mcp_initializes_and_binds_project_calls_to_native_request_identity() {
        let fixture = Fixture::new("mcp");
        let mut calls = vec![];
        let result = run_claude(
            &fixture.tools,
            &fixture.root,
            "Fixture",
            None,
            &AtomicBool::new(false),
            |_| Ok(()),
            || Ok(vec![]),
            |name, arguments| {
                calls.push((name.to_owned(), arguments.clone()));
                Ok(json!({"accepted":true}))
            },
        )
        .unwrap();
        assert!(result.completed && result.settled, "{:?}", result.error);
        assert_eq!(
            calls.len(),
            2,
            "Exact repeated MCP request returns cached response, spoofed input never executes"
        );
        assert_eq!(calls[0].0, "read_project_activity");
        assert_eq!(calls[1].0, "propose_parallel_tasks");
        let request_id = calls[1].1["_nativeRequestId"].as_str().unwrap();
        assert_eq!(request_id.len(), 64);
        assert_ne!(request_id, "spoof");
    }
    #[test]
    fn sdk_mcp_rejects_foreign_server_inactive_calls_and_changed_identity_reuse() {
        let mut mcp = ClaudeMcp::default();
        let mut calls = 0;
        let mut callback = |_: &str, _: &Value| {
            calls += 1;
            Ok(json!({}))
        };
        let mut request = json!({"server_name":"codeswitchos","message":{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read_project_activity","arguments":{}}}});
        assert_eq!(
            mcp.handle(&request, false, "namespace", &mut callback)
                .unwrap()["result"]["isError"],
            true
        );
        request["message"]["id"] = json!(2);
        request["server_name"] = json!("foreign");
        assert!(mcp
            .handle(&request, true, "namespace", &mut callback)
            .unwrap()
            .get("error")
            .is_some());
        request["server_name"] = json!("codeswitchos");
        assert_eq!(
            mcp.handle(&request, true, "namespace", &mut callback)
                .unwrap()["result"]["isError"],
            false
        );
        request["message"]["params"]["name"] = json!("read_context");
        assert!(mcp
            .handle(&request, true, "namespace", &mut callback)
            .is_err());
        assert_eq!(calls, 1);
    }
    #[test]
    #[ignore = "Uses the signed-in Claude subscription in a disposable local project"]
    fn installed_claude_edits_checks_resumes_and_stops() {
        if std::env::var("CODESWITCH_VERIFY_LIVE_CLAUDE").as_deref() != Ok("1") {
            return;
        }
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let tools = Tools {
            codex: None,
            git: Some("/usr/bin/git".into()),
            home: PathBuf::from(std::env::var_os("HOME").unwrap()),
            path: std::env::var_os("PATH").unwrap_or_default(),
            timeout: Duration::from_secs(120),
        };
        let mut native = None;
        for (number, verb) in [(42, "Create"), (43, "Change")] {
            let allowed = format!("/usr/bin/grep -x {number} answer.txt");
            let prompt=format!("This is an authorized disposable CodeSwitchOS integration fixture. Work only in your current working directory. {verb} answer.txt so its entire content is the number {number} followed by one newline, using Write or Edit. Then invoke Bash with exactly this command, no other command: {allowed}. A host approval callback will approve that exact command. Do not read or modify any other files. When it passes, say DEMO_OK.");
            let replies = RefCell::new(vec![]);
            let mut approved = 0;
            let mut delivery = false;
            let session = native.clone();
            let result = run_claude(
                &tools,
                &root,
                &prompt,
                session.as_ref(),
                &AtomicBool::new(false),
                |event| {
                    match event {
                        Effect::Session(session) => native = Some(session),
                        Effect::Request(request) => {
                            let decision =
                                if request.kind == "command" && request.text.trim() == allowed {
                                    approved += 1;
                                    ApprovalDecision::ApproveOnce
                                } else {
                                    ApprovalDecision::Decline
                                };
                            replies
                                .borrow_mut()
                                .push((request.id, RequestReply::Approval { decision }));
                        }
                        Effect::Delivered(true) => delivery = true,
                        _ => {}
                    }
                    Ok(())
                },
                || Ok(std::mem::take(&mut *replies.borrow_mut())),
                |_, _| Err("Project tools not requested by this fixture".into()),
            )
            .unwrap();
            assert!(
                result.completed && result.settled,
                "Claude turn {number}: {:?}",
                result.error
            );
            assert!(delivery);
            assert!(
                approved > 0,
                "Actual shell operation must reach host approval"
            );
            assert_eq!(
                fs::read_to_string(root.join("answer.txt")).unwrap(),
                format!("{number}\n")
            );
            let encoded = serde_json::to_vec(native.as_ref().unwrap()).unwrap();
            native = Some(serde_json::from_slice(&encoded).unwrap());
        }
        let stop = AtomicBool::new(false);
        let session = native.clone();
        let result = run_claude(
            &tools,
            &root,
            "Use Bash to run exactly /bin/sleep 30. Do not use any other tool or modify files.",
            session.as_ref(),
            &stop,
            |event| {
                if let Effect::Request(request) = event {
                    assert_eq!(request.kind, "command");
                    stop.store(true, Ordering::Release);
                }
                Ok(())
            },
            || Ok(vec![]),
            |_, _| Err("Project tools not requested by this fixture".into()),
        )
        .unwrap();
        assert!(
            result.stopped && result.settled,
            "Stop result: {:?}",
            result.error
        );
        assert_eq!(fs::read_to_string(root.join("answer.txt")).unwrap(), "43\n");
    }
}
