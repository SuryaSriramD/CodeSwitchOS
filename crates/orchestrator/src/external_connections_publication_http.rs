//! One fixed native GitHub HTTPS exchange per retained original. The live
//! workflow and qualified runtime are required before obtaining a vault owner.
//! Neither a stored intent nor an empty reconciliation can create another POST.
use super::*;
use crate::external_connections::{
    broker::SessionControl,
    publication_profile::{GithubPublicationConfiguration, ENDPOINT},
    publication_setup::{CredentialSetup, PublicationCredential},
};
use std::{
    future::Future,
    sync::{Mutex, MutexGuard},
    task::{Context, Poll, Waker},
    thread::JoinHandle,
};
const HOST: &str = "api.github.com";
const MAX_RESPONSE: usize = 2 * 1024 * 1024;

#[derive(Clone)]
pub struct PublicationStop {
    control: SessionControl,
    workflow: VolumeCancellation,
    startup: Arc<Mutex<Option<(Uuid, SessionControl)>>>,
}
impl PublicationStop {
    pub fn stop(&self) {
        self.workflow.cancel();
        self.control.cancel();
        if let Some((_, latch)) = &*self.startup.lock().unwrap_or_else(|p| p.into_inner()) {
            latch.cancel();
        }
    }
    pub fn stopped(&self) -> bool {
        self.control.cancelled() || self.workflow.is_cancelled()
    }
}
fn require_startup(stop: &PublicationStop, original: Uuid) -> Result<()> {
    let startup = stop.startup.lock().map_err(persistence)?;
    if startup
        .as_ref()
        .is_none_or(|(selected, _)| *selected != original)
    {
        return Err(unavailable());
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub enum PublicationHttpRoute {
    SubmitNext,
    InspectOriginal,
}
/// Desktop implements only this typed handoff. It holds the exact runtime,
/// source, resources and leases while preparing, then activity.try_lock through
/// submission. There is no arbitrary effect closure or credential argument.
pub trait NativePublicationCustody: Send + Sync {
    fn handoff(&self, dispatch: &mut NativePublicationDispatch) -> Result<()>;
}
struct NoDns;
impl reqwest::dns::Resolve for NoDns {
    fn resolve(&self, _: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async { Err(std::io::Error::other("Unqualified publication route").into()) })
    }
}
fn tls_configuration() -> Result<rustls::ClientConfig> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    Ok(rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(persistence)?
    .with_root_certificates(roots)
    .with_no_client_auth())
}
fn client(peer: SocketAddr) -> Result<reqwest::Client> {
    if peer.port() != 443 || !codeswitch_runner::release_dns::public_address(peer.ip()) {
        return Err(unavailable());
    }
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls_configuration()?)
        .https_only(true)
        .http1_only()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_gzip()
        .no_brotli()
        .no_zstd()
        .no_deflate()
        .referer(false)
        .connection_verbose(false)
        .pool_max_idle_per_host(0)
        .pool_idle_timeout(Duration::ZERO)
        .http1_max_headers(64)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .dns_resolver(Arc::new(NoDns))
        .resolve(HOST, peer)
        .user_agent("CodeSwitchOS-GitHub-Publication/1")
        .build()
        .map_err(persistence)
}
/// Only this module can construct a credential-bearing request. The vault
/// bridge accepts this sealed value, never a caller URL, body or header list.
pub(in crate::external_connections) struct FixedRequest {
    configuration_digest: String,
    method: reqwest::Method,
    url: reqwest::Url,
    body: Vec<u8>,
}
impl FixedRequest {
    pub(in crate::external_connections) fn configuration_digest(&self) -> &str {
        &self.configuration_digest
    }
    pub(in crate::external_connections) fn build(
        self,
        client: &reqwest::Client,
        authorization: reqwest::header::HeaderValue,
    ) -> Result<reqwest::Request> {
        require_origin(&self.url)?;
        client
            .request(self.method, self.url)
            .header(reqwest::header::AUTHORIZATION, authorization)
            .header(reqwest::header::ACCEPT, "application/vnd.github+json")
            .header(reqwest::header::ACCEPT_ENCODING, "identity")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(self.body)
            .build()
            .map_err(persistence)
    }
    fn from_original(
        workflow: &NativePublicationWorkflow,
        request: &PublicationRestRequest,
        route: PublicationHttpRoute,
    ) -> Result<Self> {
        Self::from_preview(&workflow.preview, request, route)
    }
    fn from_preview(
        preview: &PublicationPreview,
        request: &PublicationRestRequest,
        route: PublicationHttpRoute,
    ) -> Result<Self> {
        let configuration =
            GithubPublicationConfiguration::for_repository(&preview.owner, &preview.repository)?;
        let rest = preview.rest_plan.as_ref().ok_or_else(unavailable)?;
        if rest.configuration_digest != configuration.digest() {
            return Err(unavailable());
        }
        let prefix = format!(
            "/repos/{}/{}",
            configuration.owner(),
            configuration.repository()
        );
        if !request.path().starts_with(&format!("{prefix}/")) {
            return Err(unavailable());
        }
        let mut url = reqwest::Url::parse(ENDPOINT).map_err(persistence)?;
        let (method, body) = match route {
            PublicationHttpRoute::SubmitNext => {
                url.set_path(request.path());
                (reqwest::Method::POST, request.body().to_vec())
            }
            PublicationHttpRoute::InspectOriginal => {
                let suffix = match request.kind() {
                    PublicationRestKind::Blob => format!("/git/blobs/{}", request.expected_oid()),
                    PublicationRestKind::Tree => format!("/git/trees/{}", request.expected_oid()),
                    PublicationRestKind::Commit => {
                        format!("/git/commits/{}", request.expected_oid())
                    }
                    PublicationRestKind::NewBranch => {
                        format!("/git/ref/heads/{}", preview.head_branch)
                    }
                    PublicationRestKind::DraftPullRequest => "/pulls".into(),
                };
                url.set_path(&format!("{prefix}{suffix}"));
                if request.kind() == PublicationRestKind::DraftPullRequest {
                    url.query_pairs_mut()
                        .append_pair("state", "all")
                        .append_pair(
                            "head",
                            &format!("{}:{}", configuration.owner(), preview.head_branch),
                        )
                        .append_pair("base", &preview.base_branch)
                        .append_pair("per_page", "100")
                        .append_pair("page", "1");
                }
                (reqwest::Method::GET, Vec::new())
            }
        };
        require_origin(&url)?;
        Ok(Self {
            configuration_digest: configuration.digest().into(),
            method,
            url,
            body,
        })
    }
}
fn require_origin(url: &reqwest::Url) -> Result<()> {
    if url.scheme() != "https"
        || url.host_str() != Some(HOST)
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(unavailable());
    }
    Ok(())
}
/// Native live owner only. Construction does not read Keychain or contact the
/// network; moving the add-only credential requires acknowledged content
/// approval and the exact armed runtime under the real Store guard.
pub struct PublicationHttpOwner {
    source: Arc<PublicationSource>,
    workflow: Mutex<NativePublicationWorkflow>,
    credential: Mutex<PublicationCredential>,
    client: reqwest::Client,
    stop: PublicationStop,
    active: Mutex<Option<Arc<ExchangeSlot>>>,
}
impl PublicationHttpOwner {
    pub fn retain(
        workflow: NativePublicationWorkflow,
        setup: &mut CredentialSetup,
    ) -> Result<Arc<Self>> {
        let source = Arc::clone(&workflow.source);
        let gate = source.service.store.dispatch_guard().map_err(persistence)?;
        workflow.current(&gate)?;
        workflow.journal.observe_last(&source.service, &gate)?;
        let runtime = workflow.runtime.as_ref().ok_or_else(unavailable)?;
        runtime.matches(&source, &workflow.binding)?;
        if workflow
            .journal
            .last
            .as_ref()
            .is_none_or(|v| v.phase != PublicationWorkflowPhase::Approved)
        {
            return Err(unavailable());
        }
        let client = client(runtime.peer)?;
        let stop = PublicationStop {
            control: SessionControl::new(),
            workflow: workflow.stop.clone(),
            startup: Arc::new(Mutex::new(None)),
        };
        source.link_stop(stop.clone())?;
        let credential = setup.take_publication_credential(&source, &gate, stop.clone())?;
        drop(gate);
        Ok(Arc::new(Self {
            source,
            workflow: Mutex::new(workflow),
            credential: Mutex::new(credential),
            client,
            stop,
            active: Mutex::new(None),
        }))
    }
    pub fn stop_control(&self) -> PublicationStop {
        self.stop.clone()
    }
    /// Retain the returned native thread before releasing it. A native UUID is
    /// allocated before its effect; status/Stop retain that same original.
    pub fn retain_worker(
        self: &Arc<Self>,
        route: PublicationHttpRoute,
        custody: Arc<dyn NativePublicationCustody>,
    ) -> Result<NativePublicationWorker> {
        if self.stop.stopped() {
            return Err(unavailable());
        }
        let mut active = self.active.lock().map_err(persistence)?;
        if active.is_some() {
            return Err(unavailable());
        }
        let original = Uuid::new_v4();
        let slot = Arc::new(ExchangeSlot {
            original,
            state: Mutex::new(ExchangeState::Prepared),
        });
        *active = Some(Arc::clone(&slot));
        let latch = SessionControl::new();
        {
            let mut startup = self.stop.startup.lock().map_err(persistence)?;
            if startup.is_some() {
                return Err(unavailable());
            }
            *startup = Some((original, latch.clone()));
            if self.stop.stopped() {
                latch.cancel();
            }
        }
        let worker_latch = latch.clone();
        let owner = Arc::clone(self);
        let thread_slot = Arc::clone(&slot);
        let thread=std::thread::Builder::new().name(format!("codeswitch-publication-{original}")).spawn(move|| {
            if !worker_latch.wait_for_release() {return;}
            let _scope=tracing::subscriber::set_default(tracing::subscriber::NoSubscriber::default());
            thread_local! {static TRACE:std::cell::RefCell<Option<tracing::subscriber::DefaultGuard>>=const {std::cell::RefCell::new(None)};}
            let runtime=tokio::runtime::Builder::new_current_thread().enable_all().max_blocking_threads(1)
                .on_thread_start(||TRACE.with(|t|*t.borrow_mut()=Some(tracing::subscriber::set_default(tracing::subscriber::NoSubscriber::default()))))
                .on_thread_stop(||TRACE.with(|t|{t.borrow_mut().take();})).build();
            if let Ok(runtime)=runtime {
                runtime.block_on(async {
                    let mut dispatch=NativePublicationDispatch {owner:Arc::clone(&owner),slot:Arc::clone(&thread_slot),route,attempted:false};
                    let _handed=custody.handoff(&mut dispatch);
                    // Even a lost handoff ACK cannot lose the retained child.
                    // Its actual JoinHandle remains in the slot before return.
                    loop {
                        if owner.stop.stopped() {owner.stop.stop();}
                        let finished={let state=thread_slot.state.lock().unwrap_or_else(|p|p.into_inner());match &*state {ExchangeState::Running(handle)=>handle.is_finished(),_=>true}};
                        if finished {break;}
                        tokio::time::sleep(Duration::from_millis(2)).await;
                    }
                    let _=join_child(&thread_slot);
                });
            }
        }).map_err(persistence)?;
        Ok(NativePublicationWorker {
            owner: Arc::clone(self),
            slot,
            latch,
            thread: Some(thread),
            joined: false,
            published: None,
        })
    }
}
struct ExchangeSlot {
    original: Uuid,
    state: Mutex<ExchangeState>,
}
enum ExchangeState {
    Prepared,
    Running(tokio::task::JoinHandle<std::result::Result<NativePublicationResponse, ()>>),
    Joined(Option<NativePublicationResponse>),
}
fn join_child(slot: &ExchangeSlot) -> Result<()> {
    let mut state = slot.state.lock().map_err(persistence)?;
    match &mut *state {
        ExchangeState::Prepared => {
            *state = ExchangeState::Joined(None);
            Ok(())
        }
        ExchangeState::Joined(_) => Ok(()),
        ExchangeState::Running(handle) => {
            if !handle.is_finished() {
                return Err(unavailable());
            }
            match Future::poll(
                std::pin::Pin::new(handle),
                &mut Context::from_waker(Waker::noop()),
            ) {
                Poll::Ready(result) => {
                    #[cfg(test)]
                    match &result {
                        Err(error) => eprintln!(
                            "publication exchange join failure: cancelled={} panic={}",
                            error.is_cancelled(),
                            error.is_panic()
                        ),
                        Ok(Err(())) => eprintln!("publication exchange joined without response"),
                        Ok(Ok(_)) => {}
                    }
                    *state = ExchangeState::Joined(result.ok().and_then(std::result::Result::ok));
                    Ok(())
                }
                Poll::Pending => Err(unavailable()),
            }
        }
    }
}
/// Original OS thread custody, independent of any IPC reply. Only actual join
/// allows response publication; a panic or an unjoined child keeps the fence.
pub struct NativePublicationWorker {
    owner: Arc<PublicationHttpOwner>,
    slot: Arc<ExchangeSlot>,
    latch: SessionControl,
    thread: Option<JoinHandle<()>>,
    joined: bool,
    published: Option<PublicationWorkflowView>,
}
impl NativePublicationWorker {
    pub fn original(&self) -> Uuid {
        self.slot.original
    }
    pub fn release_original(&self) -> Result<()> {
        if self.owner.stop.stopped() {
            self.latch.cancel();
            return Err(unavailable());
        }
        self.latch.release_original()
    }
    pub fn stop(&self) {
        self.owner.stop.stop();
        self.latch.cancel();
    }
    pub fn is_finished(&self) -> bool {
        self.joined || self.thread.as_ref().is_some_and(JoinHandle::is_finished)
    }
    pub fn joined(&self) -> bool {
        self.joined
    }
    pub fn join_and_publish(&mut self) -> Result<Option<PublicationWorkflowView>> {
        if let Some(view) = &self.published {
            return Ok(Some(view.clone()));
        }
        if !self.joined {
            if !self.thread.as_ref().is_some_and(JoinHandle::is_finished) {
                return Ok(None);
            }
            // A panicked original is still joined but not successful evidence.
            let result = self.thread.take().ok_or_else(unavailable)?.join();
            self.joined = true;
            if result.is_err() {
                return Err(unavailable());
            }
        }
        let mut workflow = self.owner.workflow.lock().map_err(persistence)?;
        let state = self.slot.state.lock().map_err(persistence)?;
        let mut active = self.owner.active.lock().map_err(persistence)?;
        if active.as_ref().is_none_or(|s| !Arc::ptr_eq(s, &self.slot)) {
            return Err(unavailable());
        }
        require_startup(&self.owner.stop, self.slot.original)?;
        let response = match &*state {
            ExchangeState::Joined(value) => value.as_ref(),
            ExchangeState::Prepared => None,
            ExchangeState::Running(_) => return Err(unavailable()),
        };
        let result = if let Some(response) = response.filter(|_| !self.owner.stop.stopped()) {
            workflow.observe_response(response)
        } else {
            let gate = self
                .owner
                .source
                .service
                .store
                .dispatch_guard()
                .map_err(persistence)?;
            let guards = self.owner.source.negative_guards(&gate)?;
            let stopped = self.owner.stop.stopped();
            workflow.journal.observation(
                &self.owner.source.service,
                &gate,
                guards,
                PublicationRemoteObservation::Unresolved,
                stopped,
            )
        };
        let view = result?;
        // Retirement is exact and after actual thread+child join and original
        // journal publication. Failure retains this slot and forbids another.
        // Only this tiny mutex is shared with independent Stop. Never retain
        // it across Store/source/journal work; the active slot prevents another
        // native action from replacing the original while it is unlocked.
        let mut startup = self.owner.stop.startup.lock().map_err(persistence)?;
        if startup
            .as_ref()
            .is_none_or(|(original, _)| *original != self.slot.original)
        {
            return Err(unavailable());
        }
        *startup = None;
        *active = None;
        self.published = Some(view.clone());
        Ok(Some(view))
    }
}
/// Nonclone one-attempt command. No body, URL, token or submission callback is
/// supplied by desktop. The returned guard must be handed off under its held
/// native runtime/resources/lease gate.
pub struct NativePublicationDispatch {
    owner: Arc<PublicationHttpOwner>,
    slot: Arc<ExchangeSlot>,
    route: PublicationHttpRoute,
    attempted: bool,
}
pub struct NativePublicationSubmission<'a> {
    dispatch: &'a NativePublicationDispatch,
    workflow: MutexGuard<'a, NativePublicationWorkflow>,
    state: MutexGuard<'a, ExchangeState>,
    gate: DispatchGuard<'a>,
    _credential: MutexGuard<'a, PublicationCredential>,
    request: reqwest::Request,
    identity: PublicationRequestIdentity,
    peer: SocketAddr,
}
impl NativePublicationDispatch {
    pub fn belongs_to(&self, owner: &PublicationHttpOwner) -> bool {
        std::ptr::eq(self.owner.as_ref(), owner)
    }
    pub fn original(&self) -> Uuid {
        self.slot.original
    }
    pub fn prepare(&mut self) -> Result<NativePublicationSubmission<'_>> {
        if self.attempted {
            return Err(unavailable());
        }
        self.attempted = true;
        if self.owner.stop.stopped() {
            return Err(unavailable());
        }
        let mut workflow = self.owner.workflow.lock().map_err(persistence)?;
        let state = self.slot.state.lock().map_err(persistence)?;
        if !matches!(*state, ExchangeState::Prepared) {
            return Err(unavailable());
        }
        let gate = self
            .owner
            .source
            .service
            .store
            .dispatch_guard()
            .map_err(persistence)?;
        workflow.current(&gate)?;
        workflow
            .runtime
            .as_ref()
            .ok_or_else(unavailable)?
            .matches(&self.owner.source, &workflow.binding)?;
        let request = match self.route {
            PublicationHttpRoute::SubmitNext => workflow.claim_next_under_dispatch(&gate)?.request,
            PublicationHttpRoute::InspectOriginal => {
                workflow
                    .journal
                    .observe_last(&self.owner.source.service, &gate)?;
                let last = workflow.journal.last.as_ref().ok_or_else(unavailable)?;
                if last.stopped
                    || !matches!(
                        last.phase,
                        PublicationWorkflowPhase::Intent | PublicationWorkflowPhase::Observed
                    )
                    || last
                        .observation
                        .as_ref()
                        .is_some_and(|v| v != &PublicationRemoteObservation::Unresolved)
                {
                    return Err(unavailable());
                }
                publication_rest::frozen_request(
                    &workflow.bundle,
                    &workflow.preview,
                    last.request.as_ref().ok_or_else(unavailable)?.index,
                )?
            }
        };
        let identity = workflow
            .journal
            .last
            .as_ref()
            .and_then(|r| r.request.clone())
            .ok_or_else(unavailable)?;
        if identity.digest != request.digest() {
            return Err(unavailable());
        }
        let fixed = FixedRequest::from_original(&workflow, &request, self.route)?;
        let mut credential = self.owner.credential.lock().map_err(persistence)?;
        // This is the first secret lookup, after exact native approval, current
        // grant/generations/policy, original intent and actual Store admission.
        let request = credential.construct(&self.owner.client, fixed)?;
        let peer = workflow.runtime.as_ref().ok_or_else(unavailable)?.peer;
        Ok(NativePublicationSubmission {
            dispatch: self,
            workflow,
            state,
            gate,
            _credential: credential,
            request,
            identity,
            peer,
        })
    }
}
impl NativePublicationSubmission<'_> {
    pub fn handoff(mut self) -> Result<()> {
        self.workflow.current(&self.gate)?;
        self.workflow
            .runtime
            .as_ref()
            .ok_or_else(unavailable)?
            .matches(&self.dispatch.owner.source, &self.workflow.binding)?;
        if self.dispatch.owner.stop.stopped() {
            return Err(unavailable());
        }
        let owner = &self.dispatch.owner;
        let original = self.workflow.binding.workflow;
        let approval = self.workflow.binding.approval;
        let request_digest = self.identity.digest;
        let route = match self.dispatch.route {
            PublicationHttpRoute::SubmitNext => PublicationResponseRoute::Submission,
            PublicationHttpRoute::InspectOriginal => PublicationResponseRoute::Reconciliation,
        };
        begin_exchange(
            &mut self.state,
            ExchangeStart {
                client: owner.client.clone(),
                request: self.request,
                peer: self.peer,
                original,
                approval,
                request_digest,
                route,
            },
            owner.stop.control.clone(),
        )
    }
}
struct ExchangeStart {
    client: reqwest::Client,
    request: reqwest::Request,
    peer: SocketAddr,
    original: Uuid,
    approval: Uuid,
    request_digest: String,
    route: PublicationResponseRoute,
}
fn begin_exchange(
    state: &mut ExchangeState,
    start: ExchangeStart,
    control: SessionControl,
) -> Result<()> {
    if !matches!(state, ExchangeState::Prepared) || control.cancelled() {
        return Err(unavailable());
    }
    let ExchangeStart {
        client,
        request,
        peer,
        original,
        approval,
        request_digest,
        route,
    } = start;
    let mut exchange = Box::pin(exchange(client, request, peer));
    // First execution of this exact future occurs while all native guards
    // are held. A queued revocation cannot bypass admission before dequeue.
    let first = Future::poll(exchange.as_mut(), &mut Context::from_waker(Waker::noop()));
    let handle = tokio::spawn(async move {
        let original_exchange = async move {
            match first {
                Poll::Ready(value) => value,
                Poll::Pending => exchange.await,
            }
        };
        tokio::pin!(original_exchange);
        let result = tokio::select! {value=&mut original_exchange=>value,_=control.cancelled_future()=>Err(())};
        result.map(|(status, body)| NativePublicationResponse {
            original,
            approval,
            request_digest,
            route,
            status,
            body,
        })
    });
    // The original child handle is stored before the handoff ACK. The
    // calling worker finds this same slot even if its custody reply is lost.
    *state = ExchangeState::Running(handle);
    Ok(())
}

async fn exchange(
    client: reqwest::Client,
    request: reqwest::Request,
    peer: SocketAddr,
) -> std::result::Result<(u16, Vec<u8>), ()> {
    let expected = request.url().clone();
    let mut response = client.execute(request).await.map_err(|error| {
        #[cfg(test)]
        eprintln!(
            "publication exchange request failure: timeout={} connect={} body={} request={}",
            error.is_timeout(),
            error.is_connect(),
            error.is_body(),
            error.is_request()
        );
        let _ = error;
    })?;
    if response.url() != &expected || response.remote_addr() != Some(peer) {
        #[cfg(test)]
        eprintln!(
            "publication exchange route mismatch: url={} peer={}",
            response.url() == &expected,
            response.remote_addr() == Some(peer)
        );
        return Err(());
    }
    let status = response.status().as_u16();
    let headers = response.headers();
    let encodings = headers
        .get_all(reqwest::header::CONTENT_ENCODING)
        .iter()
        .collect::<Vec<_>>();
    if encodings.len() > 1
        || encodings
            .first()
            .is_some_and(|v| v.as_bytes() != b"identity")
    {
        return Err(());
    }
    let types = headers
        .get_all(reqwest::header::CONTENT_TYPE)
        .iter()
        .collect::<Vec<_>>();
    if types.len() != 1
        || !types[0].to_str().ok().is_some_and(|v| {
            matches!(
                v.split(';').next().map(str::trim),
                Some("application/json" | "application/vnd.github+json")
            )
        })
    {
        return Err(());
    }
    if response
        .content_length()
        .is_some_and(|len| len > MAX_RESPONSE as u64)
    {
        return Err(());
    }
    // A paged response is incomplete evidence. Never follow remote links.
    if headers.contains_key(reqwest::header::LINK) {
        return Err(());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        #[cfg(test)]
        eprintln!(
            "publication exchange body failure: timeout={} body={}",
            error.is_timeout(),
            error.is_body()
        );
        let _ = error;
    })? {
        if chunk.len() > MAX_RESPONSE.saturating_sub(body.len()) {
            return Err(());
        }
        body.extend_from_slice(&chunk);
    }
    if body.is_empty() {
        #[cfg(test)]
        eprintln!("publication exchange empty complete body");
        return Err(());
    }
    Ok((status, body))
}

#[cfg(test)]
#[path = "external_connections_publication_http_tests.rs"]
mod tests;
