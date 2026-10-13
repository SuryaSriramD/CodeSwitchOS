//! Native ordinary send custody in the existing pending publication ledger.
//! No archived IPC/activation/legacy perform path is connected by this module.
use super::*;
use crate::direct_chat::preparation::archive::{ArchiveSendFence, ConsumedArchivePreparation};
use codeswitch_orchestrator::chat_evidence::{AppendChatEvidence, ChatEvidenceIdentity};
use codeswitch_orchestrator::ordinary_history::NativeOrdinarySendObservation;
use codeswitch_orchestrator::ordinary_history::{NativeOrdinarySend, OrdinarySendDisposition};
use codeswitch_storage::ordinary_archive::{ArchivePublicationReceipt, ArchiveRecordRead};

/// Exactly one content child may occupy a retained Send. Its evidence UUID,
/// native recipe and expected records survive every failed reply/refresh.
pub(super) struct UpdateChild {
    bound: update::BoundUpdate,
    evidence: Option<AppendChatEvidence>,
    evidence_retained: bool,
    receipt: Option<ArchivePublicationReceipt>,
    bytes: usize,
    observation: Option<NativeOrdinarySendObservation>,
    bookkeeping_complete: bool,
    output: Option<(u64, u64, Uuid)>,
}
impl UpdateChild {
    pub(super) fn id(&self) -> Uuid {
        self.bound.prepared.publication_id()
    }
    pub(super) fn bytes(&self) -> usize {
        self.bytes
    }
}

/// The pending ledger owns this value before `advance` can cause effects.
/// Native Fresh, writer/run and append remain inside `native`, never a DTO.
pub(super) struct Send {
    backend: Backend,
    fence: ArchiveSendFence,
    original: SendRequest,
    native: NativeOrdinarySend,
    // Prepared before append from complete history or saved native-session
    // observation. Neither is actual account/session or inference authority.
    prompt: replay::PreparedPrompt,
    launch_settings: ModelSettings,
    retained_bytes: usize,
    fenced: bool,
    update: Option<Box<UpdateChild>>,
    evidence_identity: Option<ChatEvidenceIdentity>,
    evidence_identity_bytes: usize,
    output_parser: Option<output::Parser>,
}
impl Send {
    pub(super) fn matches_input(&self, request: &SendRequest) -> Result<bool> {
        if self.original.command_id != request.command_id {
            return Ok(false);
        }
        checked(
            serde_json::to_value(&self.original).map_err(|e| e.to_string())?
                == serde_json::to_value(request).map_err(|e| e.to_string())?,
        )?;
        Ok(true)
    }
    pub(super) fn identity(&self) -> &RequestIdentity {
        self.native.identity()
    }
    pub(super) fn cancellation_control(
        &self,
    ) -> codeswitch_orchestrator::ordinary_history::NativeOrdinarySendControl {
        self.native.cancellation_control()
    }
    pub(super) fn retained_bytes(&self) -> usize {
        self.retained_bytes
            + self.evidence_identity_bytes
            + self.update.as_ref().map_or(0, |child| child.bytes())
    }
    pub(super) fn disposition(&self) -> OrdinarySendDisposition {
        if self.fenced {
            OrdinarySendDisposition::RecoveryRequired
        } else {
            self.native.disposition()
        }
    }
    fn same_backend(&self, current: &Backend) -> Result<()> {
        checked(
            Arc::ptr_eq(&current.service, &self.backend.service)
                && Arc::ptr_eq(&current.session, &self.backend.session)
                && Arc::ptr_eq(&current.blobs, &self.backend.blobs)
                && current.workspace_root == self.backend.workspace_root,
        )
    }
    /// Negative connection/closing state cannot prevent original bookkeeping.
    /// This only accepts an already-published live owner; the native no-effect
    /// branch rechecks Core/lifecycle/copy/custody. It grants no outbound permit.
    pub(super) fn check_bookkeeping(&mut self, current: &Backend) -> Result<()> {
        self.same_backend(current)?;
        checked(matches!(
            self.native.disposition(),
            OrdinarySendDisposition::FreshRetained
                | OrdinarySendDisposition::InferenceHeld
                | OrdinarySendDisposition::HistoricalOnly
        ))?;
        let prior = self.native.disposition();
        let checked = self
            .backend
            .service
            .advance_ordinary_history_send(&self.backend.session, &mut self.native)
            .map_err(|e| e.to_string())?;
        super::checked(checked == prior)
    }
    pub(super) fn evidence_identity(&self) -> Option<&ChatEvidenceIdentity> {
        self.evidence_identity.as_ref()
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_effect_update(
        &mut self,
        current: &Backend,
        baseline: &update::RecordBinding,
        header: &Conversation,
        turn: &Turn,
        run: &ProjectRunHandle,
        effect: effects::PreparedEffect,
    ) -> Result<UpdateChild> {
        self.check_bookkeeping(current)?;
        let observation = self
            .backend
            .service
            .prepare_ordinary_history_send_observation(
                &self.backend.session,
                &self.native,
                run,
                effect.bookkeeping,
            )
            .map_err(|e| e.to_string())?;
        let mut child = self.prepare_update(current, baseline, header, turn, effect.evidence)?;
        child.bytes = child
            .bytes
            .checked_add(observation.retained_bytes())
            .ok_or(INVALID)?;
        child.observation = Some(observation);
        child.bookkeeping_complete = false;
        Ok(child)
    }
    pub(super) fn has_output_parser(&self) -> bool {
        self.output_parser.is_some()
    }
    pub(super) fn retain_output_parser(&mut self, current: &Backend) -> Result<bool> {
        self.check_bookkeeping(current)?;
        if self.output_parser.is_some() {
            return Ok(false);
        }
        let batch = self
            .backend
            .service
            .capture_ordinary_history_startup_output(&self.backend.session, &mut self.native)
            .map_err(|e| e.to_string())?
            .ok_or(INVALID)?;
        let Some((run, session, root)) = self
            .backend
            .service
            .ordinary_history_output_source(&self.backend.session, &self.native, &batch)
            .map_err(|e| e.to_string())?
        else {
            return Ok(false);
        };
        let next = self
            .retained_bytes
            .checked_add(output::RESERVE)
            .ok_or(INVALID)?;
        let parser = output::Parser::new(batch, run, session, root)?;
        self.output_parser = Some(parser);
        self.retained_bytes = next;
        Ok(true)
    }
    pub(super) fn next_output_effect(
        &mut self,
        current: &Backend,
    ) -> Result<(output::Progress, Option<(Uuid, Effect)>)> {
        self.check_bookkeeping(current)?;
        let Some(parser) = self.output_parser.as_mut() else {
            return Ok((output::Progress::Held, None));
        };
        self.backend
            .service
            .ordinary_history_output_source(&self.backend.session, &self.native, &parser.batch)
            .map_err(|e| e.to_string())?
            .ok_or(INVALID)?;
        let (progress, effect) = parser.next()?;
        Ok((progress, effect.map(|effect| (parser.run, effect))))
    }
    pub(super) fn prepare_output_update(
        &mut self,
        current: &Backend,
        baseline: &update::RecordBinding,
        header: &Conversation,
        turn: &Turn,
        mut effect: effects::PreparedEffect,
    ) -> Result<UpdateChild> {
        self.check_bookkeeping(current)?;
        let parser = self.output_parser.as_ref().ok_or(INVALID)?;
        let correlation = parser.correlation()?;
        self.backend
            .service
            .ordinary_history_output_source(&self.backend.session, &self.native, &parser.batch)
            .map_err(|e| e.to_string())?
            .ok_or(INVALID)?;
        if let Some(evidence) = &mut effect.evidence {
            checked(
                evidence.observations.len() == 1 && evidence.identity.run_id == Some(parser.run),
            )?;
            evidence.command_id = correlation.2;
            evidence.observations[0].event_id =
                crate::direct_chat::evidence::native_child_event_id(correlation.2);
            evidence.observations[0].source_event_id = Some(correlation.2.to_string());
            evidence.identity.native_session_id = Some(parser.session.clone());
        }
        let observation = self
            .backend
            .service
            .prepare_ordinary_history_output_observation(
                &self.backend.session,
                &self.native,
                &parser.batch,
                effect.bookkeeping,
            )
            .map_err(|e| e.to_string())?;
        let mut child = self.prepare_update(current, baseline, header, turn, effect.evidence)?;
        child.bytes = child
            .bytes
            .checked_add(observation.retained_bytes())
            .ok_or(INVALID)?;
        child.observation = Some(observation);
        child.bookkeeping_complete = false;
        child.output = Some(correlation);
        Ok(child)
    }
    pub(super) fn update_id(&self) -> Option<Uuid> {
        self.update.as_ref().map(|child| child.id())
    }
    pub(super) fn prepare_update(
        &mut self,
        current: &Backend,
        baseline: &update::RecordBinding,
        header: &Conversation,
        turn: &Turn,
        evidence: Option<AppendChatEvidence>,
    ) -> Result<UpdateChild> {
        self.check_bookkeeping(current)?;
        checked(self.update.is_none())?;
        let id = self.identity();
        checked(
            uuid(&header.project_id)? == id.project_id
                && uuid(&header.id)? == id.conversation_id
                && uuid(&turn.id)? == id.turn_id
                && uuid(&turn.command_id)? == id.request_id,
        )?;
        if let Some(value) = &evidence {
            checked(
                value.identity.project_id == id.project_id
                    && value.identity.conversation_id == id.conversation_id
                    && value.identity.turn_id == id.turn_id
                    && value.identity.originating_request_id == id.request_id,
            )?;
        }
        let bound = update::prepare_with_binding(
            &self.backend.service,
            &self.backend.session,
            &self.backend.blobs,
            header,
            id.request_id,
            mutation::TurnUpdate::Replace(turn),
            baseline,
        )?;
        let evidence_bytes = evidence
            .as_ref()
            .map(serde_json::to_vec)
            .transpose()
            .map_err(|e| e.to_string())?
            .map_or(0, |bytes| bytes.len());
        let bytes = bound
            .prepared
            .retained_body_bytes()
            .checked_add(bound.metadata_bytes)
            .and_then(|n| n.checked_add(evidence_bytes))
            .ok_or(INVALID)?;
        self.retained_bytes.checked_add(bytes).ok_or(INVALID)?;
        Ok(UpdateChild {
            bound,
            evidence,
            evidence_retained: false,
            receipt: None,
            bytes,
            observation: None,
            bookkeeping_complete: true,
            output: None,
        })
    }
    pub(super) fn retain_update(&mut self, child: UpdateChild) -> Result<Uuid> {
        checked(self.update.is_none())?;
        let id = child.id();
        self.update = Some(Box::new(child));
        Ok(id)
    }
    pub(super) fn publish_update(
        &mut self,
        current: &Backend,
        chat: &ChatService,
        child_id: Uuid,
    ) -> Result<()> {
        self.check_bookkeeping(current)?;
        self.same_backend(&chat.backend)?;
        let child = self
            .update
            .as_mut()
            .filter(|child| child.id() == child_id)
            .ok_or("Original child save is unavailable; it cannot be recreated from its ID.")?;
        if !child.evidence_retained {
            if let Some(evidence) = &child.evidence {
                // Existing delivery recovery uses this exact retained UUID; no
                // new observation is minted by a retry or after a lost ACK.
                chat.retain_chat_evidence(evidence)?;
            }
            child.evidence_retained = true;
        }
        // The native publisher authenticates its original receipt before any
        // baseline/body access. Evidence was durably retained before this first
        // attempt; retries never create another evidence event.
        let receipt = self
            .backend
            .service
            .publish_ordinary_history_update(
                &self.backend.session,
                &self.backend.blobs,
                &child.bound.prepared,
            )
            .map_err(|e| e.to_string())?;
        checked(receipt.publication_id == child_id)?;
        if let Some(old) = &child.receipt {
            checked(
                old.publication_id == receipt.publication_id
                    && old.receipt.revision == receipt.receipt.revision
                    && old.receipt.first_sequence == receipt.receipt.first_sequence
                    && old.receipt.last_sequence == receipt.receipt.last_sequence,
            )?;
        }
        child.receipt = Some(receipt);
        if let Some(observation) = &mut child.observation {
            // Marking native attempt precedes its activity/delivery effect. A
            // missing ACK stays unknown; receipt retry cannot reissue that call.
            self.backend
                .service
                .publish_ordinary_history_send_observation(
                    &self.backend.session,
                    &self.native,
                    observation,
                )
                .map_err(|e| e.to_string())?;
        }
        child.bookkeeping_complete = true;
        Ok(())
    }
    pub(super) fn verify_update(
        &self,
        child_id: Uuid,
        entry: &working_set::WorkingEntry,
    ) -> Result<()> {
        let child = self
            .update
            .as_ref()
            .filter(|child| {
                child.id() == child_id && child.receipt.is_some() && child.bookkeeping_complete
            })
            .ok_or("The original child save has no authenticated committed receipt.")?;
        if let Some(expected) = child.output {
            checked(self.output_parser.as_ref().ok_or(INVALID)?.correlation()? == expected)?;
        }
        child.bound.expected.matches(entry)
    }
    pub(super) fn complete_update(
        &mut self,
        child_id: Uuid,
        entry: &working_set::WorkingEntry,
    ) -> Result<usize> {
        self.verify_update(child_id, entry)?;
        let child = self.update.as_ref().ok_or(INVALID)?;
        let next_bytes = child
            .evidence
            .as_ref()
            .map(|evidence| serde_json::to_vec(&evidence.identity))
            .transpose()
            .map_err(|e| e.to_string())?
            .map_or(self.evidence_identity_bytes, |bytes| bytes.len());
        let removed = child
            .bytes
            .checked_add(self.evidence_identity_bytes)
            .and_then(|n| n.checked_sub(next_bytes))
            .ok_or(INVALID)?;
        // All fallible accounting precedes removal. Only the child is removed;
        // native Fresh/run/writer and the original Send survive terminal phases.
        if let Some((frame, effect, source)) = child.output {
            self.output_parser
                .as_mut()
                .ok_or(INVALID)?
                .complete_child(frame, effect, source)?;
        }
        let child = self.update.take().ok_or(INVALID)?;
        if let Some(evidence) = child.evidence {
            self.evidence_identity = Some(evidence.identity);
            self.evidence_identity_bytes = next_bytes;
        }
        Ok(removed)
    }

    pub(super) fn prepare_startup(
        &self,
        current: &Backend,
        profile: codeswitch_orchestrator::admission::conversation::RetainedConversationProfile,
        spec: codeswitch_providers::runner::CommandSpec,
        codex_home: PathBuf,
    ) -> Result<codeswitch_orchestrator::ordinary_history::PreparedOrdinaryStartup> {
        let input = self.startup_input(current)?;
        self.backend
            .service
            .prepare_ordinary_history_startup(
                &self.backend.session,
                &self.native,
                profile,
                spec,
                codex_home,
                input,
            )
            .map_err(|e| e.to_string())
    }
    pub(super) fn prepare_guarded_startup(
        &self,
        current: &Backend,
        profile: codeswitch_orchestrator::admission::conversation::RetainedConversationProfile,
        launch: codeswitch_orchestrator::admission::conversation::egress::NativeGuardedLaunch,
    ) -> Result<codeswitch_orchestrator::ordinary_history::PreparedOrdinaryStartup> {
        let input = self.startup_input(current)?;
        self.backend
            .service
            .prepare_guarded_ordinary_history_startup(
                &self.backend.session,
                &self.native,
                profile,
                launch,
                input,
            )
            .map_err(|e| e.to_string())
    }
    fn startup_input(
        &self,
        current: &Backend,
    ) -> Result<codeswitch_providers::ordinary_runtime_owner::CodexTurnInput> {
        self.check(current)?;
        checked(
            !self.fenced
                && self.original.provider == ChatProvider::Codex
                && self.prompt.native_session.is_none()
                && !self.original.parallel_enabled
                && self.original.selected_skill.is_none()
                && self.original.recall.is_none(),
        )?;
        let mut tools = provider::ExecutionProfile::default().dynamic_tools();
        if let Some(tools) = tools.as_array_mut() {
            tools.retain(|v| v["name"] != "propose_parallel_tasks");
        }
        Ok(
            codeswitch_providers::ordinary_runtime_owner::CodexTurnInput {
                prompt: self.prompt.context.clone(),
                model: self.launch_settings.model.clone(),
                effort: self.launch_settings.effort.clone(),
                coordinator_tools: tools,
            },
        )
    }
    pub(super) fn retain_startup(
        &mut self,
        prepared: codeswitch_orchestrator::ordinary_history::PreparedOrdinaryStartup,
    ) -> Result<()> {
        let next = self
            .retained_bytes
            .checked_add(prepared.retained_bytes())
            .ok_or(INVALID)?;
        self.backend
            .service
            .retain_ordinary_history_startup(&mut self.native, prepared)
            .map_err(|e| e.to_string())?;
        self.retained_bytes = next;
        Ok(())
    }
    pub(super) fn profile_authorization(
        &self,
        current: &Backend,
    ) -> Result<
        Option<
            codeswitch_orchestrator::admission::conversation::ConversationProfileAuthorizationView,
        >,
    > {
        self.check(current)?;
        self.backend
            .service
            .ordinary_history_startup_profile_authorization(&self.backend.session, &self.native)
            .map_err(|e| e.to_string())
    }
    pub(super) fn authorize_profile(&mut self, current: &Backend, challenge: Uuid) -> Result<()> {
        self.check(current)?;
        self.backend
            .service
            .authorize_ordinary_history_startup_profile(
                &self.backend.session,
                &mut self.native,
                challenge,
            )
            .map_err(|e| e.to_string())
    }
    pub(super) fn advance_startup(
        &mut self,
        current: &Backend,
    ) -> Result<codeswitch_orchestrator::ordinary_history::OrdinaryStartupProgress> {
        self.check(current)?;
        self.backend
            .service
            .advance_ordinary_history_startup(&self.backend.session, &mut self.native)
            .map_err(|e| e.to_string())
    }
    pub(super) fn admit_startup(
        &mut self,
        current: &Backend,
    ) -> Result<codeswitch_orchestrator::ordinary_history::OrdinaryStartupProgress> {
        self.check(current)?;
        self.backend
            .service
            .admit_ordinary_history_startup(&self.backend.session, &mut self.native)
            .map_err(|e| e.to_string())
    }
    pub(super) fn write_startup(
        &mut self,
        current: &Backend,
    ) -> Result<codeswitch_orchestrator::ordinary_history::OrdinaryStartupProgress> {
        self.check(current)?;
        self.backend
            .service
            .write_ordinary_history_startup(&self.backend.session, &mut self.native)
            .map_err(|e| e.to_string())
    }
    pub(super) fn stop_startup(&mut self) -> Result<()> {
        self.backend
            .service
            .stop_ordinary_history_startup(&mut self.native)
            .map_err(|e| e.to_string())
    }
    pub(super) fn advance_output_evidence(
        &mut self,
        current: &Backend,
    ) -> Result<codeswitch_orchestrator::ordinary_history::NativeOrdinaryOutputEvidenceProgress>
    {
        self.check_bookkeeping(current)?;
        self.backend
            .service
            .advance_ordinary_history_output_evidence(&self.backend.session, &mut self.native)
            .map_err(|e| e.to_string())
    }
    pub(super) fn publish_output_evidence(&mut self, current: &Backend) -> Result<()> {
        self.check_bookkeeping(current)?;
        self.backend
            .service
            .publish_ordinary_history_output_evidence(
                &self.backend.session,
                &self.backend.blobs,
                &mut self.native,
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub(super) fn capture_startup_output(
        &mut self,
        current: &Backend,
    ) -> Result<Option<codeswitch_orchestrator::ordinary_history::NativeOrdinaryOutputBatch>> {
        self.check_bookkeeping(current)?;
        self.backend
            .service
            .capture_ordinary_history_startup_output(&self.backend.session, &mut self.native)
            .map_err(|e| e.to_string())
    }
    pub(super) fn startup_output(
        &mut self,
        current: &Backend,
    ) -> Result<codeswitch_orchestrator::ordinary_history::OrdinaryStartupOutput> {
        self.check_bookkeeping(current)?;
        self.backend
            .service
            .ordinary_history_startup_output(&self.backend.session, &mut self.native)
            .map_err(|e| e.to_string())
    }

    fn check(&self, current: &Backend) -> Result<()> {
        checked(
            Arc::ptr_eq(&current.service, &self.backend.service)
                && Arc::ptr_eq(&current.session, &self.backend.session)
                && Arc::ptr_eq(&current.blobs, &self.backend.blobs)
                && current.workspace_root == self.backend.workspace_root,
        )?;
        self.fence.check(&self.backend)
    }
    pub(super) fn advance(&mut self, current: &Backend) -> Result<OrdinarySendDisposition> {
        if self.fenced {
            return Err(
                "Original send custody needs recovery; no native stage was repeated.".into(),
            );
        }
        if let Err(error) = self.check(current) {
            self.fenced = true;
            return Err(error);
        }
        self.backend
            .service
            .advance_ordinary_history_send(&self.backend.session, &mut self.native)
            .map_err(|error| error.to_string())
    }
    pub(super) fn recover_publication(
        &mut self,
        current: &Backend,
    ) -> Result<OrdinarySendDisposition> {
        self.check(current)?;
        self.backend
            .service
            .recover_ordinary_history_send_publication(&self.backend.session, &mut self.native)
            .map_err(|error| error.to_string())
    }
}

/// Resolves only existing native copies. All work before ledger insertion is
/// read-only; durable original start/reservation/run/publication occurs later.
pub(super) fn prepare(current: &Backend, consumed: ConsumedArchivePreparation) -> Result<Send> {
    let (backend, original, native, fence) = consumed.into_send_parts(current)?;
    let project = native.project_id();
    let mut source = None;
    if original.conversation_id.is_some() {
        let observed = backend
            .service
            .ordinary_history_working_view(
                &backend.session,
                &backend.blobs,
                project,
                native.conversation_id(),
            )
            .map_err(|e| e.to_string())?;
        let ArchiveRecordRead::Present(content) = observed.content.map_err(|e| e.to_string())?
        else {
            return Err("Original conversation content requires recovery.".into());
        };
        let ArchiveRecordRead::Present(active) = observed.active.map_err(|e| e.to_string())? else {
            return Err("Original conversation ownership requires recovery.".into());
        };
        checked(
            active.record.identity.is_none()
                && active.epoch == content.conversation.epoch
                && active.lifecycle_revision == content.conversation.lifecycle_revision,
        )?;
        let header = decode_conversation(&content.conversation)?;
        let value = header.decoded().conversation_without_turns();
        checked(value.provider == original.provider)?;
        if value.checkpoint.is_some() {
            return Err("Archived handoff activation must be verified by its original native owner before sending.".into());
        }
        if let Some(first) = &content.conversation.record.first_turn {
            if backend
                .service
                .is_learning_evaluation_run(&backend.session, first.turn_id)
                .map_err(|e| e.to_string())?
            {
                return Err(
                    "Evaluation conversations are immutable. Start a separate chat.".into(),
                );
            }
        }
        source = Some(content.conversation);
    }
    let prior = source.as_ref().map(decode_conversation).transpose()?;
    let prior = prior
        .as_ref()
        .map(|value| value.decoded().conversation_without_turns());
    let settings = original.settings.clone().unwrap_or_default();
    settings.validate_shape()?;
    // Positive capability discovery must come from the accepting runtime owner.
    // Until connected, refuse settings that need a catalogue/default reset;
    // no copied Models/renderer choice can stand in for that native observation.
    if settings != ModelSettings::default()
        || prior.is_some_and(|value| value.settings != ModelSettings::default())
    {
        return Err("Archived model selection requires the qualified native runtime owner.".into());
    }
    let selected = if let Some(binding) = prior.and_then(|value| value.working_copy.as_ref()) {
        checked(
            original
                .working_copy_id
                .as_deref()
                .is_none_or(|id| id == binding.working_copy_id),
        )?;
        binding.working_copy_id.clone()
    } else if let Some(id) = &original.working_copy_id {
        id.clone()
    } else {
        return Err("Choose an existing working copy. Automatic peer creation requires an original-request copy intent.".into());
    };
    let resolved = backend
        .service
        .resolve_working_copy(&backend.session, project, &selected)
        .map_err(|e| e.to_string())?;
    if let Some(old) = prior {
        checked(
            old.working_copy.as_ref() == Some(&resolved.binding)
                && old.working_copy_root.as_deref() == Some(resolved.root.as_path()),
        )?;
    }
    let prompt = replay::prepare(
        &backend.service,
        &backend.session,
        &backend.blobs,
        source.as_ref().map_or(
            replay::PromptSource::NewConversation,
            replay::PromptSource::Existing,
        ),
        &original.prompt,
    )?;
    let mut header = prior.cloned().unwrap_or_else(|| Conversation {
        id: native.conversation_id().to_string(),
        project_id: project.to_string(),
        title: original
            .prompt
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(80)
            .collect(),
        updated_at: now(),
        turns: vec![],
        provider: original.provider,
        native_session: None,
        working_copy: Some(resolved.binding.clone()),
        working_copy_root: Some(resolved.root.clone()),
        checkpoint: None,
        legacy_history: None,
        settings: settings.clone(),
    });
    header.updated_at = now();
    header.settings = settings.clone();
    let turn = Turn {
        id: native.turn_id().to_string(),
        command_id: native.request_id().to_string(),
        prompt: original.prompt.clone(),
        phase: Phase::Queued,
        events: vec![],
        usage: None,
        error: None,
        requests: vec![],
        message_events: BTreeMap::new(),
        parallel_enabled: original.parallel_enabled,
        working_copy_id: original.working_copy_id.clone(),
        selected_skill: original.selected_skill.clone(),
        recall: original.recall.clone(),
        skill_delivery: None,
        recall_manifest: None,
        requested_settings: settings.clone(),
        launch_settings: settings,
        effective_model: None,
        effective_effort: None,
    };
    fence.check(&backend)?;
    let append = append::prepare(
        &backend.service,
        &backend.session,
        &backend.blobs,
        native,
        append::AppendInput {
            original: &original,
            working_copy: &resolved.binding,
            working_copy_root: &resolved.root,
            header: &header,
            turn: &turn,
        },
    )?;
    let native = backend
        .service
        .prepare_ordinary_history_send(&backend.session, append, &resolved.binding, &resolved.root)
        .map_err(|e| e.to_string())?;
    let retained_bytes = native
        .retained_bytes()
        .checked_add(fence.retained_bytes()?)
        .ok_or("Native send custody exceeds the pending byte budget")?
        .checked_add(
            serde_json::to_vec(&original)
                .map_err(|e| e.to_string())?
                .len(),
        )
        .and_then(|size| size.checked_add(prompt.context.len()))
        .and_then(|size| size.checked_add(serde_json::to_vec(&prompt.native_session).ok()?.len()))
        .ok_or("Native send custody exceeds the pending byte budget")?;
    Ok(Send {
        backend,
        fence,
        original,
        native,
        prompt,
        launch_settings: turn.launch_settings.clone(),
        retained_bytes,
        fenced: false,
        update: None,
        evidence_identity: None,
        evidence_identity_bytes: 0,
        output_parser: None,
    })
}
