//! Fixed authenticated HTTP driver. No redirects, retries, GET/reconnect,
//! DELETE/session cleanup, annotated headers, remote URLs or OAuth flow exist.
use super::{
    broker::{ActionPhase, BrokerFailure, ExternalTransportActivation, SessionControl},
    broker_journal as journal,
    grant::BrokerSource,
    mcp_wire::{Frozen, Kind},
    protocol::{Content, ResponseBody, WireError},
    setup::BrokerCredential,
};
use rmcp::model::ServerJsonRpcMessage;
use serde_json::Value;
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::mpsc;
use uuid::Uuid;
const HOST: &str = "api.githubcopilot.com";
struct NoDns;
impl reqwest::dns::Resolve for NoDns {
    fn resolve(&self, _: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async { Err(std::io::Error::other("Unqualified MCP route").into()) })
    }
}
fn tls_configuration() -> std::result::Result<rustls::ClientConfig, BrokerFailure> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    Ok(rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| BrokerFailure::Qualification)?
    .with_root_certificates(roots)
    .with_no_client_auth())
}
fn client(peer: SocketAddr) -> std::result::Result<reqwest::Client, BrokerFailure> {
    if peer.port() != 443 || !codeswitch_runner::release_dns::public_address(peer.ip()) {
        return Err(BrokerFailure::Qualification);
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
        .user_agent("CodeSwitchOS-MCP/1")
        .build()
        .map_err(|_| BrokerFailure::Qualification)
}
pub(super) struct DriverInputs {
    pub(super) session: Uuid,
    pub(super) source: Arc<BrokerSource>,
    pub(super) credential: BrokerCredential,
    pub(super) activation: ExternalTransportActivation,
    pub(super) control: SessionControl,
    pub(super) custody: Arc<dyn super::broker::NativeBrokerCustody>,
    pub(super) catalog: Arc<Mutex<Option<journal::CapturedCatalog>>>,
    pub(super) queue: mpsc::Receiver<Frozen>,
    pub(super) incoming: mpsc::Sender<ServerJsonRpcMessage>,
}
pub(super) async fn drive(inputs: DriverInputs) {
    let DriverInputs {
        session,
        source,
        credential,
        activation,
        control,
        custody,
        catalog,
        mut queue,
        incoming,
    } = inputs;
    let Ok(client) = client(activation.peer()) else {
        control.cancel();
        return;
    };
    let credential = Arc::new(Mutex::new(credential));
    let activation = Arc::new(activation);
    let mut remote_session = None;
    loop {
        let mut frozen = tokio::select! {_=control.cancelled_future()=>break,next=queue.recv()=>match next {Some(v)=>v,None=>break}};
        let action = match &frozen.kind {
            Kind::Call(action) => Some(Arc::clone(action)),
            _ => None,
        };
        let handed = frozen
            .claim_token()
            .map_err(|_| BrokerFailure::Stopped)
            .and_then(|()| {
                custody
                    .handoff(NativeBrokerDispatch {
                        session,
                        source: Arc::clone(&source),
                        credential: Arc::clone(&credential),
                        activation: Arc::clone(&activation),
                        control: control.clone(),
                        catalog: Arc::clone(&catalog),
                        action: action.clone(),
                        client: client.clone(),
                        body: std::mem::take(&mut frozen.body),
                        id: frozen.id.clone(),
                        digest: frozen.digest.clone(),
                        remote_session: remote_session.clone(),
                        initialize: matches!(frozen.kind, Kind::Initialize),
                        notification: matches!(frozen.kind, Kind::Initialized),
                        attempted: false,
                    })
                    .map_err(|_| BrokerFailure::Unavailable)
            });
        let handle = match handed {
            Ok(handle) => {
                frozen.acknowledge(Ok(()));
                handle
            }
            Err(failure) => {
                frozen.acknowledge(Err(WireError::Protocol));
                if let Some(action) = action {
                    finish(
                        &source,
                        &action,
                        ActionPhase::FailedBeforeDispatch,
                        None,
                        Some(failure),
                    );
                }
                control.cancel();
                break;
            }
        };
        // A response callback is insufficient: consume and join the actual
        // child before publishing a native result or terminal action stage.
        let observed = handle.handle.await.unwrap_or(Err(BrokerFailure::Transport));
        match observed {
            Ok(reply) => {
                if matches!(frozen.kind, Kind::Initialize) {
                    remote_session = reply.session;
                } else if reply
                    .session
                    .as_ref()
                    .is_some_and(|s| Some(s) != remote_session.as_ref())
                {
                    control.cancel();
                    break;
                }
                if let Some(value) = reply.value {
                    if matches!(frozen.kind, Kind::Catalog) {
                        let captured = (|| {
                            let bytes = serde_json::to_vec(
                                value.get("result").ok_or(BrokerFailure::Protocol)?,
                            )
                            .map_err(|_| BrokerFailure::Protocol)?;
                            let gate = source
                                .service
                                .store
                                .dispatch_guard()
                                .map_err(|_| BrokerFailure::Journal)?;
                            journal::retain_catalog(&source, &gate, &bytes)
                                .map_err(|_| BrokerFailure::Journal)
                        })();
                        match captured {
                            Ok(value) => {
                                *catalog.lock().unwrap_or_else(|p| p.into_inner()) = Some(value)
                            }
                            Err(_) => {
                                control.cancel();
                                break;
                            }
                        }
                    }
                    if let Some(action) = &action {
                        if let Some(result) = value.get("result") {
                            if !result.get("content").is_some_and(Value::is_array)
                                || result
                                    .get("resultType")
                                    .and_then(Value::as_str)
                                    .is_some_and(|v| v != "complete")
                                || serde_json::to_vec(result).map_or(true, |v| v.len() > 256 * 1024)
                            {
                                finish(
                                    &source,
                                    action,
                                    ActionPhase::Uncertain,
                                    None,
                                    Some(BrokerFailure::Protocol),
                                );
                                control.cancel();
                                break;
                            }
                            finish(
                                &source,
                                action,
                                ActionPhase::Completed,
                                Some(result.clone()),
                                None,
                            );
                        } else {
                            finish(
                                &source,
                                action,
                                ActionPhase::Uncertain,
                                None,
                                Some(BrokerFailure::Protocol),
                            );
                        }
                    }
                    let parsed = serde_json::from_value::<ServerJsonRpcMessage>(value);
                    match parsed {
                        Ok(value) => {
                            if incoming.send(value).await.is_err() {
                                break;
                            }
                        }
                        Err(_) => {
                            control.cancel();
                            break;
                        }
                    }
                }
            }
            Err(failure) => {
                if let Some(action) = &action {
                    finish(&source, action, ActionPhase::Uncertain, None, Some(failure));
                }
                control.cancel();
                break;
            }
        }
    }
    control.cancel();
    queue.close();
    while let Some(mut queued) = queue.recv().await {
        queued.acknowledge(Err(WireError::Protocol));
    }
}
/// Native-only owned request. The renderer cannot create, clone, serialize or
/// inspect it. Its only positive operation returns fixed borrowed submission.
pub struct NativeBrokerDispatch {
    session: Uuid,
    source: Arc<BrokerSource>,
    credential: Arc<Mutex<BrokerCredential>>,
    activation: Arc<ExternalTransportActivation>,
    control: SessionControl,
    catalog: Arc<Mutex<Option<journal::CapturedCatalog>>>,
    action: Option<Arc<super::broker::Action>>,
    client: reqwest::Client,
    body: Vec<u8>,
    id: Option<Value>,
    digest: String,
    remote_session: Option<String>,
    initialize: bool,
    notification: bool,
    attempted: bool,
}
pub struct NativeBrokerSubmission<'a> {
    source: &'a BrokerSource,
    gate: codeswitch_storage::DispatchGuard<'a>,
    _credential: std::sync::MutexGuard<'a, BrokerCredential>,
    control: SessionControl,
    action: Option<Arc<super::broker::Action>>,
    client: reqwest::Client,
    request: reqwest::Request,
    peer: SocketAddr,
    id: Option<Value>,
    initialize: bool,
    notification: bool,
}
/// Opaque custody of the actual HTTP task; only the retained SDK owner observes
/// its completion. Native callers cannot synthesize a successful HTTP outcome.
pub struct NativeBrokerHttp {
    handle: tokio::task::JoinHandle<std::result::Result<Reply, BrokerFailure>>,
}
impl NativeBrokerDispatch {
    pub fn original(&self) -> Uuid {
        self.session
    }
    pub fn prepare(&mut self) -> super::Result<NativeBrokerSubmission<'_>> {
        if self.attempted {
            return Err(super::unavailable());
        }
        self.attempted = true;
        if self.control.cancelled() {
            return Err(super::unavailable());
        }
        self.activation.matches_source(&self.source, self.session)?;
        let gate = self
            .source
            .service
            .store
            .dispatch_guard()
            .map_err(super::persistence)?;
        self.source.current(&gate)?;
        if let Some(action) = &self.action {
            let retained = self.catalog.lock().map_err(super::persistence)?;
            let retained = retained.as_ref().ok_or_else(super::unavailable)?;
            journal::verify_catalog(&self.source, &gate, retained)?;
            let mut journal = action.journal.lock().map_err(super::persistence)?;
            let journal = journal.as_mut().ok_or_else(super::unavailable)?;
            let record = journal.record();
            let wire: Value = serde_json::from_slice(&self.body).map_err(super::persistence)?;
            if wire.get("method").and_then(Value::as_str) != Some("tools/call")
                || wire.get("id") != self.id.as_ref()
                || wire.pointer("/params/name").and_then(Value::as_str)
                    != Some(record.binding.tool.as_str())
                || wire.pointer("/params/arguments") != Some(&record.binding.arguments)
                || record.original != action.original
                || record.binding.session != self.session
                || record.binding.account != *self.source.account()
                || record.binding.project != self.source.project()
                || record.binding.catalog_digest != retained.digest
            {
                return Err(super::unavailable());
            }
            journal.claim(
                &self.source,
                &gate,
                self.id.clone().ok_or_else(super::unavailable)?,
                self.digest.clone(),
            )?;
            action.publish(ActionPhase::DispatchClaimed, None);
        }
        let mut credential = self.credential.lock().map_err(super::persistence)?;
        let request = credential.construct(
            &self.client,
            std::mem::take(&mut self.body),
            self.remote_session.as_deref(),
        )?;
        Ok(NativeBrokerSubmission {
            source: &self.source,
            gate,
            _credential: credential,
            control: self.control.clone(),
            action: self.action.clone(),
            client: self.client.clone(),
            request,
            peer: self.activation.peer(),
            id: self.id.clone(),
            initialize: self.initialize,
            notification: self.notification,
        })
    }
}
impl NativeBrokerSubmission<'_> {
    /// The fixed HTTP task is created while the actual Store guard remains held.
    /// The desktop holds runtime/source/leases and activity.try_lock around this.
    pub fn handoff(self) -> super::Result<NativeBrokerHttp> {
        self.source.current(&self.gate)?;
        if self.control.cancelled() || self.action.as_ref().is_some_and(|a| a.cancelled()) {
            return Err(super::unavailable());
        }
        let global = self.control;
        let operation = self.action;
        let client = self.client;
        let request = self.request;
        let peer = self.peer;
        let id = self.id;
        let initialize = self.initialize;
        let notification = self.notification;
        // Poll the single exact exchange once while Store/runtime/activity are
        // held. Merely creating a future and checking before its later first
        // poll would allow a queued revocation to be bypassed.
        let mut exchange = Box::pin(exchange(
            client,
            request,
            peer,
            id,
            initialize,
            notification,
        ));
        let first = std::future::Future::poll(
            exchange.as_mut(),
            &mut std::task::Context::from_waker(std::task::Waker::noop()),
        );
        let handle = tokio::spawn(async move {
            let continue_original = async move {
                match first {
                    std::task::Poll::Ready(value) => value,
                    std::task::Poll::Pending => exchange.await,
                }
            };
            tokio::pin!(continue_original);
            if let Some(operation) = operation {
                tokio::select! {value=&mut continue_original=>value,_=global.cancelled_future()=>Err(BrokerFailure::Stopped),_=operation.cancelled_future()=>Err(BrokerFailure::Stopped)}
            } else {
                tokio::select! {value=&mut continue_original=>value,_=global.cancelled_future()=>Err(BrokerFailure::Stopped)}
            }
        });
        Ok(NativeBrokerHttp { handle })
    }
}

fn finish(
    source: &BrokerSource,
    action: &super::broker::Action,
    phase: ActionPhase,
    result: Option<Value>,
    failure: Option<BrokerFailure>,
) {
    let saved = (|| {
        let gate = source.service.store.dispatch_guard().map_err(|_| ())?;
        let mut journal = action.journal.lock().map_err(|_| ())?;
        let journal = journal.as_mut().ok_or(())?;
        match journal.finish(source, &gate, phase, result, failure) {
            Ok(phase) => Ok((phase, failure)),
            Err(_) if phase == ActionPhase::Completed => journal
                .finish_negative(source, &gate, BrokerFailure::Unavailable)
                .map(|phase| (phase, Some(BrokerFailure::Unavailable)))
                .map_err(|_| ()),
            Err(_) => Err(()),
        }
    })();
    if let Ok((phase, failure)) = saved {
        action.publish(phase, failure);
    } else {
        action.publish(ActionPhase::Uncertain, Some(BrokerFailure::Journal));
    }
}
/// Called only after the actual SDK/HTTP driver join. It appends negative
/// original evidence and never settles the enclosing native resource owner.
pub(super) fn finish_stopped(source: &BrokerSource, action: &super::broker::Action) {
    finish(
        source,
        action,
        ActionPhase::Uncertain,
        None,
        Some(BrokerFailure::Stopped),
    );
}
struct Reply {
    session: Option<String>,
    value: Option<Value>,
}
async fn exchange(
    client: reqwest::Client,
    request: reqwest::Request,
    peer: SocketAddr,
    id: Option<Value>,
    initialize: bool,
    notification: bool,
) -> std::result::Result<Reply, BrokerFailure> {
    let mut response = client
        .execute(request)
        .await
        .map_err(|_| BrokerFailure::Transport)?;
    if response.url().as_str() != super::github::ENDPOINT || response.remote_addr() != Some(peer) {
        return Err(BrokerFailure::Protocol);
    }
    if matches!(response.status().as_u16(), 401 | 403) {
        return Err(BrokerFailure::Authentication);
    }
    if response.headers().len() > 64
        || response
            .headers()
            .iter()
            .map(|(n, v)| n.as_str().len() + v.as_bytes().len())
            .sum::<usize>()
            > 16 * 1024
        || response
            .headers()
            .contains_key(reqwest::header::CONTENT_ENCODING)
    {
        return Err(BrokerFailure::Bound);
    }
    let sessions: Vec<_> = response
        .headers()
        .get_all("mcp-session-id")
        .iter()
        .collect();
    if sessions.len() > 1 {
        return Err(BrokerFailure::Protocol);
    }
    let session = sessions
        .first()
        .map(|v| {
            v.to_str()
                .ok()
                .filter(|v| {
                    !v.is_empty() && v.len() <= 256 && v.bytes().all(|b| (33..=126).contains(&b))
                })
                .map(str::to_owned)
                .ok_or(BrokerFailure::Protocol)
        })
        .transpose()?;
    if notification {
        notification_ack(&mut response).await?;
        return Ok(Reply {
            session,
            value: None,
        });
    }
    if response.status().as_u16() != 200 {
        return Err(BrokerFailure::Transport);
    }
    let types: Vec<_> = response
        .headers()
        .get_all(reqwest::header::CONTENT_TYPE)
        .iter()
        .collect();
    if types.len() != 1 {
        return Err(BrokerFailure::Protocol);
    }
    let content = match types[0]
        .to_str()
        .ok()
        .and_then(|s| s.split(';').next())
        .map(str::trim)
    {
        Some("application/json") => Content::Json,
        Some("text/event-stream") => Content::Events,
        _ => return Err(BrokerFailure::Protocol),
    };
    let mut body = ResponseBody::new(content);
    let mut terminal = None;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| BrokerFailure::Transport)?
    {
        observe_batch(
            body.push(&chunk).map_err(|_| BrokerFailure::Bound)?,
            id.as_ref(),
            initialize,
            &mut terminal,
        )?;
    }
    let last = body.finish().map_err(|_| BrokerFailure::Protocol)?;
    observe_batch(
        last.into_iter().collect(),
        id.as_ref(),
        initialize,
        &mut terminal,
    )?;
    if let Some(value) = terminal {
        return Ok(Reply {
            session,
            value: Some(value),
        });
    }

    Err(BrokerFailure::Transport)
}
// A notification ACK cannot hide a second message in an unknown-length or
// chunked response. Requiring actual EOF also rejects truncation before success.
async fn notification_ack(
    response: &mut reqwest::Response,
) -> std::result::Result<(), BrokerFailure> {
    if response.status().as_u16() != 202 || response.content_length().is_some_and(|n| n != 0) {
        return Err(BrokerFailure::Protocol);
    }
    if response
        .chunk()
        .await
        .map_err(|_| BrokerFailure::Transport)?
        .is_some()
    {
        return Err(BrokerFailure::Protocol);
    }
    Ok(())
}
fn observe_batch(
    values: Vec<Value>,
    id: Option<&Value>,
    initialize: bool,
    terminal: &mut Option<Value>,
) -> std::result::Result<(), BrokerFailure> {
    for value in values {
        if let Some(value) = matching(value, id, initialize)? {
            if terminal.is_some() {
                return Err(BrokerFailure::Protocol);
            }
            *terminal = Some(value);
        }
    }
    Ok(())
}

fn matching(
    value: Value,
    id: Option<&Value>,
    initialize: bool,
) -> std::result::Result<Option<Value>, BrokerFailure> {
    let object = value.as_object().ok_or(BrokerFailure::Protocol)?;
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(BrokerFailure::Protocol);
    }
    if let Some(method) = object.get("method").and_then(Value::as_str) {
        if object.contains_key("id") {
            return Err(BrokerFailure::Protocol);
        }
        return match method {
            "notifications/progress" => Ok(None),
            "notifications/tools/list_changed" => Err(BrokerFailure::CatalogChanged),
            _ => Err(BrokerFailure::Protocol),
        };
    }
    if object.get("id") != id
        || object.contains_key("result") == object.contains_key("error")
        || object
            .keys()
            .any(|k| !["jsonrpc", "id", "result", "error"].contains(&k.as_str()))
    {
        return Err(BrokerFailure::Protocol);
    }
    if initialize
        && object
            .get("result")
            .and_then(|v| v.get("protocolVersion"))
            .and_then(Value::as_str)
            != Some("2025-11-25")
    {
        return Err(BrokerFailure::Protocol);
    }
    Ok(Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn every_received_sse_event_is_checked_before_a_result_is_accepted() {
        for result in [json!({"content":[]}), json!({"tools":[]})] {
            let answer = json!({"jsonrpc":"2.0","id":1,"result":result});
            for tail in [
                json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"}),
                answer.clone(),
                json!({"jsonrpc":"2.0","id":2,"method":"roots/list"}),
            ] {
                let batch = format!("data: {}\n\ndata: {}\n\n", answer, tail);
                let mut body = ResponseBody::new(Content::Events);
                let parsed = body.push(batch.as_bytes()).unwrap();
                let mut terminal = None;
                assert!(observe_batch(parsed, Some(&json!(1)), false, &mut terminal).is_err());
            }
            let mut terminal = None;
            observe_batch(vec![answer], Some(&json!(1)), false, &mut terminal).unwrap();
            assert!(observe_batch(
                vec![json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"})],
                Some(&json!(1)),
                false,
                &mut terminal
            )
            .is_err());
        }
    }
    #[test]
    fn actual_chunked_notification_ack_requires_empty_complete_body() {
        use std::io::{Read, Write};
        for body in [
            "0\r\n\r\n".to_string(),
            {
                let changed = r#"{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}"#;
                format!("{:x}\r\n{}\r\n0\r\n\r\n", changed.len(), changed)
            },
            "".to_string(), // Missing final chunk is an uncertain transport.
        ] {
            let expected_empty = body == "0\r\n\r\n";
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = [0; 4096];
                assert!(stream.read(&mut request).unwrap() > 0);
                write!(stream, "HTTP/1.1 202 Accepted\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{}", body).unwrap();
            });
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let observed = runtime.block_on(async {
                // Parser fixture only: no production endpoint, vault, broker,
                // activation proof or native dispatch capability is constructed.
                let client = reqwest::Client::builder()
                    .tls_backend_preconfigured(tls_configuration().unwrap())
                    .no_proxy()
                    .timeout(Duration::from_secs(2))
                    .build()
                    .unwrap();
                let mut response = client
                    .get(format!("http://{address}/ack"))
                    .send()
                    .await
                    .unwrap();
                notification_ack(&mut response).await
            });
            server.join().unwrap();
            assert_eq!(observed.is_ok(), expected_empty);
        }
    }
}
