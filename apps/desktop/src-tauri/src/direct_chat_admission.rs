//! Exact transport writes stay within native conversation admission. This module
//! does not qualify profiles, authenticate accounts, or reconstruct permits.
use super::*;
use codeswitch_orchestrator::admission::{
    conversation::{ConversationOwners, ConversationPurpose, ConversationSubmission},
    DispatchPermit,
};
use codeswitch_providers::{runner::CommandSpec, ProviderKind};
use sha2::{Digest, Sha256};
use std::io;

pub(super) trait TransportAdmission {
    fn preflight(&mut self, spec: &CommandSpec) -> Result<()>;
    fn take_admitted(&mut self) -> Option<codeswitch_orchestrator::admission::AdmittedAttempt> {
        None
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
    owners: ConversationOwners<'a>,
    provider: ProviderKind,
    request: ConversationSubmission,
    original_frame: Option<Vec<u8>>,
    permit: Option<DispatchPermit>,
    admitted: Option<codeswitch_orchestrator::admission::AdmittedAttempt>,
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
    ) -> Result<Self> {
        Ok(Self {
            service,
            session,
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
            permit: None,
            admitted: None,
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
    fn take_admitted(&mut self) -> Option<codeswitch_orchestrator::admission::AdmittedAttempt> {
        self.admitted.take()
    }
    fn preflight(&mut self, spec: &CommandSpec) -> Result<()> {
        let digest = launch_digest(spec)?;
        self.request.profile_id = self
            .service
            .conversation_profile_for_launch(self.session, self.provider, &digest, &spec.cwd)
            .map_err(|e| e.to_string())?;
        self.service
            .with_conversation_preflight(self.session, &self.owners, &self.request, || Ok(()))
            .map_err(|e| e.to_string())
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
        if self.original_frame.is_none() && delivery {
            let receipt = self
                .service
                .admit_conversation(self.session, &self.owners, &self.request, account, bytes)
                .map_err(|e| e.to_string())?;
            self.admitted = Some(receipt.record);
            self.permit = Some(receipt.permit.ok_or(
                "The original inference was already admitted; reconcile it without resubmitting",
            )?);
            self.original_frame = Some(bytes.to_vec());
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
                    || Ok(submit(chunk)),
                )
                .map_err(|e| e.to_string())?;
            Ok(result)
        } else {
            self.service
                .with_conversation_preflight(self.session, &self.owners, &self.request, || {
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
