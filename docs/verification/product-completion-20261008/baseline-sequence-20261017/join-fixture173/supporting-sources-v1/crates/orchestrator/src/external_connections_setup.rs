//! Retained original native credential setup. Entry and add are each spent once.
//! Registered history is metadata; it cannot recreate this live vault owner.
use super::{
    github::GithubReadConfiguration,
    journal::{self, AccountBinding, OriginalWrite},
    persistence, unavailable, Result,
};
use crate::{execution::CoreSession, service::CoordinatorService};
use codeswitch_storage::external_credential::{
    ExternalCredentialBinding, ExternalCredentialCompletion, ExternalCredentialStop,
    NativeExternalCredential,
};
use serde::Serialize;
use std::sync::{
    atomic::{AtomicBool, AtomicU8, Ordering},
    Arc, Mutex,
};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SetupPhase {
    Retained,
    IntentAttempted,
    AwaitingEntry,
    PromptIssued,
    CredentialRetained,
    NativeAttempted,
    RegistrationAttempted,
    Registered,
    RecoveryRequired,
}
impl SetupPhase {
    fn from_number(n: u8) -> Self {
        match n {
            0 => Self::Retained,
            1 => Self::IntentAttempted,
            2 => Self::AwaitingEntry,
            3 => Self::PromptIssued,
            4 => Self::CredentialRetained,
            5 => Self::NativeAttempted,
            6 => Self::RegistrationAttempted,
            7 => Self::Registered,
            _ => Self::RecoveryRequired,
        }
    }
}
struct Control {
    stop: AtomicBool,
    phase: AtomicU8,
    native: Mutex<Option<ExternalCredentialStop>>,
    brokers: Mutex<Vec<super::broker::BrokerStop>>,
}
/// Negative control and metadata only; never waits for a Store/native/task lock.
#[derive(Clone)]
pub struct SetupControl(Arc<Control>);
impl SetupControl {
    pub fn stop(&self) {
        self.0.stop.store(true, Ordering::Release);
        if let Some(native) = &*self.0.native.lock().unwrap_or_else(|p| p.into_inner()) {
            native.stop();
        }
        for broker in self
            .0
            .brokers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
        {
            broker.stop();
        }
    }
    pub fn stopped(&self) -> bool {
        self.0.stop.load(Ordering::Acquire)
    }
    pub fn phase(&self) -> SetupPhase {
        SetupPhase::from_number(self.0.phase.load(Ordering::Acquire))
    }
    fn set(&self, phase: SetupPhase) {
        self.0.phase.store(phase as u8, Ordering::Release);
    }
    fn available(&self) -> Result<()> {
        if self.stopped() {
            Err(unavailable())
        } else {
            Ok(())
        }
    }
}
/// Allocate before extracting any backend. Contains no IO and cannot choose an
/// existing credential slot or revive an earlier attempt after process restart.
pub struct NativeAllocation {
    original: Uuid,
    binding: AccountBinding,
    control: SetupControl,
}
impl NativeAllocation {
    pub fn new(configuration: GithubReadConfiguration) -> Result<Self> {
        configuration.validate()?;
        Ok(Self {
            original: Uuid::new_v4(),
            binding: AccountBinding {
                connection: Uuid::new_v4(),
                account: Uuid::new_v4(),
                reference: Uuid::new_v4(),
                authorization_generation: 1,
                credential_generation: 1,
                configuration,
            },
            control: SetupControl(Arc::new(Control {
                stop: AtomicBool::new(false),
                phase: AtomicU8::new(0),
                native: Mutex::new(None),
                brokers: Mutex::new(Vec::new()),
            })),
        })
    }
    pub fn original(&self) -> Uuid {
        self.original
    }
    pub fn connection(&self) -> Uuid {
        self.binding.connection
    }
    pub fn control(&self) -> SetupControl {
        self.control.clone()
    }
    pub fn configuration(&self) -> &GithubReadConfiguration {
        &self.binding.configuration
    }
    pub fn bind(
        self,
        service: &Arc<CoordinatorService>,
        core: &Arc<CoreSession>,
    ) -> Result<CredentialSetup> {
        self.control.available()?;
        let gate = service.store.dispatch_guard().map_err(persistence)?;
        journal::current_core(service, &gate, core)?;
        drop(gate);
        Ok(CredentialSetup {
            allocation: self,
            service: Arc::clone(service),
            core: Arc::clone(core),
            intent: None,
            registration: None,
            credential: None,
        })
    }
}
/// A live setup's local-consent source. This has no secret getter, Clone,
/// deserialization or dispatch interface. Saved Registered metadata cannot mint it.
pub struct ConsentSource {
    pub(super) service: Arc<CoordinatorService>,
    pub(super) core: Arc<CoreSession>,
    pub(super) record: journal::Record,
    control: SetupControl,
}
impl ConsentSource {
    pub(super) fn current(&self, gate: &codeswitch_storage::DispatchGuard<'_>) -> Result<()> {
        self.control.available()?;
        journal::current_core(&self.service, gate, &self.core)?;
        if journal::latest(&self.service, gate, self.record.binding.connection)?.as_ref()
            != Some(&self.record)
        {
            return Err(unavailable());
        }
        Ok(())
    }
}
pub struct CredentialSetup {
    allocation: NativeAllocation,
    service: Arc<CoordinatorService>,
    core: Arc<CoreSession>,
    intent: Option<OriginalWrite>,
    registration: Option<OriginalWrite>,
    credential: Option<NativeExternalCredential>,
}
/// A single fixed native add with the actual Store/Core guard retained. There is
/// no callback, raw credential getter or serialized form. Dropping this object
/// leaves NativeAttempted spent; inspection cannot reconstruct another one.
pub struct NativeCredentialSubmission<'a> {
    service: &'a CoordinatorService,
    core: &'a CoreSession,
    gate: codeswitch_storage::DispatchGuard<'a>,
    credential: &'a mut NativeExternalCredential,
    control: SetupControl,
}
impl NativeCredentialSubmission<'_> {
    pub fn attempt(self) -> Result<()> {
        self.control.available()?;
        let result = self.credential.attempt_add().map_err(persistence)?;
        if result != ExternalCredentialCompletion::Added {
            return Err(unavailable());
        }
        self.control.available()?;
        journal::current_core(self.service, &self.gate, self.core)?;
        Ok(())
    }
}
/// Non-clone one-use entry custody. Abandoning an entry signals Stop; neither
/// a prompt failure nor a missing response may open a second prompt.
pub struct EntryPermit {
    original: Uuid,
    control: SetupControl,
    delivered: bool,
}
pub struct EnteredCredential {
    original: Uuid,
    control: SetupControl,
    token: Zeroizing<Vec<u8>>,
}
impl EntryPermit {
    pub fn enter(mut self, token: Zeroizing<Vec<u8>>) -> Result<EnteredCredential> {
        self.control.available()?;
        if self.control.phase() != SetupPhase::PromptIssued {
            return Err(unavailable());
        }
        self.delivered = true;
        Ok(EnteredCredential {
            original: self.original,
            control: self.control.clone(),
            token,
        })
    }
}
impl Drop for EntryPermit {
    fn drop(&mut self) {
        if !self.delivered {
            self.control.stop();
        }
    }
}
impl CredentialSetup {
    pub fn control(&self) -> SetupControl {
        self.allocation.control.clone()
    }
    pub fn consent_source(&self) -> Result<ConsentSource> {
        self.current()?;
        if self.control().phase() != SetupPhase::Registered
            || self.credential.as_ref().is_none_or(|credential| {
                credential.status().phase
                    != codeswitch_storage::external_credential::ExternalCredentialPhase::Completed(
                        ExternalCredentialCompletion::Added,
                    )
            })
        {
            return Err(unavailable());
        }
        let source = ConsentSource {
            service: Arc::clone(&self.service),
            core: Arc::clone(&self.core),
            record: self
                .registration
                .as_ref()
                .ok_or_else(unavailable)?
                .record
                .clone(),
            control: self.control(),
        };
        let gate = self.service.store.dispatch_guard().map_err(persistence)?;
        source.current(&gate)?;
        Ok(source)
    }
    fn current(&self) -> Result<()> {
        self.allocation.control.available()?;
        let gate = self.service.store.dispatch_guard().map_err(persistence)?;
        journal::current_core(&self.service, &gate, &self.core)?;
        Ok(())
    }
    pub fn begin_entry(&mut self) -> Result<EntryPermit> {
        self.current()?;
        if self.control().phase() != SetupPhase::Retained {
            return Err(unavailable());
        }
        self.control().set(SetupPhase::IntentAttempted);
        let intent = OriginalWrite::pending(
            &self.service,
            &self.core,
            self.allocation.original,
            self.allocation.binding.clone(),
        )?;
        self.intent = Some(intent);
        self.intent
            .as_mut()
            .ok_or_else(unavailable)?
            .write(&self.core)?;
        self.current()?;
        self.control().set(SetupPhase::AwaitingEntry);
        // Spending the prompt precedes handing its permit to the UI thread.
        self.control().set(SetupPhase::PromptIssued);
        Ok(EntryPermit {
            original: self.allocation.original,
            control: self.control(),
            delivered: false,
        })
    }
    pub fn retain_entry(&mut self, entry: EnteredCredential) -> Result<()> {
        self.current()?;
        if entry.original != self.allocation.original
            || !Arc::ptr_eq(&entry.control.0, &self.allocation.control.0)
            || self.control().phase() != SetupPhase::PromptIssued
            || self.credential.is_some()
        {
            return Err(unavailable());
        }
        let b = &self.allocation.binding;
        let credential = NativeExternalCredential::prepare(
            ExternalCredentialBinding {
                connection_id: b.connection,
                account_id: b.account,
                reference_id: b.reference,
                authorization_generation: b.authorization_generation,
                credential_generation: b.credential_generation,
                configuration_digest: b.configuration.digest().into(),
            },
            entry.token,
        )
        .map_err(persistence)?;
        {
            let mut stop = self
                .allocation
                .control
                .0
                .native
                .lock()
                .map_err(persistence)?;
            if stop.is_some() {
                return Err(unavailable());
            }
            *stop = Some(credential.stop_handle());
            if self.control().stopped() {
                credential.stop_handle().stop();
                return Err(unavailable());
            }
        }
        self.credential = Some(credential);
        self.control().set(SetupPhase::CredentialRetained);
        Ok(())
    }
    pub fn prepare_native_submission(&mut self) -> Result<NativeCredentialSubmission<'_>> {
        let control = self.control();
        let gate = self.service.store.dispatch_guard().map_err(persistence)?;
        control.available()?;
        journal::current_core(&self.service, &gate, &self.core)?;
        if control.phase() != SetupPhase::CredentialRetained
            || journal::latest(&self.service, &gate, self.allocation.binding.connection)?.as_ref()
                != self.intent.as_ref().map(|intent| &intent.record)
        {
            return Err(unavailable());
        }
        // Spend before issuing custody, including when the desktop subsequently
        // rejects source/ledger validation or abandons the borrowed submission.
        control.set(SetupPhase::NativeAttempted);
        Ok(NativeCredentialSubmission {
            service: &self.service,
            core: &self.core,
            gate,
            credential: self.credential.as_mut().ok_or_else(unavailable)?,
            control,
        })
    }
    pub fn register(&mut self) -> Result<()> {
        self.current()?;
        if self.control().phase() != SetupPhase::NativeAttempted
            || self.credential.as_ref().is_none_or(|c| {
                c.status().phase
                    != codeswitch_storage::external_credential::ExternalCredentialPhase::Completed(
                        ExternalCredentialCompletion::Added,
                    )
            })
        {
            return Err(unavailable());
        }
        self.control().set(SetupPhase::RegistrationAttempted);
        self.registration = Some(
            self.intent
                .as_ref()
                .ok_or_else(unavailable)?
                .registered(&self.core)?,
        );
        self.registration
            .as_mut()
            .ok_or_else(unavailable)?
            .write(&self.core)?;
        self.current()?;
        self.control().set(SetupPhase::Registered);
        Ok(())
    }
    /// Inspect exact persisted recipes only. A true value is not a live grant,
    /// native add result, retry permission, or restored registered credential.
    pub fn inspect_original(&self) -> Result<(bool, bool)> {
        Ok((
            self.intent
                .as_ref()
                .map(OriginalWrite::inspect)
                .transpose()?
                .unwrap_or(false),
            self.registration
                .as_ref()
                .map(OriginalWrite::inspect)
                .transpose()?
                .unwrap_or(false),
        ))
    }
    pub fn recovery_required(&self) {
        self.control().set(SetupPhase::RecoveryRequired);
    }
}
/// The actual add-only native vault owner moves into one retained broker. There
/// is no recovery constructor and no raw token getter or caller effect callback.
pub(super) struct BrokerCredential {
    credential: NativeExternalCredential,
    binding: ExternalCredentialBinding,
    control: SetupControl,
}
impl CredentialSetup {
    pub(super) fn take_broker_credential(
        &mut self,
        source: &super::grant::BrokerSource,
        gate: &codeswitch_storage::DispatchGuard<'_>,
        broker: super::broker::BrokerStop,
    ) -> Result<BrokerCredential> {
        source.current(gate)?;
        if !Arc::ptr_eq(&self.service, &source.service)
            || !Arc::ptr_eq(&self.core, &source.core)
            || self.allocation.original != source.setup_original()
            || self.control().phase() != SetupPhase::Registered
            || &self.allocation.binding != source.account()
        {
            return Err(unavailable());
        }
        self.control().available()?;
        let b = &self.allocation.binding;
        let binding = ExternalCredentialBinding {
            connection_id: b.connection,
            account_id: b.account,
            reference_id: b.reference,
            authorization_generation: b.authorization_generation,
            credential_generation: b.credential_generation,
            configuration_digest: b.configuration.digest().into(),
        };
        {
            let control = self.control();
            let mut brokers = control.0.brokers.lock().map_err(persistence)?;
            if brokers.len() >= 16 {
                return Err(unavailable());
            }
            brokers.push(broker.clone());
            if control.stopped() {
                broker.stop();
                return Err(unavailable());
            }
        }
        let credential = self.credential.take().ok_or_else(unavailable)?;
        Ok(BrokerCredential {
            credential,
            binding,
            control: self.control(),
        })
    }
}
impl BrokerCredential {
    pub(super) fn construct(
        &mut self,
        client: &reqwest::Client,
        body: Vec<u8>,
        session: Option<&str>,
    ) -> Result<reqwest::Request> {
        self.control.available()?;
        let request = self
            .credential
            .with_native_secret(&self.binding, |secret| {
                let mut authorization = Zeroizing::new(b"Bearer ".to_vec());
                authorization.extend_from_slice(secret);
                let mut header = reqwest::header::HeaderValue::from_bytes(&authorization)
                    .map_err(|_| unavailable())?;
                header.set_sensitive(true);
                let mut builder = client
                    .post(super::github::ENDPOINT)
                    .header(reqwest::header::AUTHORIZATION, header)
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .header(
                        reqwest::header::ACCEPT,
                        "application/json, text/event-stream",
                    )
                    .header(reqwest::header::ACCEPT_ENCODING, "identity")
                    .header("MCP-Protocol-Version", "2025-11-25")
                    .body(body);
                if let Some(session) = session {
                    builder = builder.header("Mcp-Session-Id", session);
                }
                builder.build().map_err(|_| unavailable())
            })
            .map_err(persistence)??;
        self.control.available()?;
        Ok(request)
    }
}

#[cfg(test)]
impl ConsentSource {
    // Local-consent storage fixture only. This never constructs a live vault,
    // dispatch permit or production credential setup and calls no Keychain API.
    pub(super) fn test_registered(
        service: &Arc<CoordinatorService>,
        core: &Arc<CoreSession>,
    ) -> Self {
        let allocation =
            NativeAllocation::new(GithubReadConfiguration::for_repository("org", "repo").unwrap())
                .unwrap();
        let control = allocation.control();
        let mut intent =
            OriginalWrite::pending(service, core, allocation.original, allocation.binding).unwrap();
        intent.write(core).unwrap();
        let mut registration = intent.registered(core).unwrap();
        registration.write(core).unwrap();
        control.set(SetupPhase::Registered);
        Self {
            service: Arc::clone(service),
            core: Arc::clone(core),
            record: registration.record,
            control,
        }
    }
    pub(super) fn test_copy(&self) -> Self {
        Self {
            service: Arc::clone(&self.service),
            core: Arc::clone(&self.core),
            record: self.record.clone(),
            control: self.control.clone(),
        }
    }
}

#[cfg(test)]
#[path = "external_connections_setup_tests.rs"]
mod tests;
