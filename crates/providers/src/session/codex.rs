use super::*;
use crate::{codex_initialize, codex_initialized, CodexAdapter, NativeAdapter};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

#[path = "codex_input.rs"]
mod input;
#[path = "codex_worker_reads.rs"]
mod worker_reads;

/// Validate key uniqueness without materializing or converting JSON values.
/// The ordinary parser below still owns numeric representation. Both passes
/// retain serde_json's normal recursion limit and the existing frame bound.
struct UniqueObjectKeys;
impl<'de> serde::Deserialize<'de> for UniqueObjectKeys {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = UniqueObjectKeys;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("JSON with unique object keys")
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(UniqueObjectKeys)
            }
            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(UniqueObjectKeys)
            }
            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(UniqueObjectKeys)
            }
            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(UniqueObjectKeys)
            }
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(UniqueObjectKeys)
            }
            fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(UniqueObjectKeys)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                while sequence.next_element::<UniqueObjectKeys>()?.is_some() {}
                Ok(UniqueObjectKeys)
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut keys = BTreeSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !keys.insert(key) {
                        return Err(serde::de::Error::custom("duplicate object key"));
                    }
                    map.next_value::<UniqueObjectKeys>()?;
                }
                Ok(UniqueObjectKeys)
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}
fn parse_read_profile(bytes: &[u8]) -> Result<Value, SessionError> {
    if bytes.len() > crate::MAX_FRAME_BYTES {
        return Err(SessionError::LimitExceeded);
    }
    let invalid = |_| SessionError::Protocol(ProtocolError::InvalidFrame);
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    <UniqueObjectKeys as serde::Deserialize>::deserialize(&mut deserializer).map_err(invalid)?;
    deserializer.end().map_err(invalid)?;
    parse(bytes)
}

#[derive(Debug)]
enum Pending {
    Initialize,
    Open(Option<String>),
    Turn,
    Interrupt(TurnBinding),
}

#[derive(Debug)]
struct ActiveTurn {
    intent: TurnIntent,
    native_id: Option<String>,
    response_received: bool,
    completed: bool,
    interrupt_requested: bool,
    items: BTreeMap<String, Value>,
    closed_items: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplyStage {
    Prepared,
    Claimed,
    Written,
}

#[derive(Debug)]
struct PreparedReadReply {
    wire_digest: String,
    response_digest: String,
    stage: ReplyStage,
}

#[derive(Debug)]
struct ReadCallState {
    call: SupervisorReadCall,
    request_key: Option<String>,
    completed: bool,
}

#[derive(Debug)]
struct PreparedReply {
    wire_digest: String,
    choice: ApprovalChoice,
    stage: ReplyStage,
}

/// One private App Server connection and one selected native thread. No generic
/// RPC send method, in-flight steering, auth, shell, review, or compaction API.
#[derive(Debug)]
pub struct CodexSession {
    profile: SessionProfile,
    initialized: bool,
    fenced: bool,
    next_id: u64,
    pending: BTreeMap<u64, Pending>,
    native_session: Option<String>,
    announced_session: Option<String>,
    expected_named_permissions: Option<CodexPermissionProfileRef>,
    observed_named_permissions: Option<CodexPermissionProfileRef>,
    observed_legacy_projection: Option<Value>,
    active: Option<ActiveTurn>,
    used_actions: BTreeSet<String>,
    used_messages: BTreeSet<String>,
    used_dispatches: BTreeSet<String>,
    core_identity: Option<(String, u64)>,
    approvals: BTreeMap<String, SessionApproval>,
    // Retained after native invalidation so a prepared/claimed response cannot
    // be rebuilt, and late write receipts can close the original local claim.
    // The existing session-wide server-request limit bounds this ledger.
    approval_replies: BTreeMap<String, PreparedReply>,
    reply_owner: Arc<()>,
    seen_server_requests: BTreeSet<String>,
    server_bindings: BTreeMap<String, TurnBinding>,
    resolved_requests: BTreeSet<String>,
    used_native_turns: BTreeSet<String>,
    read_calls: BTreeMap<String, ReadCallState>,
    read_requests: BTreeMap<String, SupervisorReadRequest>,
    read_replies: BTreeMap<String, PreparedReadReply>,
    read_total: usize,
    worker_read_calls: BTreeMap<String, worker_reads::WorkerReadCallState>,
    worker_read_requests: BTreeMap<String, WorkerReadRequest>,
    worker_read_replies: BTreeMap<String, PreparedReadReply>,
    worker_read_total: usize,
    input_requests: BTreeMap<String, (TurnBinding, RequestId, String)>,
    answer_requests: BTreeMap<String, SessionInputRequest>,
    input_replies: BTreeMap<String, input::PreparedInputReply>,
}

impl CodexSession {
    pub fn new(profile: SessionProfile) -> Result<Self, SessionError> {
        if profile.provider != ProviderKind::Codex {
            return Err(SessionError::UnsupportedProfile);
        }
        Ok(Self {
            profile,
            initialized: false,
            fenced: false,
            next_id: 0,
            pending: BTreeMap::new(),
            native_session: None,
            announced_session: None,
            expected_named_permissions: None,
            observed_named_permissions: None,
            observed_legacy_projection: None,
            active: None,
            used_actions: BTreeSet::new(),
            used_messages: BTreeSet::new(),
            used_dispatches: BTreeSet::new(),
            core_identity: None,
            approvals: BTreeMap::new(),
            approval_replies: BTreeMap::new(),
            reply_owner: Arc::new(()),
            seen_server_requests: BTreeSet::new(),
            server_bindings: BTreeMap::new(),
            resolved_requests: BTreeSet::new(),
            used_native_turns: BTreeSet::new(),
            read_calls: BTreeMap::new(),
            read_requests: BTreeMap::new(),
            read_replies: BTreeMap::new(),
            read_total: 0,
            worker_read_calls: BTreeMap::new(),
            worker_read_requests: BTreeMap::new(),
            worker_read_replies: BTreeMap::new(),
            worker_read_total: 0,
            input_requests: BTreeMap::new(),
            answer_requests: BTreeMap::new(),
            input_replies: BTreeMap::new(),
        })
    }
    pub fn fence(&mut self) {
        self.fenced = true;
        self.approvals.clear();
        self.observed_named_permissions = None;
        self.observed_legacy_projection = None;
    }
    pub fn native_session_id(&self) -> Option<&str> {
        self.native_session.as_deref()
    }
    /// Latest validated thread-open/settings provenance only, never resolved
    /// permissions or enforcement evidence. Preparing a new turn clears it:
    /// Codex 0.153.4's turn/start response has no permission-profile echo.
    pub fn observed_named_permission_profile(&self) -> Option<&CodexPermissionProfileRef> {
        self.observed_named_permissions.as_ref()
    }
    pub fn active_binding(&self) -> Option<&TurnBinding> {
        self.active.as_ref().map(|a| &a.intent.binding)
    }
    fn healthy(&self) -> Result<(), SessionError> {
        if self.fenced {
            Err(SessionError::Fenced)
        } else {
            Ok(())
        }
    }
    fn allocate(&mut self, pending: Pending) -> Result<u64, SessionError> {
        if self.next_id as usize >= MAX_SESSION_REQUESTS {
            return Err(SessionError::LimitExceeded);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.pending.insert(id, pending);
        Ok(id)
    }
    pub fn initialize(&mut self, app_version: &str) -> Result<OutboundFrame, SessionError> {
        self.healthy()?;
        if self.next_id != 0 || !identifier(app_version) {
            return Err(SessionError::InvalidState);
        }
        let id = self.allocate(Pending::Initialize)?;
        let mut request = codex_initialize(id, app_version);
        if self.profile.codex_named_permissions.is_some()
            || self.profile.has_supervisor_reads_v1()
            || self.profile.has_worker_context_reads_v1()
            || self.profile.has_codex_worker_input_answers_v1()
            || self.profile.has_learning_review_v1()
        {
            // Named permissions and their provenance are experimental in the
            // pinned schema. An initialize error fences; never retry as legacy.
            request["params"]["capabilities"]["experimentalApi"] = json!(true);
        }
        OutboundFrame::new(OutboundOperation::Initialize, None, request)
    }
    /// Call only after the matching initialize response has produced Initialized.
    pub fn initialized_notification(&mut self) -> Result<OutboundFrame, SessionError> {
        self.healthy()?;
        if self.initialized || self.next_id != 1 || !self.pending.is_empty() {
            return Err(SessionError::InvalidState);
        }
        self.initialized = true;
        OutboundFrame::new(OutboundOperation::Initialized, None, codex_initialized())
    }
    /// Explicit selected-ID resume, never list, import or most-recent discovery.
    /// Core must revalidate resume provenance and quiescence before actual write.
    pub fn open_session(&mut self, resume: Option<&str>) -> Result<OutboundFrame, SessionError> {
        self.healthy()?;
        if !self.initialized || self.native_session.is_some() || !self.pending.is_empty() {
            return Err(SessionError::InvalidState);
        }
        if (self.profile.has_supervisor_reads_v1()
            || self.profile.has_worker_context_reads_v1()
            || self.profile.has_codex_worker_input_answers_v1()
            || self.profile.has_learning_review_v1())
            && resume.is_some()
        {
            return Err(SessionError::UnsupportedProfile);
        }
        if resume.is_some_and(|v| !identifier(v)) {
            return Err(SessionError::InvalidInput);
        }
        let id = self.allocate(Pending::Open(resume.map(str::to_owned)))?;
        // Legacy opening requests read-only. Named startup and turn scopes are
        // separately pinned and must be qualified outside this protocol builder.
        let mut params = json!({"cwd": self.profile.cwd, "model": self.profile.model,
            "modelProvider": "openai", "approvalPolicy": "untrusted", "approvalsReviewer": "user", "sandbox": "read-only"});
        if let Some(named) = &self.profile.codex_named_permissions {
            params.as_object_mut().expect("object").remove("sandbox");
            params["permissions"] = json!(named.open_profile().id());
            self.expected_named_permissions = Some(named.open_profile().clone());
        }
        if let Some(reads) = &self.profile.supervisor_reads {
            params["dynamicTools"] = reads.tools.clone();
        }
        if let Some(reads) = &self.profile.worker_context_reads {
            params["dynamicTools"] = reads.tools.clone();
        }
        if self.profile.has_learning_review_v1() {
            params["approvalPolicy"] = json!("never");
            params["ephemeral"] = json!(true);
            // Empty dynamic tools do not disable native builtins; exact native
            // qualification is separately required before startup and input.
            params["dynamicTools"] = json!([]);
        }
        if let Some(native_id) = resume {
            params["threadId"] = json!(native_id);
            params["excludeTurns"] = json!(true);
        }
        OutboundFrame::new(
            OutboundOperation::OpenSession,
            None,
            json!({"id": id,
            "method": if resume.is_some() { "thread/resume" } else { "thread/start" }, "params": params}),
        )
    }
    pub fn start_turn(&mut self, intent: TurnIntent) -> Result<OutboundFrame, SessionError> {
        self.healthy()?;
        if !self.initialized
            || self.native_session.is_none()
            || self.active.is_some()
            || !self.pending.is_empty()
        {
            return Err(SessionError::InvalidState);
        }
        if intent.profile_digest != self.profile.digest() {
            return Err(SessionError::BindingMismatch);
        }
        let core = (
            intent.binding.core_instance.clone(),
            intent.binding.core_generation,
        );
        if self
            .core_identity
            .as_ref()
            .is_some_and(|previous| previous != &core)
        {
            return Err(SessionError::BindingMismatch);
        }
        if self.used_actions.len() >= MAX_SESSION_TURNS {
            return Err(SessionError::LimitExceeded);
        }
        if self.used_actions.contains(&intent.binding.action_id)
            || self.used_dispatches.contains(&intent.binding.dispatch_id)
            || self.used_messages.contains(&intent.client_message_id)
        {
            return Err(SessionError::RequestIdentity);
        }
        let sandbox = match self.profile.access {
            SessionAccess::ReadOnly => json!({"type":"readOnly", "networkAccess":false}),
            SessionAccess::WorkspaceWrite => json!({"type":"workspaceWrite", "networkAccess":false,
                "writableRoots":[self.profile.cwd], "excludeSlashTmp":true, "excludeTmpdirEnvVar":true}),
        };
        let mut params = json!({"threadId":self.native_session,
            "input":[{"type":"text","text":intent.input}], "clientUserMessageId":intent.client_message_id,
            "cwd":self.profile.cwd,"model":self.profile.model,"approvalPolicy":"untrusted",
            "approvalsReviewer":"user", "sandboxPolicy":sandbox});
        if let Some(named) = &self.profile.codex_named_permissions {
            params
                .as_object_mut()
                .expect("object")
                .remove("sandboxPolicy");
            params["permissions"] = json!(named.turn_profile().id());
        }
        if self.profile.has_learning_review_v1() {
            params["approvalPolicy"] = json!("never");
            params["outputSchema"] = super::reviewer::output_schema();
        }
        let id = self.allocate(Pending::Turn)?;
        let output = OutboundFrame::turn(
            &intent,
            json!({"id":id,"method":"turn/start","params":params}),
        )?;
        if let Some(named) = &self.profile.codex_named_permissions {
            if self.expected_named_permissions.as_ref() != Some(named.turn_profile()) {
                self.observed_legacy_projection = None;
            }
            self.expected_named_permissions = Some(named.turn_profile().clone());
            self.observed_named_permissions = None;
        }
        self.used_actions.insert(intent.binding.action_id.clone());
        self.used_dispatches
            .insert(intent.binding.dispatch_id.clone());
        self.used_messages.insert(intent.client_message_id.clone());
        self.core_identity = Some(core);
        self.active = Some(ActiveTurn {
            intent,
            native_id: None,
            response_received: false,
            completed: false,
            interrupt_requested: false,
            items: BTreeMap::new(),
            closed_items: BTreeSet::new(),
        });
        Ok(output)
    }
    /// Request cancellation only; its response never proves stopped descendants
    /// or reconciled workspace effects. Until native turn ID exists use runner stop.
    pub fn interrupt(&mut self, binding: &TurnBinding) -> Result<OutboundFrame, SessionError> {
        self.healthy()?;
        let a = self.active.as_mut().ok_or(SessionError::InvalidState)?;
        if &a.intent.binding != binding {
            return Err(SessionError::BindingMismatch);
        }
        if a.completed || a.interrupt_requested {
            return Err(SessionError::InvalidState);
        }
        let native = a.native_id.clone().ok_or(SessionError::InvalidState)?;
        a.interrupt_requested = true;
        self.approvals.clear();
        let id = self.allocate(Pending::Interrupt(binding.clone()))?;
        OutboundFrame::new(
            OutboundOperation::Interrupt,
            Some(binding.clone()),
            json!({"id":id,"method":"turn/interrupt","params":{"threadId":self.native_session,"turnId":native}}),
        )
    }
    /// Compatibility alias for preparation only. The returned frame still needs
    /// a local submission claim and fresh core authorization before any write.
    pub fn answer_approval(
        &mut self,
        request: &SessionApproval,
        choice: ApprovalChoice,
    ) -> Result<OutboundFrame, SessionError> {
        self.prepare_approval_reply(request, choice)
    }

    /// Prepare exactly one choice without consuming native request validity.
    /// Repeated or conflicting preparation fails even if the frame was dropped.
    /// Choice is proposal data: core must separately authorize its exact request,
    /// profile and current action. No persistent permission grant is supported.
    pub fn prepare_approval_reply(
        &mut self,
        request: &SessionApproval,
        choice: ApprovalChoice,
    ) -> Result<OutboundFrame, SessionError> {
        self.validate_approval_request(request)?;
        let key = request_key(&request.request_id);
        if self.approval_replies.contains_key(&key)
            || (choice == ApprovalChoice::AcceptOnce && !request.accept_once_supported)
        {
            return Err(SessionError::InvalidApproval);
        }
        let decision = match choice {
            ApprovalChoice::AcceptOnce => "accept",
            ApprovalChoice::Decline => "decline",
            ApprovalChoice::Cancel => "cancel",
        };
        let mut output = OutboundFrame::new(
            OutboundOperation::ApprovalReply,
            Some(request.binding.clone()),
            json!({"id":request.request_id,"result":{"decision":decision}}),
        )?;
        output.approval_reply = Some(ApprovalReplyMetadata {
            owner: Arc::clone(&self.reply_owner),
            request: request.clone(),
            choice,
            profile: self.profile.clone(),
            profile_digest: self.profile.digest(),
        });
        self.approval_replies.insert(
            key,
            PreparedReply {
                wire_digest: output.digest(),
                choice,
                stage: ReplyStage::Prepared,
            },
        );
        Ok(output)
    }

    /// Inspect without preparing or consuming a response. The returned sealed
    /// identity must still be revalidated before a user decision/submission.
    pub fn inspect_approval_request(
        &self,
        request: &SessionApproval,
    ) -> Result<ValidatedApprovalRequest, SessionError> {
        self.validate_approval_request(request)?;
        Ok(ValidatedApprovalRequest {
            owner: self.reply_owner.clone(),
            request: request.clone(),
            profile: self.profile.clone(),
        })
    }

    pub fn validate_approval_request_current(
        &self,
        inspected: &ValidatedApprovalRequest,
    ) -> Result<(), SessionError> {
        if !Arc::ptr_eq(&self.reply_owner, &inspected.owner) || self.profile != inspected.profile {
            return Err(SessionError::InvalidApproval);
        }
        self.validate_approval_request(&inspected.request)
    }

    fn validate_approval_request(&self, request: &SessionApproval) -> Result<(), SessionError> {
        self.healthy()?;
        let active = self.active.as_ref().ok_or(SessionError::InvalidApproval)?;
        let key = request_key(&request.request_id);
        if self.approvals.get(&key) != Some(request)
            || active.completed
            || active.interrupt_requested
            || active.intent.binding != request.binding
            || self.native_session.as_deref() != Some(&request.native_session_id)
            || active.native_id.as_deref() != Some(&request.native_turn_id)
            || active.closed_items.contains(&request.item_id)
            || active.items.get(&request.item_id).is_none_or(|item| {
                hash(&serde_json::to_vec(item).expect("parsed JSON")) != request.item_digest
            })
        {
            return Err(SessionError::InvalidApproval);
        }
        Ok(())
    }

    fn reply_record(&self, frame: &OutboundFrame) -> Result<&PreparedReply, SessionError> {
        let metadata = frame
            .approval_reply()
            .ok_or(SessionError::InvalidApproval)?;
        let record = self
            .approval_replies
            .get(&request_key(&metadata.request.request_id))
            .ok_or(SessionError::InvalidApproval)?;
        if frame.operation() != OutboundOperation::ApprovalReply
            || !Arc::ptr_eq(&metadata.owner, &self.reply_owner)
            || frame.binding() != Some(&metadata.request.binding)
            || metadata.profile != self.profile
            || metadata.profile_digest != self.profile.digest()
            || record.wire_digest != frame.digest()
            || record.choice != metadata.choice
        {
            return Err(SessionError::InvalidApproval);
        }
        Ok(record)
    }

    /// Validate live native correlation before queueing or claiming a frame.
    /// This is not a write permit; claimed writes also require the local owner
    /// and an independent, current core approval/authority check.
    pub fn validate_approval_reply_current(
        &self,
        frame: &OutboundFrame,
    ) -> Result<(), SessionError> {
        let record = self.reply_record(frame)?;
        if record.stage == ReplyStage::Written {
            return Err(SessionError::InvalidApproval);
        }
        self.validate_approval_request(&frame.approval_reply().expect("checked").request)
    }

    /// Reserve this exact prepared frame for one local submission owner.
    /// Claim before queueing; Busy/backpressure retains this same claim/frame.
    /// A dropped/uncertain claim is never replaceable, even while request is live.
    pub fn claim_approval_reply(
        &mut self,
        frame: &OutboundFrame,
    ) -> Result<ApprovalReplyClaim, SessionError> {
        self.validate_approval_reply_current(frame)?;
        if self.reply_record(frame)?.stage != ReplyStage::Prepared {
            return Err(SessionError::InvalidApproval);
        }
        let key = request_key(&frame.approval_reply().expect("checked").request.request_id);
        self.approval_replies.get_mut(&key).expect("checked").stage = ReplyStage::Claimed;
        Ok(ApprovalReplyClaim {
            owner: Arc::clone(&self.reply_owner),
            request_key: key,
            wire_digest: frame.digest(),
            frame: Arc::new(frame.retain_for_approval_claim()),
        })
    }

    fn validate_reply_claim(
        &self,
        claim: &ApprovalReplyClaim,
        frame: &OutboundFrame,
    ) -> Result<(), SessionError> {
        let record = self.reply_record(frame)?;
        if !Arc::ptr_eq(&claim.owner, &self.reply_owner)
            || claim.request_key
                != request_key(&frame.approval_reply().expect("checked").request.request_id)
            || claim.wire_digest != record.wire_digest
            || record.stage != ReplyStage::Claimed
        {
            return Err(SessionError::InvalidApproval);
        }
        Ok(())
    }

    /// Recheck immediately before EACH chunk. It does not track byte offsets,
    /// prove user approval, or permit resending accepted/uncertain bytes; those
    /// remain the trusted transport/outbox's responsibilities.
    pub fn validate_approval_reply_write(
        &self,
        claim: &ApprovalReplyClaim,
        frame: &OutboundFrame,
    ) -> Result<(), SessionError> {
        self.validate_reply_claim(claim, frame)?;
        self.validate_approval_reply_current(frame)
    }

    /// Consume local submission ownership after the caller observes every exact
    /// matching input receipt. The adapter cannot itself verify those receipts.
    /// Late receipts may arrive after native resolution/completion/fencing; this
    /// records no native acceptance, request validity, tool success or authority.
    pub fn record_approval_reply_written(
        &mut self,
        claim: ApprovalReplyClaim,
        frame: &OutboundFrame,
    ) -> Result<(), SessionError> {
        self.validate_reply_claim(&claim, frame)?;
        self.approval_replies
            .get_mut(&claim.request_key)
            .expect("checked")
            .stage = ReplyStage::Written;
        let metadata = frame.approval_reply().expect("checked");
        if metadata.choice == ApprovalChoice::Cancel {
            if let Some(active) = self.active.as_mut() {
                if active.intent.binding == metadata.request.binding {
                    active.interrupt_requested = true;
                    self.approvals.clear();
                }
            }
        }
        Ok(())
    }

    /// Consume the claim using its own retained sealed reply after the trusted
    /// transport observes every matching input receipt. Native resolution may
    /// precede this observation; it never revives the original callback.
    pub fn record_claimed_approval_reply_written(
        &mut self,
        claim: ApprovalReplyClaim,
    ) -> Result<(), SessionError> {
        let frame = Arc::clone(&claim.frame);
        self.record_approval_reply_written(claim, &frame)
    }
    fn read_call(
        &self,
        p: &Value,
        item: &Value,
        call_id: &str,
    ) -> Result<SupervisorReadCall, SessionError> {
        self.match_thread(p)?;
        let turn = id(p, "turnId")?;
        self.require_active_turn(&turn)?;
        let active = self.active.as_ref().ok_or(SessionError::InvalidState)?;
        if active.interrupt_requested
            || !self.profile.has_supervisor_reads_v1()
            || !item["namespace"].is_null()
        {
            return Err(SessionError::BindingMismatch);
        }
        let tool = SupervisorReadTool::from_wire(&id(item, "tool")?)?;
        let args = item.get("arguments").ok_or(SessionError::InvalidInput)?;
        let encoded = serde_json::to_vec(args).map_err(|_| SessionError::InvalidInput)?;
        if encoded.len() > MAX_SUPERVISOR_READ_ARGUMENTS {
            return Err(SessionError::LimitExceeded);
        }
        let fields = args.as_object().ok_or(SessionError::InvalidInput)?;
        match tool {
            SupervisorReadTool::TeamSnapshot if !fields.is_empty() => {
                return Err(SessionError::InvalidInput)
            }
            SupervisorReadTool::EvidenceRead
                if fields.len() != 2
                    || args["sequence"].as_u64().is_none_or(|v| v == 0)
                    || args["updateId"].as_str().is_none_or(|s| !digest_valid(s)) =>
            {
                return Err(SessionError::InvalidInput)
            }
            _ => {}
        }
        Ok(SupervisorReadCall {
            binding: active.intent.binding.clone(),
            session_id: self
                .native_session
                .clone()
                .ok_or(SessionError::InvalidState)?,
            turn_id: turn,
            call_id: call_id.into(),
            tool,
            arguments: args.clone(),
            argument_digest: hash(&encoded),
        })
    }
    fn read_lifecycle(
        &mut self,
        method: &str,
        p: &Value,
    ) -> Result<Vec<SessionEvent>, SessionError> {
        let item = &p["item"];
        let call_id = id(item, "id")?;
        let call = self.read_call(p, item, &call_id)?;
        if item
            .as_object()
            .ok_or(SessionError::InvalidInput)?
            .keys()
            .any(|k| {
                !matches!(
                    k.as_str(),
                    "type"
                        | "id"
                        | "namespace"
                        | "tool"
                        | "arguments"
                        | "status"
                        | "contentItems"
                        | "success"
                        | "durationMs"
                )
            })
        {
            return Err(SessionError::InvalidInput);
        }
        if method == "item/started" {
            if self.read_calls.len() >= MAX_SUPERVISOR_READ_CALLS
                || self.read_calls.contains_key(&call_id)
            {
                return Err(SessionError::LimitExceeded);
            }
            if item["status"] != "inProgress"
                || !item["contentItems"].is_null()
                || !item["success"].is_null()
            {
                return Err(SessionError::InvalidInput);
            }
            let active = self.active.as_mut().expect("checked");
            if active.items.len() >= 256
                || active.items.insert(call_id.clone(), Value::Null).is_some()
            {
                return Err(SessionError::RequestIdentity);
            }
            self.read_calls.insert(
                call_id,
                ReadCallState {
                    call: call.clone(),
                    request_key: None,
                    completed: false,
                },
            );
            return Ok(vec![SessionEvent::SupervisorRead(
                SupervisorReadEvent::Started(call),
            )]);
        }
        let saved = self
            .read_calls
            .get(&call_id)
            .ok_or(SessionError::RequestIdentity)?;
        if saved.call != call
            || saved.completed
            || item["status"] != "completed"
            || item["success"] != true
        {
            return Err(SessionError::BindingMismatch);
        }
        let key = saved
            .request_key
            .as_ref()
            .ok_or(SessionError::RequestIdentity)?;
        let reply = self
            .read_replies
            .get(key)
            .ok_or(SessionError::RequestIdentity)?;
        let response = serde_json::json!({"contentItems":item["contentItems"],"success":true});
        if reply.stage == ReplyStage::Prepared
            || hash(&serde_json::to_vec(&response).map_err(|_| SessionError::InvalidInput)?)
                != reply.response_digest
        {
            return Err(SessionError::BindingMismatch);
        }
        self.read_calls
            .get_mut(&call_id)
            .expect("checked")
            .completed = true;
        if !self
            .active
            .as_mut()
            .expect("checked")
            .closed_items
            .insert(call_id)
        {
            return Err(SessionError::RequestIdentity);
        }
        Ok(vec![SessionEvent::SupervisorRead(
            SupervisorReadEvent::Completed(call),
        )])
    }
    fn read_request(
        &mut self,
        value: &Value,
        request_id: RequestId,
    ) -> Result<Vec<SessionEvent>, SessionError> {
        let p = &value["params"];
        if p.as_object()
            .ok_or(SessionError::InvalidInput)?
            .keys()
            .any(|k| {
                !matches!(
                    k.as_str(),
                    "threadId" | "turnId" | "callId" | "namespace" | "tool" | "arguments"
                )
            })
        {
            return Err(SessionError::InvalidInput);
        }
        let call_id = id(p, "callId")?;
        let call = self.read_call(p, p, &call_id)?;
        let saved = self
            .read_calls
            .get_mut(&call_id)
            .ok_or(SessionError::RequestIdentity)?;
        if saved.call != call || saved.completed || saved.request_key.is_some() {
            return Err(SessionError::BindingMismatch);
        }
        let key = request_key(&request_id);
        saved.request_key = Some(key.clone());
        let request = SupervisorReadRequest {
            owner: Arc::clone(&self.reply_owner),
            request_id,
            call,
        };
        self.server_bindings
            .insert(key.clone(), request.call.binding.clone());
        self.read_requests.insert(key, request.clone());
        Ok(vec![SessionEvent::SupervisorRead(
            SupervisorReadEvent::Requested(request),
        )])
    }
    fn validate_read_request(&self, r: &SupervisorReadRequest) -> Result<(), SessionError> {
        self.healthy()?;
        let key = request_key(&r.request_id);
        let active = self.active.as_ref().ok_or(SessionError::InvalidState)?;
        let saved = self
            .read_requests
            .get(&key)
            .ok_or(SessionError::RequestIdentity)?;
        if !Arc::ptr_eq(&r.owner, &self.reply_owner)
            || saved.call != r.call
            || saved.request_id != r.request_id
            || self.resolved_requests.contains(&key)
            || active.completed
            || active.interrupt_requested
            || active.intent.binding != r.call.binding
            || active.native_id.as_deref() != Some(r.call.turn_id.as_str())
            || self.native_session.as_deref() != Some(r.call.session_id.as_str())
            || self
                .read_calls
                .get(&r.call.call_id)
                .is_none_or(|c| c.completed || c.call != r.call)
        {
            return Err(SessionError::BindingMismatch);
        }
        Ok(())
    }
    pub fn prepare_supervisor_read_reply(
        &mut self,
        r: &SupervisorReadRequest,
        text: &str,
    ) -> Result<OutboundFrame, SessionError> {
        self.validate_read_request(r)?;
        let key = request_key(&r.request_id);
        if self.read_replies.contains_key(&key)
            || text.is_empty()
            || text.len() > MAX_SUPERVISOR_READ_RESULT
        {
            return Err(SessionError::LimitExceeded);
        }
        let response =
            serde_json::json!({"contentItems":[{"type":"inputText","text":text}],"success":true});
        let response_digest =
            hash(&serde_json::to_vec(&response).map_err(|_| SessionError::InvalidInput)?);
        let mut frame = OutboundFrame::new(
            OutboundOperation::SupervisorReadReply,
            Some(r.call.binding.clone()),
            serde_json::json!({"id":r.request_id,"result":response}),
        )?;
        let total = self
            .read_total
            .checked_add(frame.bytes().len())
            .ok_or(SessionError::LimitExceeded)?;
        if frame.bytes().len() > MAX_SUPERVISOR_READ_WIRE || total > MAX_SUPERVISOR_READ_TOTAL {
            return Err(SessionError::LimitExceeded);
        }
        frame.profile_digest = Some(self.profile.digest());
        frame.profile = Some(self.profile.clone());
        frame.read_reply = Some(SupervisorReadReplyMetadata {
            owner: Arc::clone(&self.reply_owner),
            request: r.clone(),
            profile_digest: self.profile.digest(),
            response_digest: response_digest.clone(),
        });
        self.read_replies.insert(
            key,
            PreparedReadReply {
                wire_digest: frame.digest(),
                response_digest,
                stage: ReplyStage::Prepared,
            },
        );
        self.read_total = total;
        Ok(frame)
    }
    fn read_reply_record(&self, frame: &OutboundFrame) -> Result<&PreparedReadReply, SessionError> {
        let m = frame
            .supervisor_read_reply()
            .ok_or(SessionError::InvalidInput)?;
        let saved = self
            .read_replies
            .get(&request_key(&m.request.request_id))
            .ok_or(SessionError::RequestIdentity)?;
        if !Arc::ptr_eq(&m.owner, &self.reply_owner)
            || frame.operation() != OutboundOperation::SupervisorReadReply
            || frame.binding() != Some(&m.request.call.binding)
            || m.profile_digest != self.profile.digest()
            || frame.profile_digest() != Some(m.profile_digest.as_str())
            || frame.profile() != Some(&self.profile)
            || saved.wire_digest != frame.digest()
            || saved.response_digest != m.response_digest
        {
            return Err(SessionError::BindingMismatch);
        }
        Ok(saved)
    }
    pub fn claim_supervisor_read_reply(
        &mut self,
        frame: &OutboundFrame,
    ) -> Result<SupervisorReadReplyClaim, SessionError> {
        let m = frame
            .supervisor_read_reply()
            .ok_or(SessionError::InvalidInput)?;
        self.validate_read_request(&m.request)?;
        if self.read_reply_record(frame)?.stage != ReplyStage::Prepared {
            return Err(SessionError::RequestIdentity);
        }
        let key = request_key(&m.request.request_id);
        self.read_replies.get_mut(&key).expect("checked").stage = ReplyStage::Claimed;
        Ok(SupervisorReadReplyClaim {
            owner: Arc::clone(&self.reply_owner),
            request_key: key,
            wire_digest: frame.digest(),
            frame: Arc::new(frame.retain_for_approval_claim()),
        })
    }
    fn validate_read_claim(&self, c: &SupervisorReadReplyClaim) -> Result<(), SessionError> {
        let saved = self.read_reply_record(c.frame())?;
        let m = c
            .frame()
            .supervisor_read_reply()
            .ok_or(SessionError::InvalidInput)?;
        if !Arc::ptr_eq(&c.owner, &self.reply_owner)
            || c.request_key != request_key(&m.request.request_id)
            || c.wire_digest != saved.wire_digest
            || saved.stage != ReplyStage::Claimed
        {
            return Err(SessionError::BindingMismatch);
        }
        Ok(())
    }
    pub fn validate_supervisor_read_reply_write(
        &self,
        c: &SupervisorReadReplyClaim,
    ) -> Result<(), SessionError> {
        self.validate_read_claim(c)?;
        self.validate_read_request(&c.frame().supervisor_read_reply().expect("checked").request)
    }
    /// Exact late input receipts remain history after resolution/Stop; never revive a request.
    pub fn record_supervisor_read_reply_written(
        &mut self,
        c: SupervisorReadReplyClaim,
    ) -> Result<(), SessionError> {
        self.validate_read_claim(&c)?;
        self.read_replies
            .get_mut(&c.request_key)
            .expect("checked")
            .stage = ReplyStage::Written;
        Ok(())
    }
    /// Ingest exactly one bounded JSONL frame (without its newline). On error the
    /// instance is fenced. The dispatcher must stop/reconcile instead of retrying.
    pub fn receive(&mut self, bytes: &[u8]) -> Result<Vec<SessionEvent>, SessionError> {
        self.healthy()?;
        let result = self.receive_inner(bytes);
        if result.is_err() {
            self.fence();
        }
        result
    }
    fn receive_inner(&mut self, bytes: &[u8]) -> Result<Vec<SessionEvent>, SessionError> {
        let value = if self.profile.has_supervisor_reads_v1()
            || self.profile.has_worker_context_reads_v1()
            || self.profile.has_learning_review_v1()
        {
            parse_read_profile(bytes)?
        } else {
            parse(bytes)?
        };
        if value.get("method").is_none() {
            return self.response(&value);
        }
        let method = id(&value, "method")?;
        let p = &value["params"];
        if value.get("id").is_some() {
            if method == "item/tool/requestUserInput" {
                if bytes.len() > questions::MAX_REQUEST_BYTES {
                    return Err(SessionError::LimitExceeded);
                }
                // Reject duplicate keys only for this newly supported receive-only
                // boundary; preserve all pre-existing profile bytes and parsing.
                let exact = parse_read_profile(bytes)?;
                return self.server_request(&exact, &method);
            }
            return self.server_request(&value, &method);
        }
        if method == "thread/settings/updated" && self.profile.codex_named_permissions.is_some() {
            self.match_thread(p)?;
            let settings = &p["threadSettings"];
            if !self.matches_common_settings(settings) {
                return Err(SessionError::BindingMismatch);
            }
            self.observe_named_permissions(
                &settings["activePermissionProfile"],
                &settings["sandboxPolicy"],
            )?;
            return Ok(Vec::new());
        }
        if method == "thread/started" {
            let native = id(&p["thread"], "id")?;
            if self
                .announced_session
                .as_ref()
                .is_some_and(|id| id != &native)
            {
                return Err(SessionError::BindingMismatch);
            }
            self.announced_session = Some(native.clone());
            if self.native_session.as_ref() == Some(&native)
                || self
                    .pending
                    .values()
                    .any(|p| matches!(p, Pending::Open(None)))
            {
                return Ok(Vec::new());
            }
            if self
                .pending
                .values()
                .any(|p| matches!(p,Pending::Open(Some(id)) if *id==native))
            {
                return Ok(Vec::new());
            }
            return Err(SessionError::BindingMismatch);
        }
        if method == "serverRequest/resolved" {
            self.match_thread(p)?;
            let request_id = rpc_id(&p["requestId"])?;
            let key = request_key(&request_id);
            if !self.resolved_requests.insert(key.clone()) {
                return Err(SessionError::RequestIdentity);
            }
            if let Some((binding, request_id, request_digest)) = self.input_requests.get(&key) {
                return Ok(vec![SessionEvent::InputRequestResolved {
                    binding: binding.clone(),
                    request_id: request_id.clone(),
                    request_digest: request_digest.clone(),
                }]);
            }
            if let Some(request) = self.read_requests.get(&key) {
                return Ok(vec![SessionEvent::SupervisorRead(
                    SupervisorReadEvent::Resolved(request.clone()),
                )]);
            }
            if let Some(request) = self.worker_read_requests.get(&key) {
                return Ok(vec![SessionEvent::WorkerRead(WorkerReadEvent::Resolved(
                    request.clone(),
                ))]);
            }
            self.approvals.remove(&key);
            let binding = self
                .server_bindings
                .get(&key)
                .ok_or(SessionError::RequestIdentity)?
                .clone();
            return Ok(vec![SessionEvent::ApprovalResolved {
                binding,
                request_id,
            }]);
        }
        if (method == "item/started" || method == "item/completed")
            && p["item"]["type"] == "dynamicToolCall"
            && self.profile.has_supervisor_reads_v1()
        {
            return self.read_lifecycle(&method, p);
        }
        if (method == "item/started" || method == "item/completed")
            && p["item"]["type"] == "dynamicToolCall"
            && self.profile.has_worker_context_reads_v1()
        {
            return self.worker_read_lifecycle(&method, p);
        }
        if method == "turn/started" || method == "turn/completed" {
            self.match_thread(p)?;
            let native_id = id(&p["turn"], "id")?;
            self.bind_native_turn(&native_id)?;
            let a = self.active.as_ref().ok_or(SessionError::InvalidState)?;
            if a.completed {
                return Err(SessionError::InvalidState);
            }
            let binding = a.intent.binding.clone();
            let events = CodexAdapter
                .normalize(bytes)?
                .into_iter()
                .map(|event| SessionEvent::Observed {
                    binding: binding.clone(),
                    event,
                })
                .collect();
            if method == "turn/completed" {
                self.active.as_mut().expect("checked").completed = true;
                self.approvals.clear();
                self.clear_finished();
            }
            return Ok(events);
        }
        if method.starts_with("item/") || method.starts_with("turn/") {
            self.match_thread(p)?;
            let native_id = id(p, "turnId")?;
            self.require_active_turn(&native_id)?;
            if method == "item/started" || method == "item/completed" {
                let item = &p["item"];
                let item_id = id(item, "id")?;
                let a = self.active.as_mut().expect("checked");
                if method == "item/started" {
                    if a.items.len() >= 256
                        || serde_json::to_vec(item).expect("parsed JSON").len() > MAX_INPUT_BYTES
                    {
                        return Err(SessionError::LimitExceeded);
                    }
                    if a.items.contains_key(&item_id) {
                        return Err(SessionError::RequestIdentity);
                    }
                    a.items.insert(
                        item_id,
                        if item["type"] == "commandExecution" || item["type"] == "fileChange" {
                            item.clone()
                        } else {
                            Value::Null
                        },
                    );
                } else {
                    if !a.items.contains_key(&item_id) || !a.closed_items.insert(item_id.clone()) {
                        return Err(SessionError::RequestIdentity);
                    }
                    self.approvals
                        .retain(|_, approval| approval.item_id != item_id);
                }
            }
            let binding = self
                .active
                .as_ref()
                .expect("checked")
                .intent
                .binding
                .clone();
            return Ok(CodexAdapter
                .normalize(bytes)?
                .into_iter()
                .map(|event| SessionEvent::Observed {
                    binding: binding.clone(),
                    event,
                })
                .collect());
        }
        // Unscoped errors/warnings cannot be silently attributed to an action.
        Ok(vec![SessionEvent::Unsupported {
            event_type: method,
            request_id: None,
        }])
    }
    fn response(&mut self, value: &Value) -> Result<Vec<SessionEvent>, SessionError> {
        if value.get("result").is_none() == value.get("error").is_none() {
            return Err(SessionError::Protocol(ProtocolError::InvalidFrame));
        }
        let request_id = value["id"].as_u64().ok_or(SessionError::RequestIdentity)?;
        let pending = self
            .pending
            .remove(&request_id)
            .ok_or(SessionError::RequestIdentity)?;
        if value.get("error").is_some() {
            let (operation, binding) = match pending {
                Pending::Initialize => (OutboundOperation::Initialize, None),
                Pending::Open(_) => (OutboundOperation::OpenSession, None),
                Pending::Turn => (
                    OutboundOperation::StartTurn,
                    self.active.as_ref().map(|a| a.intent.binding.clone()),
                ),
                Pending::Interrupt(binding) => (OutboundOperation::Interrupt, Some(binding)),
            };
            // No implicit retry after any failed request, including overload.
            self.fence();
            return Ok(vec![SessionEvent::RequestFailed { binding, operation }]);
        }
        let r = &value["result"];
        match pending {
            Pending::Initialize => {
                if !r.is_object() || r["userAgent"].as_str().is_none() {
                    return Err(SessionError::Protocol(ProtocolError::InvalidFrame));
                }
                Ok(vec![SessionEvent::Initialized])
            }
            Pending::Open(resume) => {
                let native = id(&r["thread"], "id")?;
                if resume.as_ref().is_some_and(|id| id != &native)
                    || self
                        .announced_session
                        .as_ref()
                        .is_some_and(|id| id != &native)
                    || !self.matches_common_settings(r)
                {
                    return Err(SessionError::BindingMismatch);
                }
                if self.profile.codex_named_permissions.is_some() {
                    self.observe_named_permissions(&r["activePermissionProfile"], &r["sandbox"])?;
                } else if r["sandbox"]["type"] != "readOnly"
                    || r["sandbox"]["networkAccess"].as_bool().unwrap_or(false)
                {
                    return Err(SessionError::BindingMismatch);
                }
                self.native_session = Some(native.clone());
                Ok(vec![SessionEvent::SessionOpened {
                    native_session_id: native,
                    resumed: resume.is_some(),
                }])
            }
            Pending::Turn => {
                let native = id(&r["turn"], "id")?;
                if !matches!(
                    r["turn"]["status"].as_str(),
                    Some("inProgress" | "completed" | "failed" | "interrupted")
                ) {
                    return Err(SessionError::Protocol(ProtocolError::MissingField(
                        "turn.status",
                    )));
                }
                self.bind_native_turn(&native)?;
                let a = self.active.as_mut().ok_or(SessionError::InvalidState)?;
                a.response_received = true;
                let event = SessionEvent::ProviderAccepted {
                    binding: a.intent.binding.clone(),
                    native_turn_id: native,
                    input_digest: a.intent.input_digest.clone(),
                };
                self.clear_finished();
                Ok(vec![event])
            }
            Pending::Interrupt(binding) => Ok(vec![SessionEvent::InterruptAccepted { binding }]),
        }
    }
    fn match_thread(&self, p: &Value) -> Result<(), SessionError> {
        if self.native_session.as_ref() != Some(&id(p, "threadId")?) {
            return Err(SessionError::BindingMismatch);
        }
        Ok(())
    }
    fn matches_common_settings(&self, settings: &Value) -> bool {
        settings["model"] == self.profile.model
            && settings["modelProvider"] == "openai"
            && settings["cwd"] == json!(self.profile.cwd)
            && settings["approvalPolicy"]
                == if self.profile.has_learning_review_v1() {
                    "never"
                } else {
                    "untrusted"
                }
            && settings["approvalsReviewer"] == "user"
    }
    fn observe_named_permissions(
        &mut self,
        value: &Value,
        projection: &Value,
    ) -> Result<(), SessionError> {
        let expected = self
            .expected_named_permissions
            .as_ref()
            .ok_or(SessionError::BindingMismatch)?;
        if !expected.matches_observation(value) {
            return Err(SessionError::BindingMismatch);
        }
        // The old projection cannot establish the named scope. It can still
        // expose drift after an observation in that role, which fences writes.
        let projection = legacy_projection(projection).ok_or(SessionError::BindingMismatch)?;
        if self
            .observed_legacy_projection
            .as_ref()
            .is_some_and(|previous| previous != &projection)
        {
            return Err(SessionError::BindingMismatch);
        }
        self.observed_named_permissions = Some(expected.clone());
        self.observed_legacy_projection = Some(projection);
        Ok(())
    }
    fn bind_native_turn(&mut self, native: &str) -> Result<(), SessionError> {
        let a = self.active.as_mut().ok_or(SessionError::InvalidState)?;
        if a.native_id.as_ref().is_some_and(|id| id != native) {
            return Err(SessionError::BindingMismatch);
        }
        if a.native_id.is_none() && !self.used_native_turns.insert(native.to_owned()) {
            return Err(SessionError::RequestIdentity);
        }
        a.native_id = Some(native.to_owned());
        Ok(())
    }
    fn require_active_turn(&self, native: &str) -> Result<(), SessionError> {
        let a = self.active.as_ref().ok_or(SessionError::InvalidState)?;
        if a.completed || a.native_id.as_deref() != Some(native) {
            return Err(SessionError::BindingMismatch);
        }
        Ok(())
    }
    fn clear_finished(&mut self) {
        if self
            .active
            .as_ref()
            .is_some_and(|a| a.completed && a.response_received)
        {
            self.active = None;
        }
    }
    fn server_request(
        &mut self,
        value: &Value,
        method: &str,
    ) -> Result<Vec<SessionEvent>, SessionError> {
        let request_id = rpc_id(&value["id"])?;
        let key = request_key(&request_id);
        if self.seen_server_requests.len() >= MAX_SESSION_REQUESTS {
            return Err(SessionError::LimitExceeded);
        }
        if !self.seen_server_requests.insert(key.clone()) {
            return Err(SessionError::RequestIdentity);
        }
        if method == "item/tool/requestUserInput" {
            let p = &value["params"];
            self.match_thread(p)?;
            self.require_active_turn(&id(p, "turnId")?)?;
            let active = self.active.as_ref().ok_or(SessionError::InvalidState)?;
            if active.interrupt_requested {
                return Err(SessionError::InvalidState);
            }
            if self.input_requests.len() >= questions::MAX_REQUESTS {
                return Err(SessionError::LimitExceeded);
            }
            let request =
                SessionInputRequest::observed(value, active.intent.binding.clone(), request_id)?;
            if self.profile.has_codex_worker_input_answers_v1() {
                self.answer_requests.insert(key.clone(), request.clone());
            }
            self.input_requests.insert(
                key,
                (
                    request.binding().clone(),
                    request.request_id().clone(),
                    request.request_digest().into(),
                ),
            );
            return Ok(vec![SessionEvent::InputRequested(request)]);
        }
        if method == "item/tool/call" && self.profile.has_supervisor_reads_v1() {
            return self.read_request(value, request_id);
        }
        if method == "item/tool/call" && self.profile.has_worker_context_reads_v1() {
            return self.worker_read_request(value, request_id);
        }
        if !matches!(
            method,
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval"
        ) {
            self.fence();
            return Ok(vec![SessionEvent::Unsupported {
                event_type: method.to_owned(),
                request_id: Some(request_id),
            }]);
        }
        let p = &value["params"];
        self.match_thread(p)?;
        let native_turn = id(p, "turnId")?;
        self.require_active_turn(&native_turn)?;
        let a = self.active.as_ref().expect("checked");
        if a.interrupt_requested {
            return Err(SessionError::InvalidApproval);
        }
        if self.approvals.len() >= MAX_APPROVALS_PER_TURN {
            return Err(SessionError::LimitExceeded);
        }
        let item_id = id(p, "itemId")?;
        let item = a.items.get(&item_id).ok_or(SessionError::InvalidApproval)?;
        if a.closed_items.contains(&item_id) {
            return Err(SessionError::InvalidApproval);
        }
        if (method == "item/fileChange/requestApproval" && item["type"] != "fileChange")
            || (method == "item/commandExecution/requestApproval"
                && item["type"] != "commandExecution")
        {
            return Err(SessionError::InvalidApproval);
        }
        if p["startedAtMs"].as_i64().is_none() {
            return Err(SessionError::Protocol(ProtocolError::MissingField(
                "startedAtMs",
            )));
        }
        let known = [
            "itemId",
            "threadId",
            "turnId",
            "startedAtMs",
            "reason",
            "command",
            "cwd",
            "commandActions",
            "approvalId",
            "environmentId",
            "kind",
            "networkApprovalContext",
            "proposedExecpolicyAmendment",
            "proposedNetworkPolicyAmendments",
            "grantRoot",
        ];
        let unknown = p
            .as_object()
            .ok_or(SessionError::InvalidInput)?
            .keys()
            .any(|k| !known.contains(&k.as_str()));
        let kind = if method == "item/fileChange/requestApproval" {
            ApprovalKind::FileChange
        } else if !p["networkApprovalContext"].is_null() {
            ApprovalKind::Network
        } else if p["kind"] == "writeStdin" {
            ApprovalKind::TerminalInput
        } else if p["kind"].is_null() || p["kind"] == "command" {
            ApprovalKind::Command
        } else {
            ApprovalKind::Unsupported
        };
        let read_text = |k: &str| -> Result<Option<String>, SessionError> {
            match &p[k] {
                Value::Null => Ok(None),
                Value::String(s) if s.len() <= 16 * 1024 => Ok(Some(s.clone())),
                _ => Err(SessionError::InvalidInput),
            }
        };
        let command = read_text("command")?.or_else(|| item["command"].as_str().map(str::to_owned));
        let cwd = read_text("cwd")?.or_else(|| item["cwd"].as_str().map(str::to_owned));
        let request = SessionApproval {
            request_id,
            binding: a.intent.binding.clone(),
            native_session_id: self.native_session.clone().expect("checked"),
            native_turn_id: native_turn,
            item_id,
            callback_id: read_text("approvalId")?,
            request_digest: hash(&serde_json::to_vec(value).expect("parsed JSON")),
            item_digest: hash(&serde_json::to_vec(item).expect("parsed JSON")),
            accept_once_supported: !unknown
                && matches!(kind, ApprovalKind::Command | ApprovalKind::FileChange)
                && p["grantRoot"].is_null()
                && p["environmentId"].is_null()
                && p["networkApprovalContext"].is_null()
                && p["proposedExecpolicyAmendment"].is_null()
                && p["proposedNetworkPolicyAmendments"].is_null()
                && (kind != ApprovalKind::Command
                    || command.as_ref().is_some_and(|s| !s.is_empty())),
            kind,
            command,
            cwd,
            reason: read_text("reason")?,
            file_changes: file_changes(item)?,
        };
        self.approvals.insert(key, request.clone());
        self.server_bindings
            .insert(request_key(&request.request_id), request.binding.clone());
        Ok(vec![SessionEvent::ApprovalRequested(request)])
    }
}

/// Normalize only fields in the pinned legacy compatibility projection. This
/// checks protocol shape and detects observed changes, never named enforcement.
fn legacy_projection(value: &Value) -> Option<Value> {
    let boolean = |key: &str| match value.get(key) {
        None => Some(false),
        Some(Value::Bool(value)) => Some(*value),
        _ => None,
    };
    match value.get("type")?.as_str()? {
        "dangerFullAccess" => Some(json!({"type":"dangerFullAccess"})),
        "readOnly" => Some(json!({"type":"readOnly","networkAccess":boolean("networkAccess")?})),
        "externalSandbox" => {
            let network = match value.get("networkAccess") {
                None => "restricted",
                Some(Value::String(v)) if matches!(v.as_str(), "restricted" | "enabled") => v,
                _ => return None,
            };
            Some(json!({"type":"externalSandbox","networkAccess":network}))
        }
        "workspaceWrite" => {
            let roots = match value.get("writableRoots") {
                None => Vec::new(),
                Some(Value::Array(roots)) => roots
                    .iter()
                    .map(|root| {
                        root.as_str().filter(|path| {
                            Path::new(path).is_absolute()
                                && !Path::new(path)
                                    .components()
                                    .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
                        })
                    })
                    .collect::<Option<Vec<_>>>()?,
                _ => return None,
            };
            Some(json!({"type":"workspaceWrite", "writableRoots":roots,
                "networkAccess":boolean("networkAccess")?,
                "excludeSlashTmp":boolean("excludeSlashTmp")?,
                "excludeTmpdirEnvVar":boolean("excludeTmpdirEnvVar")?}))
        }
        _ => None,
    }
}

fn file_changes(item: &Value) -> Result<Vec<ProposedFileChange>, SessionError> {
    if item["type"] != "fileChange" {
        return Ok(Vec::new());
    }
    let changes = item["changes"]
        .as_array()
        .ok_or(SessionError::InvalidInput)?;
    if changes.is_empty() || changes.len() > 128 {
        return Err(SessionError::InvalidInput);
    }
    changes
        .iter()
        .map(|change| {
            if !matches!(
                change["kind"]["type"].as_str(),
                Some("add" | "delete" | "update")
            ) {
                return Err(SessionError::InvalidInput);
            }
            let text = |key: &str| {
                change[key]
                    .as_str()
                    .filter(|s| s.len() <= MAX_INPUT_BYTES)
                    .map(str::to_owned)
                    .ok_or(SessionError::InvalidInput)
            };
            Ok(ProposedFileChange {
                path: text("path")?,
                kind: serde_json::to_string(&change["kind"])
                    .map_err(|_| SessionError::InvalidInput)?,
                diff: text("diff")?,
            })
        })
        .collect()
}
