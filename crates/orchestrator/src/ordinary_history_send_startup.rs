//! The existing Send retains the exact qualified recipe before launch, and the
//! actual process/transmission afterward. No PID/profile-row adoption or second
//! startup exists. Production has no accepting qualification producer yet.
use super::*;
use crate::admission::conversation::egress::{responses::ResponsesActivation, NativeGuardedLaunch};
use crate::admission::conversation::{
    ConversationOwners, ConversationProfileAuthorization, ConversationProfileAuthorizationView,
    ConversationPurpose, ConversationSubmission, ConversationTransmission,
    ConversationUsageApproval, RetainedConversationProfile,
};
use codeswitch_providers::{
    ordinary_runtime_owner::{
        BootstrapObservation, ClaudeTurnInput, CodexTurnInput, NativeInitialFrame,
        OrdinaryRuntimeIdentity, OrdinaryRuntimeOwner,
    },
    runner::{CommandSpec, OutputChunk, ProcessOutcome},
    ProviderKind,
};
use std::collections::VecDeque;
#[path = "ordinary_history_send_output.rs"]
mod output;
pub use output::{
    NativeOrdinaryOutputBatch, NativeOrdinaryOutputChildSource, NativeOrdinaryOutputCodec,
    NativeOrdinaryOutputEvidenceProgress, NativeOrdinaryOutputInspection, OrdinaryOutputCodecBody,
    OrdinaryOutputCodecInput, PreparedNativeOrdinaryOutputChild,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrdinaryStartupProgress {
    Prepared,
    ProfileAuthorizationRequired,
    Metadata,
    NewSession,
    ReadyForAdmission,
    UsageApprovalRequired,
    InputHeld,
    InputSent,
    RecoveryRequired,
}
/// Physical transport facts only, independent of provider terminal protocol
/// evidence. None of these observations settles a writer or admission attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrdinaryStartupCleanup {
    Pending,
    Drained {
        stream_complete: bool,
        capture_complete: bool,
        cancelled: bool,
        timed_out: bool,
    },
    Failed,
}
pub struct OrdinaryStartupOutput {
    pub chunks: VecDeque<OutputChunk>,
    pub exit_status: Option<std::process::ExitStatus>,
    pub cleanup: OrdinaryStartupCleanup,
}
/// Opaque immutable recipe, retained in the same pending byte budget before
/// startup effects. It has no serializer or constructor from a startup UUID.
pub struct PreparedOrdinaryStartup {
    service: Arc<CoordinatorService>,
    core: (Uuid, u64),
    original: RequestIdentity,
    profile: RetainedConversationProfile,
    spec: CommandSpec,
    guarded: Option<Box<NativeGuardedLaunch>>,
    codex_home: PathBuf,
    input: Option<StartupInput>,
    request: ConversationSubmission,
    profile_consent: Option<StartupProfileConsent>,
    bytes: usize,
}
struct StartupProfileConsent {
    original_request: ConversationSubmission,
    challenge: ConversationProfileAuthorization,
    applied: bool,
}
// Content selection only; provider identity and actual profile remain separately
// checked against this original Send before durable stage5 or process creation.
enum StartupInput {
    Codex(Box<CodexTurnInput>),
    Claude(Box<ClaudeTurnInput>),
}
impl StartupInput {
    fn provider(&self) -> ProviderKind {
        match self {
            Self::Codex(_) => ProviderKind::Codex,
            Self::Claude(_) => ProviderKind::Claude,
        }
    }
    fn prompt(&self) -> &str {
        match self {
            Self::Codex(v) => &v.prompt,
            Self::Claude(v) => v.prompt(),
        }
    }
    fn retained_bytes(&self) -> std::io::Result<usize> {
        match self {
            Self::Codex(v) => v.retained_bytes(),
            Self::Claude(v) => v.retained_bytes(),
        }
    }
    fn settings(&self) -> serde_json::Value {
        match self {
            // Preserve the original Codex settings commitment byte-for-byte.
            Self::Codex(v) => serde_json::json!([v.model, v.effort, v.coordinator_tools]),
            Self::Claude(v) => v.settings(),
        }
    }
}
impl PreparedOrdinaryStartup {
    pub fn retained_bytes(&self) -> usize {
        self.bytes
    }
}
pub(super) struct NativeOrdinaryStartup {
    prepared: PreparedOrdinaryStartup,
    progress: OrdinaryStartupProgress,
    process: Option<OrdinaryRuntimeOwner>,
    process_identity: Option<OrdinaryRuntimeIdentity>,
    initial_frame: Option<NativeInitialFrame>,
    transmission: Option<ConversationTransmission>,
    usage: Option<ConversationUsageApproval>,
    usage_prepared: bool,
    shutdown_attempted: bool,
    shutdown: Option<std::io::Result<ProcessOutcome>>,
    shutdown_chunks: VecDeque<OutputChunk>,
    terminal_status: Option<std::process::ExitStatus>,
    output_uncertain: bool,
    output_sequence: u64,
    output_batch: Option<Arc<output::RetainedOutput>>,
    output_evidence: Option<output::OutputEvidence>,
}
#[path = "ordinary_history_send_profile_consent.rs"]
mod profile_consent;

impl CoordinatorService {
    /// Pure preparation from the genuine live qualification. It does not grant
    /// project consent, loosen limits, run a probe or publish/claim anything.
    pub fn prepare_ordinary_history_startup(
        self: &Arc<Self>,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        profile: RetainedConversationProfile,
        spec: CommandSpec,
        codex_home: PathBuf,
        input: CodexTurnInput,
    ) -> Result<PreparedOrdinaryStartup> {
        self.prepare_startup_recipe(
            session,
            owner,
            profile,
            spec,
            codex_home,
            StartupInput::Codex(Box::new(input)),
            None,
        )
    }
    /// Retains Claude's exact native new-session input under the same stage5,
    /// original writer/run/Fresh and spending path. This is NOT an accepting
    /// qualifier: current same-process metadata lacks exact organization ID,
    /// so advance refuses before any user frame/admission/Fresh consumption.
    pub fn prepare_claude_ordinary_history_startup(
        self: &Arc<Self>,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        profile: RetainedConversationProfile,
        spec: CommandSpec,
        input: ClaudeTurnInput,
    ) -> Result<PreparedOrdinaryStartup> {
        input.validate_launch(&spec).map_err(persist)?;
        let root = spec.cwd.clone();
        self.prepare_startup_recipe(
            session,
            owner,
            profile,
            spec,
            root,
            StartupInput::Claude(Box::new(input)),
            None,
        )
    }
    /// The same original Send owns this native fixed recipe; no different run,
    /// admission path, persisted-profile reconstruction or activation is added.
    pub fn prepare_guarded_ordinary_history_startup(
        self: &Arc<Self>,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        profile: RetainedConversationProfile,
        guarded: NativeGuardedLaunch,
        input: CodexTurnInput,
    ) -> Result<PreparedOrdinaryStartup> {
        guarded.factory().verify().map_err(persist)?;
        let spec = guarded.factory().specification().clone();
        let home = guarded.factory().codex_home().to_path_buf();
        self.prepare_startup_recipe(
            session,
            owner,
            profile,
            spec,
            home,
            StartupInput::Codex(Box::new(input)),
            Some(Box::new(guarded)),
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn prepare_startup_recipe(
        self: &Arc<Self>,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
        profile: RetainedConversationProfile,
        spec: CommandSpec,
        codex_home: PathBuf,
        input: StartupInput,
        guarded: Option<Box<NativeGuardedLaunch>>,
    ) -> Result<PreparedOrdinaryStartup> {
        ensure(
            owner.startup.is_none()
                && owner.startup_binding.is_none()
                && owner.disposition == OrdinarySendDisposition::FreshRetained
                && owner.fresh.is_some(),
        )?;
        let expected_provider = match input.provider() {
            ProviderKind::Codex => ArchiveProvider::Codex,
            ProviderKind::Claude => ArchiveProvider::Claude,
        };
        ensure(
            profile.provider() == input.provider() && owner.original.provider == expected_provider,
        )?;
        let network_bytes = guarded.as_ref().map_or(0, |g| g.network_bytes());
        let guarded_bytes = guarded
            .as_ref()
            .map(|g| g.retained_bytes())
            .transpose()?
            .unwrap_or(0);
        let profile_bytes = profile.retained_bytes()?;
        let bytes = input
            .retained_bytes()
            .map_err(persist)?
            .checked_add(specification_bytes(&spec)?)
            .and_then(|n| n.checked_add(guarded_bytes))
            .and_then(|n| n.checked_add(profile_bytes))
            .and_then(|n| n.checked_add(std::mem::size_of::<PreparedOrdinaryStartup>()))
            .and_then(|n| n.checked_add(codex_home.as_os_str().len()))
            .and_then(|n| n.checked_add(2 * 1024 * 1024))
            .ok_or_else(|| invalid("Original startup exceeds its pending budget."))?;
        ensure(
            input.prompt().len() <= 128 * 1024
                && bytes <= (3 * 1024 * 1024usize).saturating_add(network_bytes)
                && codex_home.is_absolute()
                && codex_home.as_os_str().len() <= 32 * 1024
                && spec.max_output_bytes > 0
                && spec.max_output_bytes <= 1024 * 1024,
        )?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.validate_send_owner(&gate, session, owner)?;
        self.authenticate_send_journal(&gate, owner)?;
        let lifecycle = crate::project_lifecycle::active_project_fence(
            &self.store,
            owner.identity().project_id,
        )?;
        let request = ConversationSubmission {
            command_id: format!("ordinary-send-inference:{}", owner.identity().request_id),
            dispatch_id: Uuid::new_v4(),
            profile_id: profile.profile_id(),
            purpose: ConversationPurpose::DirectedTurn,
            conversation_id: owner.identity().conversation_id,
            lifecycle_generation: lifecycle.generation,
            context_digest: body_ref(input.prompt().as_bytes()).hash,
            settings_digest: body_ref(&serde_json::to_vec(&input.settings()).map_err(persist)?)
                .hash,
            acknowledgment_id: None,
        };
        let owners = original_owners(owner)?;
        let challenge = self.prepare_retained_conversation_consent(
            &gate,
            session,
            &owners,
            &request,
            &profile,
            &spec,
            guarded.as_deref().map(NativeGuardedLaunch::factory),
        )?;
        let profile_consent = challenge.map(|challenge| StartupProfileConsent {
            original_request: request.clone(),
            challenge,
            applied: false,
        });
        let consent_bytes = profile_consent
            .as_ref()
            .map(|consent| -> Result<usize> {
                consent
                    .challenge
                    .retained_bytes()?
                    .checked_add(
                        serde_json::to_vec(&consent.original_request)
                            .map_err(persist)?
                            .len(),
                    )
                    .ok_or_else(|| {
                        invalid("Original provider consent exceeds its retained budget.")
                    })
            })
            .transpose()?
            .unwrap_or(0);
        ensure(consent_bytes <= 64 * 1024)?;
        let bytes = bytes
            .checked_add(consent_bytes)
            .ok_or_else(|| invalid("Original provider consent exceeds its retained budget."))?;
        owner.control.require_not_cancelled()?;
        Ok(PreparedOrdinaryStartup {
            service: Arc::clone(self),
            core: (session.instance(), session.generation()),
            original: owner.identity().clone(),
            profile,
            spec,
            guarded,
            codex_home,
            input: Some(input),
            request,
            profile_consent,
            bytes,
        })
    }
    /// Caller first reserves this addition in the original pending ledger. No
    /// effect runs until the retained recipe is subsequently advanced.
    pub fn retain_ordinary_history_startup(
        &self,
        owner: &mut NativeOrdinarySend,
        prepared: PreparedOrdinaryStartup,
    ) -> Result<()> {
        ensure(
            owner.startup.is_none()
                && owner.startup_binding.is_none()
                && std::ptr::eq(self, prepared.service.as_ref())
                && prepared.core == owner.append.core
                && prepared.original == *owner.identity(),
        )?;
        owner.retained_bytes = owner
            .retained_bytes
            .checked_add(prepared.bytes)
            .ok_or_else(|| invalid("Original startup exceeds its pending budget."))?;
        let progress = if prepared.profile_consent.is_some() {
            OrdinaryStartupProgress::ProfileAuthorizationRequired
        } else {
            OrdinaryStartupProgress::Prepared
        };
        owner.startup = Some(Box::new(NativeOrdinaryStartup {
            prepared,
            progress,
            process: None,
            process_identity: None,
            initial_frame: None,
            transmission: None,
            usage: None,
            usage_prepared: false,
            shutdown_attempted: false,
            shutdown: None,
            shutdown_chunks: VecDeque::new(),
            terminal_status: None,
            output_uncertain: false,
            output_sequence: 0,
            output_batch: None,
            output_evidence: None,
        }));
        Ok(())
    }
    fn validate_startup(
        &self,
        gate: &codeswitch_storage::DispatchGuard,
        session: &CoreSession,
        owner: &NativeOrdinarySend,
    ) -> Result<(
        crate::admission::conversation::ConversationStartupBinding,
        codeswitch_storage::ProjectionGuard,
    )> {
        self.validate_send_owner(gate, session, owner)?;
        self.authenticate_send_journal(gate, owner)?;
        owner.control.require_not_cancelled()?;
        let startup = owner
            .startup
            .as_ref()
            .ok_or_else(|| invalid("Original startup custody is unavailable."))?;
        ensure(
            startup.prepared.original == *owner.identity()
                && startup.prepared.core == owner.append.core,
        )?;
        let result = self.validate_retained_conversation_startup(
            gate,
            session,
            &original_owners(owner)?,
            &startup.prepared.request,
            &startup.prepared.profile,
            &startup.prepared.spec,
            startup
                .prepared
                .guarded
                .as_deref()
                .map(NativeGuardedLaunch::factory),
        )?;
        if let Some(binding) = &owner.startup_binding {
            ensure(binding.profile == result.0)?;
        }
        Ok(result)
    }
    /// One bounded native step. Claimed startup and ambiguous spawn/write stay
    /// retained. Lost outward replies observe this same live progress only.
    pub fn advance_ordinary_history_startup(
        &self,
        session: &CoreSession,
        owner: &mut NativeOrdinarySend,
    ) -> Result<OrdinaryStartupProgress> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        if owner
            .startup
            .as_ref()
            .is_some_and(|s| s.progress == OrdinaryStartupProgress::ProfileAuthorizationRequired)
        {
            self.validate_startup_consent(&gate, session, owner)?;
            return Ok(OrdinaryStartupProgress::ProfileAuthorizationRequired);
        }
        let (profile, policy_guard) = self.validate_startup(&gate, session, owner)?;
        let prior = owner.startup.as_ref().expect("validated").progress;
        if matches!(
            prior,
            OrdinaryStartupProgress::ReadyForAdmission
                | OrdinaryStartupProgress::UsageApprovalRequired
                | OrdinaryStartupProgress::InputHeld
                | OrdinaryStartupProgress::InputSent
        ) {
            return Ok(prior);
        }
        if prior == OrdinaryStartupProgress::RecoveryRequired {
            return Err(invalid(
                "Original startup requires recovery; no process will be restarted.",
            ));
        }
        owner.startup.as_mut().expect("validated").progress =
            OrdinaryStartupProgress::RecoveryRequired;
        if prior == OrdinaryStartupProgress::Prepared {
            ensure(owner.journal_revision == 4 && owner.startup_binding.is_none())?;
            let binding = StartupBindingV1 {
                format: 1,
                startup_id: owner
                    .startup
                    .as_ref()
                    .expect("validated")
                    .prepared
                    .request
                    .dispatch_id,
                profile,
            };
            ensure(serde_json::to_vec(&binding).map_err(persist)?.len() <= MAX_ORIGIN_BYTES)?;
            owner.startup_binding = Some(binding);
            self.retain_send_stage_with_dispatch(
                &gate,
                session,
                owner,
                Stage::ProviderStartupClaimed,
                &[policy_guard],
            )?;
            owner.control.require_not_cancelled()?;
            // The original scheduler attempt is also covered by stage5. Its
            // unknown ACK cannot be retried or used to justify another spawn.
            drop(gate);
            let run = owner
                .run
                .as_ref()
                .ok_or_else(|| invalid("Original run was lost."))?;
            ensure(self.try_start_project_run(session, run)?)?;
            let gate = self.store.dispatch_guard().map_err(persist)?;
            self.validate_startup(&gate, session, owner)?;
            ensure(
                self.inspect_project_run(session, run)?.phase
                    == crate::project_activity::RunPhase::Running,
            )?;
            owner.control.require_not_cancelled()?;
            let startup = owner.startup.as_mut().expect("validated");
            let process = match startup.prepared.guarded.as_deref() {
                Some(guarded) => OrdinaryRuntimeOwner::spawn_guarded(guarded.factory()),
                None => OrdinaryRuntimeOwner::spawn_measured(
                    &startup.prepared.spec,
                    startup.prepared.profile.runtime(),
                ),
            }
            .map_err(persist)?;
            // Store physical custody before any further fallible operation.
            startup.process_identity = Some(process.identity());
            startup.process = Some(process);
            owner.control.require_not_cancelled()?;
            startup
                .process
                .as_mut()
                .expect("retained")
                .begin_metadata(
                    startup.process_identity.as_ref().expect("retained"),
                    startup.prepared.profile.provider(),
                    &startup.prepared.codex_home,
                )
                .map_err(persist)?;
            startup.progress = OrdinaryStartupProgress::Metadata;
            return Ok(startup.progress);
        }
        ensure(
            self.inspect_project_run(
                session,
                owner
                    .run
                    .as_ref()
                    .ok_or_else(|| invalid("Original run was lost."))?,
            )?
            .phase
                == crate::project_activity::RunPhase::Running,
        )?;
        let startup = owner.startup.as_mut().expect("validated");
        let identity = startup
            .process_identity
            .as_ref()
            .ok_or_else(|| invalid("Original process identity was lost."))?;
        let process = startup
            .process
            .as_mut()
            .ok_or_else(|| invalid("Original process custody was lost."))?;
        owner.control.require_not_cancelled()?;
        process.write_metadata(identity).map_err(persist)?;
        let complete = process.poll_metadata(identity).map_err(persist)?;
        if !complete {
            startup.progress = prior;
            return Ok(prior);
        }
        if prior == OrdinaryStartupProgress::Metadata {
            match process.bootstrap_observation() {
                Some(BootstrapObservation::ClaudeExactAccountUnavailable { .. }) => return Err(invalid("Claude's original process does not report its exact organization ID; account, credential and containment qualification remain unavailable. No user input was sent.")),
                Some(BootstrapObservation::Codex { native_account, credential_digest })
                    if startup.prepared.profile.provider() == ProviderKind::Codex && native_account == startup.prepared.profile.account() && credential_digest == startup.prepared.profile.credentials() => {},
                _ => return Err(invalid("The original process account/configuration cannot satisfy its retained qualification.")),
            }
            owner.control.require_not_cancelled()?;
            let input = startup
                .prepared
                .input
                .take()
                .ok_or_else(|| invalid("Original native input was lost."))?;
            match input {
                StartupInput::Codex(input) => {
                    process
                        .begin_codex_thread(identity, *input)
                        .map_err(persist)?;
                    startup.progress = OrdinaryStartupProgress::NewSession;
                }
                StartupInput::Claude(_) => {
                    // No accepting Claude observation exists. Do not promote a
                    // digest, launch flag or external auth probe into one.
                    return Err(invalid("Exact original Claude acceptance is unavailable."));
                }
            }
        } else {
            ensure(prior == OrdinaryStartupProgress::NewSession)?;
            startup.initial_frame = Some(process.take_initial_frame(identity).map_err(persist)?);
            startup.progress = OrdinaryStartupProgress::ReadyForAdmission;
        }
        Ok(startup.progress)
    }
    /// Consumes Fresh once, admits the exact actual frame, and retains the live
    /// claimed transmission before returning. Duplicate/history cannot recreate
    /// it; lost admission/claim results leave the original owner held.
    pub fn admit_ordinary_history_startup(
        &self,
        session: &CoreSession,
        owner: &mut NativeOrdinarySend,
    ) -> Result<OrdinaryStartupProgress> {
        {
            let gate = self.store.dispatch_guard().map_err(persist)?;
            self.validate_startup(&gate, session, owner)?;
        }
        let startup = owner
            .startup
            .as_mut()
            .ok_or_else(|| invalid("Original startup is unavailable."))?;
        if matches!(
            startup.progress,
            OrdinaryStartupProgress::InputHeld | OrdinaryStartupProgress::InputSent
        ) {
            ensure(
                startup.transmission.is_some()
                    && startup.process.is_some()
                    && owner.fresh.is_none(),
            )?;
            return Ok(startup.progress);
        }
        if startup.progress == OrdinaryStartupProgress::UsageApprovalRequired {
            return Ok(startup.progress);
        }
        ensure(startup.progress == OrdinaryStartupProgress::ReadyForAdmission)?;
        if !startup.usage_prepared {
            let owners = ConversationOwners {
                writer: owner
                    .writer
                    .as_ref()
                    .ok_or_else(|| invalid("Original writer was lost."))?,
                run: owner
                    .run
                    .as_ref()
                    .ok_or_else(|| invalid("Original run was lost."))?,
            };
            let frame = startup
                .initial_frame
                .as_ref()
                .ok_or_else(|| invalid("Original frame is unavailable."))?;
            startup.usage = self.prepare_conversation_usage(
                session,
                &owners,
                &startup.prepared.request,
                startup.prepared.profile.account(),
                frame.bytes(),
            )?;
            startup.usage_prepared = true;
            if startup.usage.is_some() {
                startup.progress = OrdinaryStartupProgress::UsageApprovalRequired;
                return Ok(startup.progress);
            }
        }
        startup.progress = OrdinaryStartupProgress::RecoveryRequired;
        owner.control.require_not_cancelled()?;
        let identity = owner
            .fresh
            .take()
            .ok_or_else(|| {
                invalid("Original Fresh claim is unavailable; no new admission is possible.")
            })?
            .into_identity();
        let submitted = owner.append.submitted.as_ref().ok_or_else(|| {
            invalid("The original request-root publication binding is unavailable.")
        })?;
        // Fresh names the global request-claim root, not the archive record's
        // publication revision. The exact native spec was frozen before its
        // consumed intent; the atomic claim advances that original root once.
        ensure(
            submitted.request_id == owner.original.identity.request_id
                && submitted.project_id == owner.original.identity.project_id
                && submitted.conversation_id == owner.original.identity.conversation_id
                && submitted.turn_id == owner.original.identity.turn_id
                && submitted.descriptor_digest == owner.original.identity.descriptor_digest
                && submitted.epoch == owner.original.epoch
                && identity.0 == submitted.request_id
                && identity.1 == submitted.epoch
                && submitted.expected_root_revision.checked_add(1) == Some(identity.2),
        )?;
        owner.disposition = OrdinarySendDisposition::InferenceHeld;
        let frame = startup
            .initial_frame
            .as_ref()
            .ok_or_else(|| invalid("Original process frame was lost."))?;
        let process_identity = startup
            .process_identity
            .as_ref()
            .ok_or_else(|| invalid("Original process identity was lost."))?;
        startup
            .process
            .as_mut()
            .ok_or_else(|| invalid("Original process was lost."))?
            .claim_initial_frame(process_identity, frame)
            .map_err(persist)?;
        let owners = ConversationOwners {
            writer: owner
                .writer
                .as_ref()
                .ok_or_else(|| invalid("Original writer was lost."))?,
            run: owner
                .run
                .as_ref()
                .ok_or_else(|| invalid("Original run was lost."))?,
        };
        owner.control.require_not_cancelled()?;
        let receipt = self.admit_conversation(
            session,
            &owners,
            &startup.prepared.request,
            startup.prepared.profile.account(),
            frame.bytes(),
        )?;
        let permit = receipt.permit.ok_or_else(|| {
            invalid("Only the historical admission remains; no first write may be recreated.")
        })?;
        owner.control.require_not_cancelled()?;
        startup.transmission = Some(self.claim_conversation(
            session,
            &owners,
            &startup.prepared.request,
            startup.prepared.profile.account(),
            permit,
            frame.bytes(),
        )?);
        startup.progress = OrdinaryStartupProgress::InputHeld;
        Ok(startup.progress)
    }
    /// Original native challenge identity only; the renderer cannot recreate
    /// the retained approval. No positive answer route is enabled by this API.
    pub fn ordinary_history_startup_usage(&self, owner: &NativeOrdinarySend) -> Option<Uuid> {
        owner
            .startup
            .as_ref()
            .and_then(|v| v.usage.as_ref().map(ConversationUsageApproval::id))
    }
    pub fn approve_ordinary_history_startup_usage(
        &self,
        session: &CoreSession,
        owner: &mut NativeOrdinarySend,
        original_challenge: Uuid,
    ) -> Result<()> {
        {
            let gate = self.store.dispatch_guard().map_err(persist)?;
            self.validate_startup(&gate, session, owner)?;
        }
        let startup = owner
            .startup
            .as_mut()
            .ok_or_else(|| invalid("Original startup is unavailable."))?;
        let approval = startup
            .usage
            .as_ref()
            .filter(|v| v.id() == original_challenge)
            .ok_or_else(|| invalid("Original usage challenge is unavailable."))?;
        if startup.prepared.request.acknowledgment_id == Some(original_challenge) {
            return Ok(());
        }
        ensure(startup.progress == OrdinaryStartupProgress::UsageApprovalRequired)?;
        let frame = startup
            .initial_frame
            .as_ref()
            .ok_or_else(|| invalid("Original process frame was lost."))?;
        let owners = ConversationOwners {
            writer: owner
                .writer
                .as_ref()
                .ok_or_else(|| invalid("Original writer was lost."))?,
            run: owner
                .run
                .as_ref()
                .ok_or_else(|| invalid("Original run was lost."))?,
        };
        owner.control.require_not_cancelled()?;
        let id = self.approve_conversation_usage(
            session,
            &owners,
            &startup.prepared.request,
            startup.prepared.profile.account(),
            frame.bytes(),
            approval,
        )?;
        startup.prepared.request.acknowledgment_id = Some(id);
        startup.progress = OrdinaryStartupProgress::ReadyForAdmission;
        Ok(())
    }
    pub fn write_ordinary_history_startup(
        &self,
        session: &CoreSession,
        owner: &mut NativeOrdinarySend,
    ) -> Result<OrdinaryStartupProgress> {
        owner.control.require_not_cancelled()?;
        {
            let gate = self.store.dispatch_guard().map_err(persist)?;
            self.validate_startup(&gate, session, owner)?;
        }
        let startup = owner
            .startup
            .as_mut()
            .ok_or_else(|| invalid("Original startup is unavailable."))?;
        if startup.progress == OrdinaryStartupProgress::InputSent {
            ensure(
                startup
                    .transmission
                    .as_ref()
                    .is_some_and(ConversationTransmission::complete)
                    && startup
                        .process
                        .as_ref()
                        .is_some_and(OrdinaryRuntimeOwner::first_input_complete)
                    && owner.fresh.is_none(),
            )?;
            return Ok(startup.progress);
        }
        ensure(startup.progress == OrdinaryStartupProgress::InputHeld)?;
        let owners = ConversationOwners {
            writer: owner
                .writer
                .as_ref()
                .ok_or_else(|| invalid("Original writer was lost."))?,
            run: owner
                .run
                .as_ref()
                .ok_or_else(|| invalid("Original run was lost."))?,
        };
        let transmission = startup
            .transmission
            .as_mut()
            .ok_or_else(|| invalid("Original claimed transmission was lost."))?;
        let process = startup
            .process
            .as_mut()
            .ok_or_else(|| invalid("Original process was lost."))?;
        let identity = startup
            .process_identity
            .as_ref()
            .ok_or_else(|| invalid("Original process identity was lost."))?;
        if let Some(gateway) = startup
            .prepared
            .guarded
            .as_mut()
            .and_then(|launch| launch.responses_mut())
        {
            if let Err(error) = gateway.require_first_input(transmission, process, &owner.control) {
                startup.progress = OrdinaryStartupProgress::RecoveryRequired;
                process.fence_input();
                return Err(error);
            }
        }
        let outcome = self.write_conversation(
            session,
            &owners,
            &startup.prepared.request,
            startup.prepared.profile.account(),
            transmission,
            |bytes| {
                if owner.control.requested() {
                    process.fence_input();
                    return Err(std::io::Error::other("Original Stop requested"));
                }
                process.write_first_slice(identity, bytes)
            },
        );
        match outcome {
            Ok(Ok(_)) => {}
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            _ => {
                startup.progress = OrdinaryStartupProgress::RecoveryRequired;
                process.fence_input();
                return Err(invalid("Original outbound progress is uncertain or revoked; no new input will be created."));
            }
        }
        if transmission.complete() {
            if !process.first_input_complete() {
                startup.progress = OrdinaryStartupProgress::RecoveryRequired;
                process.fence_input();
                return Err(invalid(
                    "The original process and admission cursors disagree; no input may be retried.",
                ));
            }
            startup.progress = OrdinaryStartupProgress::InputSent;
        }
        Ok(startup.progress)
    }
    /// Only a genuine same-process qualifier can supply the non-reconstructible
    /// activation. The existing Send keeps its original listener, transmission
    /// and physical runtime; this API cannot create any of those owners.
    pub fn activate_ordinary_history_responses(
        &self,
        session: &CoreSession,
        owner: &mut NativeOrdinarySend,
        activation: ResponsesActivation,
    ) -> Result<()> {
        owner.control.require_not_cancelled()?;
        ensure(activation.matches_control(&owner.control))?;
        {
            let gate = self.store.dispatch_guard().map_err(persist)?;
            self.validate_startup(&gate, session, owner)?;
        }
        let startup = owner
            .startup
            .as_mut()
            .ok_or_else(|| invalid("Original startup unavailable."))?;
        ensure(matches!(
            startup.progress,
            OrdinaryStartupProgress::InputHeld | OrdinaryStartupProgress::InputSent
        ))?;
        let owners = ConversationOwners {
            writer: owner
                .writer
                .as_ref()
                .ok_or_else(|| invalid("Original writer was lost."))?,
            run: owner
                .run
                .as_ref()
                .ok_or_else(|| invalid("Original run was lost."))?,
        };
        let transmission = startup
            .transmission
            .as_mut()
            .ok_or_else(|| invalid("Original transmission was lost."))?;
        let process = startup
            .process
            .as_ref()
            .ok_or_else(|| invalid("Original process was lost."))?;
        let gateway = startup
            .prepared
            .guarded
            .as_mut()
            .and_then(|g| g.responses_mut())
            .ok_or_else(|| invalid("Original Responses listener was lost."))?;
        self.activate_conversation_responses(
            session,
            &owners,
            &startup.prepared.request,
            startup.prepared.profile.account(),
            transmission,
            process,
            gateway,
            activation,
        )
    }
    /// Runs inside the actual output loop before its read-only dispatch guard.
    /// Network writes retain the same spending admission and per-chunk fences.
    fn pump_original_responses(
        &self,
        session: &CoreSession,
        owner: &mut NativeOrdinarySend,
    ) -> Result<()> {
        let Some(startup) = owner.startup.as_mut() else {
            return Ok(());
        };
        let Some(gateway) = startup
            .prepared
            .guarded
            .as_mut()
            .and_then(|g| g.responses_mut())
        else {
            return Ok(());
        };
        if startup.shutdown_attempted || owner.control.requested() {
            gateway.revoke();
            return Ok(());
        }
        if startup.progress != OrdinaryStartupProgress::InputSent {
            return Ok(());
        }
        if !gateway.armed() {
            gateway.revoke();
            startup.progress = OrdinaryStartupProgress::RecoveryRequired;
            return Err(invalid(
                "Original Responses qualification has not armed the retained listener.",
            ));
        }
        let owners = ConversationOwners {
            writer: owner
                .writer
                .as_ref()
                .ok_or_else(|| invalid("Original writer was lost."))?,
            run: owner
                .run
                .as_ref()
                .ok_or_else(|| invalid("Original run was lost."))?,
        };
        let result = self.pump_conversation_responses(
            session,
            &owners,
            &startup.prepared.request,
            startup.prepared.profile.account(),
            startup
                .transmission
                .as_mut()
                .ok_or_else(|| invalid("Original transmission was lost."))?,
            startup
                .process
                .as_mut()
                .ok_or_else(|| invalid("Original process was lost."))?,
            gateway,
        );
        if result.is_err() {
            startup.progress = OrdinaryStartupProgress::RecoveryRequired;
        }
        result
    }
    /// Negative-only cleanup of this exact retained native process. A revoked
    /// Core/account/deleted project cannot prevent Stop. The result stays inside
    /// the original owner and never settles its writer or spending reservation.
    pub fn stop_ordinary_history_startup(&self, owner: &mut NativeOrdinarySend) -> Result<()> {
        ensure(std::ptr::eq(self, owner.append.service.as_ref()) && owner.control.requested())?;
        let Some(startup) = owner.startup.as_mut() else {
            return Ok(());
        };
        if let Some(guarded) = startup.prepared.guarded.as_mut() {
            guarded.revoke_network();
            // Poll only the already-cancelled original DNS child, without a
            // current positive Core/account check or replacement launch.
            let _ = guarded.poll_network_cleanup();
        }
        if startup.shutdown_attempted {
            return Ok(());
        }
        startup.shutdown_attempted = true;
        startup.progress = OrdinaryStartupProgress::RecoveryRequired;
        // Keep the exact process owner after either a cleanup observation or
        // an I/O failure. A failed attempt cannot become Drop-driven custody
        // loss, a replacement process, or inferred writer settlement.
        let Some(process) = startup.process.as_mut() else {
            return Ok(());
        };
        process.close_stdin();
        let mut bytes = 0usize;
        let chunks = &mut startup.shutdown_chunks;
        startup.shutdown = Some(process.stop_retained_with_stream(
            std::time::Duration::from_millis(100),
            &mut |chunk| {
                bytes = bytes.checked_add(chunk.bytes.len()).ok_or_else(|| {
                    std::io::Error::other("Original shutdown stream exceeded its bound")
                })?;
                if bytes > 1024 * 1024 {
                    return Err(std::io::Error::other(
                        "Original shutdown stream exceeded its bound",
                    ));
                }
                chunks.push_back(chunk);
                Ok(())
            },
        ));
        Ok(())
    }
    /// Original output observation only. No account reconnect/new outbound input
    /// or live handle accessor; the caller retains the same Send pending owner.
    pub fn ordinary_history_startup_output(
        &self,
        session: &CoreSession,
        owner: &mut NativeOrdinarySend,
    ) -> Result<OrdinaryStartupOutput> {
        ensure(std::ptr::eq(self, owner.append.service.as_ref()))?;
        // No raw reader may consume past a batch retained by the native worker.
        ensure(
            owner
                .startup
                .as_ref()
                .is_some_and(|v| v.output_batch.is_none()),
        )?;
        self.pump_original_responses(session, owner)?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        self.validate_send_owner(&gate, session, owner)?;
        self.authenticate_send_journal(&gate, owner)?;
        let startup = owner
            .startup
            .as_mut()
            .ok_or_else(|| invalid("Original runtime is unavailable."))?;
        ensure(matches!(
            startup.progress,
            OrdinaryStartupProgress::InputHeld
                | OrdinaryStartupProgress::InputSent
                | OrdinaryStartupProgress::RecoveryRequired
        ))?;
        if startup.shutdown_attempted {
            // A drain result is retained, not converted to writer release. Its
            // completeness/status require a separate original settlement path.
            let network = startup
                .prepared
                .guarded
                .as_mut()
                .map_or(Ok(true), |g| g.poll_network_cleanup());
            let (exit_status, mut cleanup) = match startup.shutdown.as_ref() {
                Some(Ok(outcome)) => (
                    Some(outcome.status),
                    OrdinaryStartupCleanup::Drained {
                        stream_complete: outcome.stream.as_ref().is_some_and(|v| v.complete),
                        capture_complete: outcome.output.capture_complete,
                        cancelled: outcome.cancelled,
                        timed_out: outcome.timed_out,
                    },
                ),
                Some(Err(_)) | None => (startup.terminal_status, OrdinaryStartupCleanup::Failed),
            };
            match network {
                Ok(true) => {}
                Ok(false) => cleanup = OrdinaryStartupCleanup::Pending,
                Err(_) => cleanup = OrdinaryStartupCleanup::Failed,
            }
            return Ok(OrdinaryStartupOutput {
                chunks: std::mem::take(&mut startup.shutdown_chunks),
                exit_status,
                cleanup,
            });
        }
        let process = startup
            .process
            .as_mut()
            .ok_or_else(|| invalid("Original process is unavailable."))?;
        if owner.control.requested() {
            process.close_stdin();
        }
        ensure(!startup.output_uncertain)?;
        match process.poll() {
            Ok(Some(status)) => {
                if startup.terminal_status.is_some_and(|old| old != status) {
                    startup.output_uncertain = true;
                    startup.progress = OrdinaryStartupProgress::RecoveryRequired;
                    return Err(invalid("The original process exit observation changed."));
                }
                // Physical exit is retained independently of protocol facts and
                // never interpreted here as writer or admission settlement.
                startup.terminal_status = Some(status);
            }
            Ok(None) => {}
            Err(error) => {
                startup.output_uncertain = true;
                startup.progress = OrdinaryStartupProgress::RecoveryRequired;
                process.fence_input();
                return Err(persist(error));
            }
        }
        Ok(OrdinaryStartupOutput {
            chunks: process.take_stream_chunks(),
            exit_status: startup.terminal_status,
            cleanup: OrdinaryStartupCleanup::Pending,
        })
    }
}
fn original_owners(owner: &NativeOrdinarySend) -> Result<ConversationOwners<'_>> {
    Ok(ConversationOwners {
        writer: owner
            .writer
            .as_ref()
            .ok_or_else(|| invalid("Original writer is unavailable."))?,
        run: owner
            .run
            .as_ref()
            .ok_or_else(|| invalid("Original native run is unavailable."))?,
    })
}

fn specification_bytes(spec: &CommandSpec) -> Result<usize> {
    let mut n = spec
        .program
        .as_os_str()
        .len()
        .checked_add(spec.cwd.as_os_str().len())
        .ok_or_else(|| invalid("Launch recipe is oversized."))?;
    for length in spec.args.iter().map(|v| v.len()).chain(
        spec.environment
            .iter()
            .flat_map(|(k, v)| [k.len(), v.len()]),
    ) {
        n = n
            .checked_add(length)
            .ok_or_else(|| invalid("Launch recipe is oversized."))?;
        ensure(n <= 64 * 1024)?;
    }
    Ok(n)
}

#[cfg(test)]
#[path = "ordinary_history_send_startup_tests.rs"]
mod tests;
