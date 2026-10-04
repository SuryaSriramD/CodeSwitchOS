//! Exact transport writes stay within native conversation admission. This module
//! does not qualify profiles, authenticate accounts, or reconstruct permits.
use super::*;
use codeswitch_orchestrator::admission::{
    conversation::{
        ConversationAttemptLimits, ConversationEnrollment, ConversationEnrollmentSelection,
        ConversationOwners, ConversationPurpose, ConversationSubmission, ConversationUsageApproval,
    },
    DispatchPermit,
};
use codeswitch_providers::{runner::CommandSpec, ProviderKind};
use sha2::{Digest, Sha256};
use std::io;

pub(super) trait TransportAdmission {
    fn preflight(&mut self, spec: &CommandSpec) -> Result<()>;
    fn requires_codex_credential_report(&self) -> bool {
        false
    }
    fn verify_codex_credentials(
        &mut self,
        _: &serde_json::Value,
        _: &serde_json::Value,
    ) -> Result<()> {
        Err("This transport has no qualified native credential route".into())
    }
    /// Reserve once, then let the adapter retain the returned provenance before
    /// calling write. This method performs no transport I/O and holds no Store
    /// dispatch gate after it returns.
    fn prepare_inference(
        &mut self,
        _: &str,
        _: &[u8],
        _: bool,
        _: bool,
    ) -> Result<Option<codeswitch_orchestrator::admission::AdmittedAttempt>> {
        Ok(None)
    }
    fn setup_pending(&self) -> bool {
        false
    }
    fn take_usage_request(&mut self) -> Option<provider::PendingRequest> {
        None
    }
    fn usage_reply(&mut self, _: &str, _: &provider::RequestReply) -> Result<bool> {
        Ok(false)
    }
    #[allow(clippy::too_many_arguments)]
    fn write(
        &mut self,
        account: &str,
        bytes: &[u8],
        offset: usize,
        delivery: bool,
        cleanup: bool,
        submit: &mut dyn FnMut(&[u8]) -> io::Result<usize>,
    ) -> Result<io::Result<usize>>;
}

pub(super) struct NativeAdmission<'a> {
    service: &'a CoordinatorService,
    session: &'a CoreSession,
    stop: &'a AtomicBool,
    owners: ConversationOwners<'a>,
    provider: ProviderKind,
    request: ConversationSubmission,
    original_frame: Option<Vec<u8>>,
    frozen_input: Option<(String, Vec<u8>)>,
    usage_approval: Option<ConversationUsageApproval>,
    usage_request: Option<provider::PendingRequest>,
    usage_declined: bool,
    enrollment: Option<ConversationEnrollment>,
    credentials_verified: bool,
    permit: Option<DispatchPermit>,
}
impl<'a> NativeAdmission<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        service: &'a CoordinatorService,
        session: &'a CoreSession,
        writer: &'a DirectChatWriter,
        run: &'a ProjectRunHandle,
        provider: ChatProvider,
        conversation_id: &str,
        purpose: ConversationPurpose,
        input: &str,
        settings: &ModelSettings,
        stop: &'a AtomicBool,
    ) -> Result<Self> {
        Ok(Self {
            service,
            session,
            stop,
            owners: ConversationOwners { writer, run },
            provider: match provider {
                ChatProvider::Codex => ProviderKind::Codex,
                ChatProvider::Claude => ProviderKind::Claude,
            },
            request: ConversationSubmission {
                command_id: format!("conversation-admit-{}", run.run_id),
                dispatch_id: run.run_id,
                profile_id: Uuid::nil(),
                purpose,
                conversation_id: uuid(conversation_id)?,
                lifecycle_generation: service
                    .conversation_project_generation(session, writer)
                    .map_err(|e| e.to_string())?,
                context_digest: hash(input.as_bytes()),
                settings_digest: hash(&serde_json::to_vec(settings).map_err(|e| e.to_string())?),
                acknowledgment_id: None,
            },
            original_frame: None,
            frozen_input: None,
            usage_approval: None,
            usage_request: None,
            usage_declined: false,
            enrollment: None,
            credentials_verified: false,
            permit: None,
        })
    }
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub(super) fn launch_digest(spec: &CommandSpec) -> Result<String> {
    // Only the explicitly constructed, environment-cleared command is hashed.
    let args = spec
        .args
        .iter()
        .map(|v| {
            v.to_str()
                .ok_or_else(|| "Native argument is not UTF-8".to_owned())
        })
        .collect::<Result<Vec<_>>>()?;
    let env = spec
        .environment
        .iter()
        .map(|(k, v)| {
            Ok((
                k.to_str().ok_or("Native environment key is not UTF-8")?,
                v.to_str().ok_or("Native environment value is not UTF-8")?,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(hash(
        &serde_json::to_vec(&(
            "conversationLaunchV1",
            &spec.program,
            &spec.cwd,
            args,
            env,
            spec.max_output_bytes,
        ))
        .map_err(|e| e.to_string())?,
    ))
}
impl TransportAdmission for NativeAdmission<'_> {
    fn requires_codex_credential_report(&self) -> bool {
        self.provider == ProviderKind::Codex
    }
    fn verify_codex_credentials(
        &mut self,
        account: &serde_json::Value,
        configuration: &serde_json::Value,
    ) -> Result<()> {
        self.service
            .verify_conversation_codex_credentials(
                self.session,
                &self.owners,
                &self.request,
                account,
                configuration,
            )
            .map_err(|error| error.to_string())?;
        self.credentials_verified = true;
        Ok(())
    }

    fn setup_pending(&self) -> bool {
        self.enrollment.is_some()
    }
    fn take_usage_request(&mut self) -> Option<provider::PendingRequest> {
        self.usage_request.take()
    }
    fn usage_reply(&mut self, id: &str, reply: &provider::RequestReply) -> Result<bool> {
        if let Some(enrollment) = self
            .enrollment
            .as_ref()
            .filter(|value| value.view().id.to_string() == id)
        {
            let provider::RequestReply::Questions { answers } = reply else {
                return Err("Enrollment requires the displayed finite app limits".into());
            };
            let read = |scope: &str| -> Result<ConversationAttemptLimits> {
                let number = |kind: &str| -> Result<u32> {
                    let text = answers
                        .get(&format!("{scope}-{kind}"))
                        .ok_or("Choose each required app limit")?;
                    let value = text
                        .parse::<u32>()
                        .map_err(|_| "App limits must be whole positive numbers")?;
                    if value.to_string() != *text {
                        return Err("App limits must use whole positive numbers".into());
                    }
                    Ok(value)
                };
                Ok(ConversationAttemptLimits {
                    max_active_attempts: number("active")?,
                    max_total_attempts: number("total")?,
                })
            };
            let view = enrollment.view();
            let expected = 2
                * (usize::from(view.existing_project.is_none())
                    + usize::from(view.existing_account.is_none()));
            if answers.len() != expected {
                return Err("Enrollment answers differ from their original request".into());
            }
            let selection = ConversationEnrollmentSelection {
                project: if view.existing_project.is_none() {
                    Some(read("project")?)
                } else {
                    None
                },
                account: if view.existing_account.is_none() {
                    Some(read("account")?)
                } else {
                    None
                },
            };
            self.service
                .enroll_conversation_policy(
                    self.session,
                    &self.owners,
                    &self.request,
                    enrollment,
                    &selection,
                )
                .map_err(|e| e.to_string())?;
            self.enrollment = None;
            self.service
                .with_conversation_preflight(self.session, &self.owners, &self.request, || Ok(()))
                .map_err(|e| e.to_string())?;
            return Ok(true);
        }
        let Some(approval) = self
            .usage_approval
            .as_ref()
            .filter(|approval| approval.id().to_string() == id)
        else {
            return Ok(false);
        };
        let provider::RequestReply::Approval { decision } = reply else {
            return Err("Usage approval requires an explicit approval or decline".into());
        };
        if *decision == provider::ApprovalDecision::Decline {
            self.usage_declined = true;
        } else {
            let (account, frame) = self
                .frozen_input
                .as_ref()
                .ok_or("The usage approval no longer has its original input")?;
            self.request.acknowledgment_id = Some(
                self.service
                    .approve_conversation_usage(
                        self.session,
                        &self.owners,
                        &self.request,
                        account,
                        frame,
                        approval,
                    )
                    .map_err(|e| e.to_string())?,
            );
        }
        self.usage_approval = None;
        Ok(true)
    }
    fn preflight(&mut self, spec: &CommandSpec) -> Result<()> {
        let digest = launch_digest(spec)?;
        self.request.profile_id = self
            .service
            .conversation_profile_for_launch(self.session, self.provider, &digest, &spec.cwd)
            .map_err(|e| e.to_string())?;
        if let Some(enrollment) = self
            .service
            .prepare_conversation_enrollment(self.session, &self.owners, &self.request)
            .map_err(|e| e.to_string())?
        {
            let view = enrollment.view();
            let mut questions = Vec::new();
            let mut descriptions = Vec::new();
            for (scope, existing) in [
                ("project", &view.existing_project),
                ("account", &view.existing_account),
            ] {
                if let Some(limits) = existing {
                    descriptions.push(format!("Existing {scope} app limits remain unchanged: {} active, {} total attempts.", limits.max_active_attempts, limits.max_total_attempts));
                } else {
                    for (kind, label, bound) in [
                        ("active", "simultaneous", view.maximum_active_attempts),
                        ("total", "total", 1_000_000),
                    ] {
                        questions.push(codeswitch_providers::session::InputQuestion { id: format!("{scope}-{kind}"), header: format!("{scope} limit"),
                            question: format!("Choose the {scope} {label} app attempt limit (1–{bound}). Total must be at least the simultaneous limit."), is_other: kind != "active", is_secret: false, options: (kind == "active").then(|| (1..=bound).map(|value| codeswitch_providers::session::InputQuestionOption { label: value.to_string(), description: "Maximum simultaneous app attempts".into() }).collect()) });
                    }
                }
            }
            self.usage_request = Some(provider::PendingRequest { id: view.id.to_string(), kind: "enrollment".into(),
                text: format!("Enable the {:?} {} ordinary coding profile using account {} for {} ({}). These are finite app attempt limits, not provider quota or a money limit. {} Unknown charge exposure will still require separate approval for each exact turn.", view.provider, view.runtime_version, view.account_label.as_deref().unwrap_or("identity verified by native binding"), view.project_name, if view.working_copy_id == "original" { "Local" } else if view.working_copy_id.starts_with("agent:") { "Isolated copy" } else { "Linked worktree" }, descriptions.join(" ")),
                questions, state: provider::RequestState::Awaiting, response: None, command_id: None });
            self.enrollment = Some(enrollment);
            return Ok(());
        }
        self.service
            .with_conversation_preflight(self.session, &self.owners, &self.request, || Ok(()))
            .map_err(|e| e.to_string())
    }
    fn prepare_inference(
        &mut self,
        account: &str,
        bytes: &[u8],
        delivery: bool,
        cleanup: bool,
    ) -> Result<Option<codeswitch_orchestrator::admission::AdmittedAttempt>> {
        if !delivery || cleanup {
            return Ok(None);
        }
        if self.usage_declined {
            return Err("Usage approval was declined. No inference input was sent.".into());
        }
        if self.provider == ProviderKind::Codex && !self.credentials_verified {
            return Err(
                "The coding process has not verified its effective credential route".into(),
            );
        }
        if self.original_frame.is_none() && delivery {
            if let Some((frozen_account, frozen_frame)) = &self.frozen_input {
                if frozen_account != account || frozen_frame != bytes {
                    return Err("The turn changed while awaiting usage approval".into());
                }
            } else {
                let approval = self
                    .service
                    .prepare_conversation_usage(
                        self.session,
                        &self.owners,
                        &self.request,
                        account,
                        bytes,
                    )
                    .map_err(|e| e.to_string())?;
                self.frozen_input = Some((account.to_owned(), bytes.to_vec()));
                if let Some(approval) = approval {
                    self.usage_request = Some(provider::PendingRequest {
                        id: approval.id().to_string(), kind: "spending".into(),
                        text: "The runtime cannot establish whether extra charges or credits may apply. Approve usage only for this exact turn, or decline to send no inference input. Helpers and other unattended work remain disabled while charge exposure is unknown.".into(),
                        questions: vec![], state: provider::RequestState::Awaiting, response: None, command_id: None,
                    });
                    self.usage_approval = Some(approval);
                }
            }
            if self.usage_approval.is_some() {
                self.service
                    .with_conversation_preflight(self.session, &self.owners, &self.request, || {
                        Ok(())
                    })
                    .map_err(|e| e.to_string())?;
                return Ok(None);
            }
            let receipt = self
                .service
                .admit_conversation(self.session, &self.owners, &self.request, account, bytes)
                .map_err(|e| e.to_string())?;
            self.permit = Some(receipt.permit.ok_or(
                "The original inference was already admitted; reconcile it without resubmitting",
            )?);
            self.original_frame = Some(bytes.to_vec());
            return Ok(Some(receipt.record));
        }
        Ok(None)
    }
    fn write(
        &mut self,
        account: &str,
        bytes: &[u8],
        offset: usize,
        delivery: bool,
        cleanup: bool,
        submit: &mut dyn FnMut(&[u8]) -> io::Result<usize>,
    ) -> Result<io::Result<usize>> {
        let end = offset.saturating_add(16 * 1024).min(bytes.len());
        let chunk = bytes
            .get(offset..end)
            .ok_or("Invalid native frame offset")?;
        // Only adapter-generated interrupt/cleanup frames enter this path after
        // cancellation. Revocation must not prevent stopping the original owner.
        if cleanup {
            return Ok(submit(chunk));
        }
        if self.usage_declined {
            return Err("Usage approval was declined. No inference input was sent.".into());
        }
        if delivery && self.provider == ProviderKind::Codex && !self.credentials_verified {
            return Err(
                "The coding process has not verified its effective credential route".into(),
            );
        }
        if delivery && self.original_frame.is_none() {
            if self.usage_approval.is_some() {
                return Ok(Err(io::Error::from(io::ErrorKind::WouldBlock)));
            }
            return Err("Inference input has not completed native admission preparation".into());
        }
        if let Some(original) = self.original_frame.as_deref() {
            // The initial frame may span partial writes. Its bytes must remain
            // immutable even when WouldBlock occurs before the first byte.
            if delivery && original != bytes {
                return Err("The admitted inference frame changed".into());
            }
            let permit = self.permit.take();
            let result = self
                .service
                .write_conversation(
                    self.session,
                    &self.owners,
                    &self.request,
                    account,
                    permit,
                    original,
                    || {
                        if self.stop.load(Ordering::Acquire) {
                            return Err(codeswitch_orchestrator::Error::Permission(
                                "This turn was stopped before the next input write".into(),
                            ));
                        }
                        Ok(submit(chunk))
                    },
                )
                .map_err(|e| e.to_string())?;
            Ok(result)
        } else {
            self.service
                .with_conversation_preflight(self.session, &self.owners, &self.request, || {
                    if self.stop.load(Ordering::Acquire) {
                        return Err(codeswitch_orchestrator::Error::Permission(
                            "This turn was stopped before provider setup input".into(),
                        ));
                    }
                    Ok(submit(chunk))
                })
                .map_err(|e| e.to_string())
        }
    }
}

/// Profile-gated callers cannot acquire ordinary coding admission by accident.
pub(super) struct UnavailableAdmission;
impl TransportAdmission for UnavailableAdmission {
    fn preflight(&mut self, _: &CommandSpec) -> Result<()> {
        Err("This inference path has no admitted native profile".into())
    }
    fn write(
        &mut self,
        _: &str,
        _: &[u8],
        _: usize,
        _: bool,
        _: bool,
        _: &mut dyn FnMut(&[u8]) -> io::Result<usize>,
    ) -> Result<io::Result<usize>> {
        Err("This inference path has no admission".into())
    }
}

/// Low-level protocol fixtures exercise wire mechanics independently of broker
/// admission. This type is unavailable in a production binary.
#[cfg(test)]
pub(super) struct FixtureAdmission;
#[cfg(test)]
impl TransportAdmission for FixtureAdmission {
    fn preflight(&mut self, _: &CommandSpec) -> Result<()> {
        Ok(())
    }
    fn write(
        &mut self,
        _: &str,
        bytes: &[u8],
        offset: usize,
        _: bool,
        _: bool,
        submit: &mut dyn FnMut(&[u8]) -> io::Result<usize>,
    ) -> Result<io::Result<usize>> {
        Ok(submit(
            &bytes[offset..offset.saturating_add(16 * 1024).min(bytes.len())],
        ))
    }
}

/// No coding runtime is spawned while setup waits. Only the original broker can
/// supply replies, and each native challenge is resolved once.
pub(super) fn await_setup(
    admission: &mut dyn TransportAdmission,
    stop: &AtomicBool,
    timeout: Duration,
    effect: &mut dyn FnMut(provider::Effect) -> Result<()>,
    replies: &mut dyn FnMut() -> Result<Vec<(String, provider::RequestReply)>>,
) -> Result<bool> {
    let deadline = Instant::now() + timeout.min(Duration::from_secs(300));
    while admission.setup_pending() {
        if let Some(request) = admission.take_usage_request() {
            effect(provider::Effect::Request(request))?;
        }
        if stop.load(Ordering::Acquire) {
            return Ok(false);
        }
        if Instant::now() >= deadline {
            return Err(
                "Coding setup expired; review a new setup request before continuing".into(),
            );
        }
        for (id, reply) in replies()? {
            if !admission.usage_reply(&id, &reply)? {
                return Err("Setup received an answer for a different native request".into());
            }
            effect(provider::Effect::RequestWritten(id.clone()))?;
            effect(provider::Effect::Resolved(id))?;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(!stop.load(Ordering::Acquire))
}
