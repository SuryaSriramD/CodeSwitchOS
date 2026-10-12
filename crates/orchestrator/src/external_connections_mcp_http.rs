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
fn client(peer: SocketAddr) -> std::result::Result<reqwest::Client, BrokerFailure> {
    if peer.port() != 443 || !codeswitch_runner::release_dns::public_address(peer.ip()) {
        return Err(BrokerFailure::Qualification);
    }
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| BrokerFailure::Qualification)?
    .with_root_certificates(roots)
    .with_no_client_auth();
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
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
pub(super) async fn drive(
    session: Uuid,
    source: Arc<BrokerSource>,
    mut credential: BrokerCredential,
    activation: ExternalTransportActivation,
    control: SessionControl,
    catalog: Arc<Mutex<Option<journal::CapturedCatalog>>>,
    mut queue: mpsc::Receiver<Frozen>,
    incoming: mpsc::Sender<ServerJsonRpcMessage>,
) {
    let Ok(client) = client(activation.peer()) else {
        control.cancel();
        return;
    };
    let mut remote_session = None;
    loop {
        let mut frozen = tokio::select! {_=control.cancelled_future()=>break,next=queue.recv()=>match next {Some(v)=>v,None=>break}};
        let action = match &frozen.kind {
            Kind::Call(action) => Some(Arc::clone(action)),
            _ => None,
        };
        // Synchronous native admission and handoff share the actual Store guard.
        // No callback can replace the fixed request or the reqwest execution.
        let handed = (|| {
            frozen.claim_token().map_err(|_| BrokerFailure::Stopped)?;
            if control.cancelled() {
                return Err(BrokerFailure::Stopped);
            }
            activation
                .matches_source(&source)
                .map_err(|_| BrokerFailure::Qualification)?;
            let gate = source
                .service
                .store
                .dispatch_guard()
                .map_err(|_| BrokerFailure::Journal)?;
            source
                .current(&gate)
                .map_err(|_| BrokerFailure::Unavailable)?;
            if let Some(action) = &action {
                let retained = catalog.lock().map_err(|_| BrokerFailure::Unavailable)?;
                let retained = retained.as_ref().ok_or(BrokerFailure::Unavailable)?;
                journal::verify_catalog(&source, &gate, retained)
                    .map_err(|_| BrokerFailure::Journal)?;
                let mut journal = action.journal.lock().map_err(|_| BrokerFailure::Journal)?;
                let journal = journal.as_mut().ok_or(BrokerFailure::Journal)?;
                let record = journal.record();
                let wire: Value =
                    serde_json::from_slice(&frozen.body).map_err(|_| BrokerFailure::Protocol)?;
                if wire.get("method").and_then(Value::as_str) != Some("tools/call")
                    || wire.get("id") != frozen.id.as_ref()
                    || wire.pointer("/params/name").and_then(Value::as_str)
                        != Some(record.binding.tool.as_str())
                    || wire.pointer("/params/arguments") != Some(&record.binding.arguments)
                {
                    return Err(BrokerFailure::Protocol);
                }
                if record.original != action.original
                    || record.binding.session != session
                    || record.binding.account != *source.account()
                    || record.binding.project != source.project()
                    || record.binding.catalog_digest != retained.digest
                {
                    return Err(BrokerFailure::Unavailable);
                }
                journal
                    .claim(
                        &source,
                        &gate,
                        frozen.id.clone().ok_or(BrokerFailure::Protocol)?,
                        frozen.digest.clone(),
                    )
                    .map_err(|_| BrokerFailure::Journal)?;
                action.publish(ActionPhase::DispatchClaimed, None);
            }
            let request = credential
                .construct(
                    &client,
                    std::mem::take(&mut frozen.body),
                    remote_session.as_deref(),
                )
                .map_err(|_| BrokerFailure::Authentication)?;
            source
                .current(&gate)
                .map_err(|_| BrokerFailure::Unavailable)?;
            if control.cancelled() || action.as_ref().is_some_and(|a| a.cancelled()) {
                return Err(BrokerFailure::Stopped);
            }
            let client = client.clone();
            let original_id = frozen.id.clone();
            let peer = activation.peer();
            let is_init = matches!(frozen.kind, Kind::Initialize);
            let is_notification = matches!(frozen.kind, Kind::Initialized);
            let global = control.clone();
            let operation = action.clone();
            // The fixed authenticated request is now owned by this retained
            // actual HTTP task; this is the native handoff linearization point.
            let handle = tokio::spawn(async move {
                let exchange =
                    exchange(client, request, peer, original_id, is_init, is_notification);
                tokio::pin!(exchange);
                if let Some(operation) = operation {
                    tokio::select! {value=&mut exchange=>value,_=global.cancelled_future()=>Err(BrokerFailure::Stopped),_=operation.cancelled_future()=>Err(BrokerFailure::Stopped)}
                } else {
                    tokio::select! {value=&mut exchange=>value,_=global.cancelled_future()=>Err(BrokerFailure::Stopped)}
                }
            });
            Ok(handle)
        })();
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
        let observed = handle.await.unwrap_or(Err(BrokerFailure::Transport));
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
        journal
            .as_mut()
            .ok_or(())?
            .finish(source, &gate, phase, result, failure)
            .map_err(|_| ())
    })();
    if saved.is_ok() {
        action.publish(phase, failure);
    } else {
        action.publish(ActionPhase::Uncertain, Some(BrokerFailure::Journal));
    }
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
        if response.status().as_u16() != 202 || response.content_length().is_some_and(|n| n != 0) {
            return Err(BrokerFailure::Protocol);
        }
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
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| BrokerFailure::Transport)?
    {
        for value in body.push(&chunk).map_err(|_| BrokerFailure::Bound)? {
            if let Some(value) = matching(value, id.as_ref(), initialize)? {
                return Ok(Reply {
                    session,
                    value: Some(value),
                });
            }
        }
    }
    if let Some(value) = body.finish().map_err(|_| BrokerFailure::Protocol)? {
        if let Some(value) = matching(value, id.as_ref(), initialize)? {
            return Ok(Reply {
                session,
                value: Some(value),
            });
        }
    }
    Err(BrokerFailure::Transport)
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
