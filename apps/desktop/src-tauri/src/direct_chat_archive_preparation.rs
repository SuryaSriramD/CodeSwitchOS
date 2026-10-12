//! Internal preparation custody for a future activated writer consumer. These
//! functions are not routed from IPC while archived sending remains unavailable.
//! No provider inspection, native tool discovery, copy, claim or publication runs.
#![allow(dead_code)]
use super::*;
use codeswitch_orchestrator::{
    connections::{ConnectionStatus, ProviderConnection},
    ordinary_history::{NativeOrdinaryRequest, OrdinaryHistoryMode},
};
use codeswitch_storage::ordinary_archive::{
    ArchiveRecordRead, IndexedConversationRecord, RecoveryReason,
};

const STALE: &str = "The original native preparation is no longer current. Inspect its exact historical status; it cannot be submitted again.";
const INTERNAL_ONLY: &str =
    "Archived message preparation requires the activated native writer path.";
const ENTRY_BYTES: usize = 256 * 1024;
const CONNECTION_BYTES: usize = 8192;

/// A saved connection is only a negative fence. It is not a fresh account
/// observation, measured runtime, qualification seal or inference admission.
#[derive(PartialEq)]
struct ConnectionObservation {
    expected_protocol: String,
    saved: Option<ProviderConnection>,
}
#[derive(PartialEq)]
struct HeaderObservation {
    epoch: Uuid,
    lifecycle: u64,
    revision: u64,
    record: IndexedConversationRecord,
}
pub(super) struct ArchiveIntent {
    backend: Backend,
    lifecycle: Arc<Lifecycle>,
    native: NativeOrdinaryRequest,
    input: SendRequest,
    created: Instant,
    mode: OrdinaryHistoryMode,
    connection: ConnectionObservation,
    header: Option<HeaderObservation>,
    launch: Option<crate::direct_chat::archive_codec::pending::worker::PreparedLaunch>,
}
impl ArchiveIntent {
    pub(super) fn input(&self) -> &SendRequest {
        &self.input
    }
    pub(super) fn created(&self) -> Instant {
        self.created
    }
    fn current(&self, current: &Backend, at: Instant) -> Result<()> {
        require(
            at.saturating_duration_since(self.created) < PREPARED_TTL
                && !self.lifecycle.closing.load(Ordering::SeqCst)
                && Arc::ptr_eq(&self.backend.service, &current.service)
                && Arc::ptr_eq(&self.backend.session, &current.session)
                && Arc::ptr_eq(&self.backend.blobs, &current.blobs)
                && self.backend.workspace_root == current.workspace_root,
        )?;
        require(
            current
                .service
                .ordinary_history_mode(&current.session)
                .map_err(|e| e.to_string())?
                == self.mode,
        )?;
        // This read checks the actual current Core/project/lifecycle. Its unused
        // observation is never returned as an admission or claim capability.
        require(matches!(
            current
                .service
                .ordinary_history_request_identity(
                    &current.session,
                    self.native.project_id(),
                    self.native.request_id()
                )
                .map_err(|e| e.to_string())?,
            ArchiveRecordRead::RecoveryRequired {
                reason: RecoveryReason::RequestNotOccupied
            }
        ))?;
        require(connection(current, self.input.provider)? == self.connection)?;
        require(header(current, &self.input)? == self.header)?;
        require(
            current
                .service
                .ordinary_history_mode(&current.session)
                .map_err(|e| e.to_string())?
                == self.mode,
        )
    }
}

/// Non-Clone, non-Serde original owner yielded only after removing the registry
/// entry. Loss/panic/restart cannot rebuild it from PreparedMessage or UUIDs.
pub(in crate::direct_chat) struct ConsumedArchivePreparation {
    original: ArchiveIntent,
}
impl ConsumedArchivePreparation {
    pub(in crate::direct_chat) fn take_launch(
        &mut self,
    ) -> Result<crate::direct_chat::archive_codec::pending::worker::PreparedLaunch> {
        self.original
            .launch
            .take()
            .ok_or_else(|| "The original qualified runtime preparation is unavailable.".into())
    }
    pub(in crate::direct_chat) fn input(&self) -> &SendRequest {
        &self.original.input
    }
    pub(in crate::direct_chat) fn conversation_id(&self) -> Uuid {
        self.original.native.conversation_id()
    }
    pub(in crate::direct_chat) fn turn_id(&self) -> Uuid {
        self.original.native.turn_id()
    }
    /// Move all original custody to the native publisher, once. The recipient
    /// must retain Backend's application lease through append/pending ownership
    /// and still obtain separate qualified provider/account/spending admission.
    pub(in crate::direct_chat) fn into_original(
        self,
        current: &Backend,
    ) -> Result<(Backend, SendRequest, NativeOrdinaryRequest)> {
        self.take_at(current, Instant::now())
    }
    pub(in crate::direct_chat) fn into_send_parts(
        self,
        current: &Backend,
    ) -> Result<(
        Backend,
        SendRequest,
        NativeOrdinaryRequest,
        ArchiveSendFence,
    )> {
        self.original.current(current, Instant::now())?;
        let ArchiveIntent {
            backend,
            input,
            native,
            lifecycle,
            mode,
            connection,
            ..
        } = self.original;
        let fence = ArchiveSendFence {
            service: Arc::clone(&backend.service),
            session: Arc::clone(&backend.session),
            blobs: Arc::clone(&backend.blobs),
            workspace_root: backend.workspace_root.clone(),
            project: native.project_id(),
            request: native.request_id(),
            provider: input.provider,
            lifecycle,
            mode,
            connection,
        };
        Ok((backend, input, native, fence))
    }
    fn take_at(
        self,
        current: &Backend,
        at: Instant,
    ) -> Result<(Backend, SendRequest, NativeOrdinaryRequest)> {
        self.original.current(current, at)?;
        let ArchiveIntent {
            backend,
            input,
            native,
            ..
        } = self.original;
        Ok((backend, input, native))
    }
}
/// Exact original negative fences survive custody transfer into the native
/// send ledger. This observation is not account/runtime/inference admission.
pub(in crate::direct_chat) struct ArchiveSendFence {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    blobs: Arc<codeswitch_storage::BlobStore>,
    workspace_root: std::path::PathBuf,
    project: Uuid,
    request: Uuid,
    provider: ChatProvider,
    lifecycle: Arc<Lifecycle>,
    mode: OrdinaryHistoryMode,
    connection: ConnectionObservation,
}
impl ArchiveSendFence {
    pub(in crate::direct_chat) fn retained_bytes(&self) -> Result<usize> {
        Ok(serde_json::to_vec(&(
            &self.connection.saved,
            &self.connection.expected_protocol,
            &self.workspace_root,
            self.project,
            self.request,
        ))
        .map_err(|error| error.to_string())?
        .len())
    }
    pub(in crate::direct_chat) fn check(&self, backend: &Backend) -> Result<()> {
        require(
            !self.lifecycle.closing.load(Ordering::SeqCst)
                && Arc::ptr_eq(&self.service, &backend.service)
                && Arc::ptr_eq(&self.session, &backend.session)
                && Arc::ptr_eq(&self.blobs, &backend.blobs)
                && self.workspace_root == backend.workspace_root,
        )?;
        require(
            backend
                .service
                .ordinary_history_mode(&backend.session)
                .map_err(|e| e.to_string())?
                == self.mode,
        )?;
        // Occupied is expected after publication; only the exact native scope
        // check matters here. Neither branch is exposed as dispatch authority.
        let identity = backend
            .service
            .ordinary_history_request_identity(&backend.session, self.project, self.request)
            .map_err(|e| e.to_string())?;
        require(matches!(
            identity,
            ArchiveRecordRead::Present(_)
                | ArchiveRecordRead::RecoveryRequired {
                    reason: RecoveryReason::RequestNotOccupied
                }
        ))?;
        require(connection(backend, self.provider)? == self.connection)
    }
}
fn require(condition: bool) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(STALE.into())
    }
}
fn kind(provider: ChatProvider) -> codeswitch_providers::ProviderKind {
    match provider {
        ChatProvider::Codex => codeswitch_providers::ProviderKind::Codex,
        ChatProvider::Claude => codeswitch_providers::ProviderKind::Claude,
    }
}
fn connection(backend: &Backend, provider: ChatProvider) -> Result<ConnectionObservation> {
    let registry = backend.service.connections().map_err(|e| e.to_string())?;
    let mut rows = registry
        .connections
        .into_iter()
        .filter(|row| row.provider == kind(provider));
    let saved = rows.next();
    require(rows.next().is_none())?;
    if let Some(row) = &saved {
        require(
            Uuid::parse_str(&row.id).is_ok_and(|id| !id.is_nil() && id.to_string() == row.id)
                && row.generation > 0
                && row.account_fingerprint.len() == 64
                && row
                    .account_fingerprint
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                && !row.version.is_empty()
                && row.version.len() <= 256
                && row.status == ConnectionStatus::Connected
                && serde_json::to_vec(row).map_err(|e| e.to_string())?.len() <= CONNECTION_BYTES,
        )?;
    }
    Ok(ConnectionObservation {
        expected_protocol: provider.version().into(),
        saved,
    })
}
fn header(backend: &Backend, input: &SendRequest) -> Result<Option<HeaderObservation>> {
    let Some(selected) = input.conversation_id.as_deref() else {
        return Ok(None);
    };
    let observed = backend
        .service
        .ordinary_history_working_view(
            &backend.session,
            &backend.blobs,
            uuid(&input.project_id)?,
            uuid(selected)?,
        )
        .map_err(|e| e.to_string())?;
    let ArchiveRecordRead::Present(content) = observed.content.map_err(|e| e.to_string())? else {
        return Err(STALE.into());
    };
    let decoded = archive_codec::decode_conversation(&content.conversation)?;
    let conversation = decoded.decoded().conversation_without_turns();
    require(
        conversation.project_id == input.project_id
            && conversation.id == selected
            && conversation.provider == input.provider,
    )?;
    if let Some(copy) = input.working_copy_id.as_deref() {
        require(
            conversation
                .working_copy
                .as_ref()
                .is_some_and(|binding| binding.working_copy_id == copy),
        )?;
    }
    Ok(Some(HeaderObservation {
        epoch: content.conversation.epoch,
        lifecycle: content.conversation.lifecycle_revision,
        revision: content.conversation.revision,
        record: content.conversation.record,
    }))
}

impl PreparedIntents {
    /// Internal only. The existing Legacy IPC path remains unchanged.
    pub(in crate::direct_chat) fn prepare_archive(
        &mut self,
        backend: Backend,
        lifecycle: Arc<Lifecycle>,
        request: PrepareRequest,
    ) -> Result<PreparedMessage> {
        self.prepare_archive_at(backend, lifecycle, request, Instant::now())
    }
    fn prepare_archive_at(
        &mut self,
        backend: Backend,
        lifecycle: Arc<Lifecycle>,
        request: PrepareRequest,
        at: Instant,
    ) -> Result<PreparedMessage> {
        require(!lifecycle.closing.load(Ordering::SeqCst))?;
        self.entries
            .retain(|_, entry| at.saturating_duration_since(entry.created()) < PREPARED_TTL);
        if self.entries.len() >= MAX_PREPARED {
            return Err(
                "Too many unsubmitted messages are prepared. Wait before preparing another.".into(),
            );
        }
        let mut input = request.freeze()?;
        let mode = backend
            .service
            .ordinary_history_mode(&backend.session)
            .map_err(|e| e.to_string())?;
        if !matches!(mode, OrdinaryHistoryMode::Activated { .. }) {
            return Err(INTERNAL_ONLY.into());
        }
        let connection = connection(&backend, input.provider)?;
        let header = header(&backend, &input)?;
        let native = backend
            .service
            .mint_ordinary_history_request(
                &backend.session,
                uuid(&input.project_id)?,
                input.conversation_id.as_deref().map(uuid).transpose()?,
            )
            .map_err(|e| e.to_string())?;
        input.command_id = native.request_id().to_string();
        // Derived worst-case bound keeps every valid32KiB prompt, including
        // JSON escapes;64 entries bound canonical retained input to16MiB.
        let retained = serde_json::to_vec(&input)
            .map_err(|e| e.to_string())?
            .len()
            .checked_add(connection.saved.as_ref().map_or(Ok(0), |row| {
                serde_json::to_vec(row)
                    .map(|b| b.len())
                    .map_err(|e| e.to_string())
            })?)
            .ok_or(STALE)?
            .checked_add(header.as_ref().map_or(Ok(0), |value| {
                serde_json::to_vec(&value.record)
                    .map(|b| b.len())
                    .map_err(|e| e.to_string())
            })?)
            .ok_or(STALE)?;
        require(retained <= ENTRY_BYTES)?;
        let entry = ArchiveIntent {
            backend,
            lifecycle,
            native,
            input: input.clone(),
            created: at,
            mode,
            connection,
            header,
            launch: None,
        };
        entry.current(&entry.backend, at)?;
        let intent_id = Uuid::new_v4().to_string();
        self.entries
            .insert(intent_id.clone(), PreparedEntry::Archive(Box::new(entry)));
        Ok(PreparedMessage { intent_id, input })
    }
    /// Called by a genuine native qualification owner, never by an IPC profile
    /// decoder. Both sealed values become part of this exact prepared input.
    pub(in crate::direct_chat) fn prepare_archive_qualified(
        &mut self,
        backend: Backend,
        lifecycle: Arc<Lifecycle>,
        request: PrepareRequest,
        launch: crate::direct_chat::archive_codec::pending::worker::PreparedLaunch,
    ) -> Result<PreparedMessage> {
        let at = Instant::now();
        self.entries
            .retain(|_, entry| at.saturating_duration_since(entry.created()) < PREPARED_TTL);
        let retained = self
            .entries
            .values()
            .try_fold(launch.retained_bytes(), |n, entry| {
                let bytes = match entry {
                    PreparedEntry::Archive(entry) => {
                        entry.launch.as_ref().map_or(0, |v| v.retained_bytes())
                    }
                    PreparedEntry::Legacy(_) => 0,
                };
                n.checked_add(bytes).ok_or(STALE)
            })?;
        require(retained <= 64 * 1024 * 1024)?;
        let prepared = self.prepare_archive_at(backend, lifecycle, request, at)?;
        let Some(PreparedEntry::Archive(entry)) = self.entries.get_mut(&prepared.intent_id) else {
            return Err(STALE.into());
        };
        entry.launch = Some(launch);
        Ok(prepared)
    }
    pub(in crate::direct_chat) fn has_archive_launch(&self, intent: &str) -> bool {
        matches!(self.entries.get(intent), Some(PreparedEntry::Archive(entry)) if entry.launch.is_some())
    }
    /// None means exact historical lookup only. It never means unused/Fresh.
    pub(in crate::direct_chat) fn consume_archive(
        &mut self,
        current: &Backend,
        request: &SubmitRequest,
    ) -> Result<Option<ConsumedArchivePreparation>> {
        self.consume_archive_at(current, request, Instant::now())
    }
    fn consume_archive_at(
        &mut self,
        current: &Backend,
        request: &SubmitRequest,
        at: Instant,
    ) -> Result<Option<ConsumedArchivePreparation>> {
        uuid(&request.intent_id)?;
        uuid(&request.input.command_id)?;
        let Some(entry) = self.entries.get(&request.intent_id) else {
            return Ok(None);
        };
        require(
            serde_json::to_value(entry.input()).map_err(|e| e.to_string())?
                == serde_json::to_value(&request.input).map_err(|e| e.to_string())?,
        )?;
        // Remove before current checks and before yielding any native owner.
        let Some(PreparedEntry::Archive(entry)) = self.entries.remove(&request.intent_id) else {
            return Ok(None);
        };
        if entry.current(current, at).is_err() {
            return Ok(None);
        }
        Ok(Some(ConsumedArchivePreparation { original: *entry }))
    }
}

/// The only fallback for an unknown, spent or stale preparation. Protected
/// occupied identity is required before a Status can be returned; no new ID,
/// blank selected conversation or absent body can authorize a new attempt.
pub(in crate::direct_chat) fn recover_original(
    backend: &Backend,
    request: &SubmitRequest,
) -> Result<Status> {
    let project = uuid(&request.input.project_id)?;
    let command = uuid(&request.input.command_id)?;
    let mode = backend
        .service
        .ordinary_history_mode(&backend.session)
        .map_err(|e| e.to_string())?;
    if !matches!(mode, OrdinaryHistoryMode::Activated { .. }) {
        return Err(STALE.into());
    }
    let ArchiveRecordRead::Present(identity) = backend
        .service
        .ordinary_history_request_identity(&backend.session, project, command)
        .map_err(|e| e.to_string())?
    else {
        return Err(STALE.into());
    };
    require(
        request
            .input
            .conversation_id
            .as_deref()
            .is_none_or(|id| id == identity.conversation_id.to_string()),
    )?;
    let result = archive_codec::status::read(
        backend,
        &StatusRequest {
            project_id: project.to_string(),
            conversation_id: Some(identity.conversation_id.to_string()),
            command_id: Some(command.to_string()),
            provider: request.input.provider,
        },
    )?;
    require(
        backend
            .service
            .ordinary_history_mode(&backend.session)
            .map_err(|e| e.to_string())?
            == mode,
    )?;
    Ok(result)
}

// Deterministic clocks are test-private; production callers cannot extend TTL.
#[cfg(test)]
pub(in crate::direct_chat) fn prepare_at(
    registry: &mut PreparedIntents,
    backend: Backend,
    lifecycle: Arc<Lifecycle>,
    request: PrepareRequest,
    at: Instant,
) -> Result<PreparedMessage> {
    registry.prepare_archive_at(backend, lifecycle, request, at)
}
#[cfg(test)]
pub(in crate::direct_chat) fn consume_at(
    registry: &mut PreparedIntents,
    backend: &Backend,
    request: &SubmitRequest,
    at: Instant,
) -> Result<Option<ConsumedArchivePreparation>> {
    registry.consume_archive_at(backend, request, at)
}
#[cfg(test)]
pub(in crate::direct_chat) fn take_at(
    value: ConsumedArchivePreparation,
    backend: &Backend,
    at: Instant,
) -> Result<(Backend, SendRequest, NativeOrdinaryRequest)> {
    value.take_at(backend, at)
}

#[cfg(test)]
pub(in crate::direct_chat) fn consume_legacy_at(
    registry: &mut PreparedIntents,
    request: &SubmitRequest,
    epoch: (Uuid, u64),
    at: Instant,
) -> Result<Option<SendRequest>> {
    registry.consume(request, epoch, at)
}
#[cfg(test)]
pub(in crate::direct_chat) fn prepare_legacy_at(
    registry: &mut PreparedIntents,
    request: PrepareRequest,
    epoch: (Uuid, u64),
    at: Instant,
) -> Result<PreparedMessage> {
    registry.prepare(request.freeze()?, epoch, at)
}
