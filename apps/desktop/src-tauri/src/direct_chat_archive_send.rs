//! Native ordinary send custody in the existing pending publication ledger.
//! No archived IPC/activation/legacy perform path is connected by this module.
use super::*;
use crate::direct_chat::preparation::archive::{ArchiveSendFence, ConsumedArchivePreparation};
use codeswitch_orchestrator::ordinary_history::{NativeOrdinarySend, OrdinarySendDisposition};
use codeswitch_storage::ordinary_archive::ArchiveRecordRead;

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
    retained_bytes: usize,
    fenced: bool,
}
impl Send {
    pub(super) fn identity(&self) -> &RequestIdentity {
        self.native.identity()
    }
    pub(super) fn retained_bytes(&self) -> usize {
        self.retained_bytes
    }
    pub(super) fn disposition(&self) -> OrdinarySendDisposition {
        if self.fenced {
            OrdinarySendDisposition::RecoveryRequired
        } else {
            self.native.disposition()
        }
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
                .evaluation_run_context(&backend.session, first.turn_id)
                .map_err(|e| e.to_string())?
                .is_some()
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
        skill_delivery: None,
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
        retained_bytes,
        fenced: false,
    })
}
