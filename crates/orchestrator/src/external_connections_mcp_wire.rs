//! Private SDK boundary. No rmcp object or error escapes the retained owner.
//! The default StreamableHttp worker is intentionally never constructed.
use super::{
    broker::{Action, BrokerFailure, SessionControl},
    protocol::{self, WireError},
};
use rmcp::{
    model::{
        CallToolRequest, CallToolRequestParams, ClientJsonRpcMessage, ClientNotification,
        ClientRequest, GetExtensions, ServerJsonRpcMessage,
    },
    transport::Transport,
    Peer, RoleClient,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    },
};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

#[derive(Clone)]
struct Extension(Arc<Token>);
struct Token {
    original: Uuid,
    session: Uuid,
    tool: String,
    arguments: Value,
    phase: AtomicU8,
    action: Arc<Action>,
}
// One Arc exists across SDK cloning; no clone can create another transition.
const ISSUED: u8 = 0;
const FREEZING: u8 = 1;
const QUEUED: u8 = 2;
const CLAIMED: u8 = 3;
struct Limited(Vec<u8>);
impl Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.0.len().saturating_add(bytes.len()) > protocol::JSON_BYTES {
            return Err(std::io::Error::other("native MCP output bound"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
pub(super) enum Kind {
    Initialize,
    Initialized,
    Catalog,
    Call(Arc<Action>),
}
pub(super) struct Frozen {
    pub(super) kind: Kind,
    pub(super) body: Vec<u8>,
    pub(super) id: Option<Value>,
    pub(super) digest: String,
    token: Option<Extension>,
    pub(super) ack: Option<oneshot::Sender<std::result::Result<(), WireError>>>,
}
impl Frozen {
    pub(super) fn claim_token(&self) -> std::result::Result<(), WireError> {
        if let Some(Extension(token)) = &self.token {
            if token.action.cancelled()
                || token.original != token.action.original
                || token
                    .phase
                    .compare_exchange(QUEUED, CLAIMED, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
            {
                return Err(WireError::Protocol);
            }
        }
        Ok(())
    }
    pub(super) fn acknowledge(&mut self, result: std::result::Result<(), WireError>) {
        if let Some(ack) = self.ack.take() {
            let _ = ack.send(result);
        }
    }
}
#[derive(Clone)]
struct CatalogExtension(Uuid);
pub(super) struct ClosedTransport {
    session: Uuid,
    lifecycle: Arc<AtomicU8>,
    control: SessionControl,
    send: mpsc::Sender<Frozen>,
    receive: mpsc::Receiver<ServerJsonRpcMessage>,
}
impl ClosedTransport {
    pub(super) fn new(
        session: Uuid,
        control: SessionControl,
    ) -> (
        Self,
        mpsc::Receiver<Frozen>,
        mpsc::Sender<ServerJsonRpcMessage>,
    ) {
        let (send, outgoing) = mpsc::channel(8);
        let (incoming, receive) = mpsc::channel(8);
        (
            Self {
                session,
                lifecycle: Arc::new(AtomicU8::new(0)),
                control,
                send,
                receive,
            },
            outgoing,
            incoming,
        )
    }
    fn freeze(&self, message: ClientJsonRpcMessage) -> std::result::Result<Frozen, WireError> {
        if self.control.cancelled() {
            return Err(WireError::Protocol);
        }
        let (kind, token, id) = match &message {
            ClientJsonRpcMessage::Request(r) => match &r.request {
                ClientRequest::InitializeRequest(_) => {
                    self.lifecycle
                        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                        .map_err(|_| WireError::Protocol)?;
                    (
                        Kind::Initialize,
                        None,
                        Some(serde_json::to_value(&r.id).map_err(|_| WireError::Protocol)?),
                    )
                }
                ClientRequest::ListToolsRequest(request) => {
                    if self.lifecycle.load(Ordering::Acquire) != 2
                        || request.params.as_ref().is_some_and(|p| p.cursor.is_some())
                        || request
                            .extensions()
                            .get::<CatalogExtension>()
                            .is_none_or(|v| v.0 != self.session)
                    {
                        return Err(WireError::Protocol);
                    }
                    self.lifecycle
                        .compare_exchange(2, 3, Ordering::AcqRel, Ordering::Acquire)
                        .map_err(|_| WireError::Protocol)?;
                    (
                        Kind::Catalog,
                        None,
                        Some(serde_json::to_value(&r.id).map_err(|_| WireError::Protocol)?),
                    )
                }
                ClientRequest::CallToolRequest(request) => {
                    let extension = request
                        .extensions()
                        .get::<Extension>()
                        .cloned()
                        .ok_or(WireError::Protocol)?;
                    let token = &extension.0;
                    if self.lifecycle.load(Ordering::Acquire) != 3
                        || token.session != self.session
                        || token.action.cancelled()
                        || request.params.name != token.tool
                        || request
                            .params
                            .arguments
                            .as_ref()
                            .map(|a| Value::Object(a.clone()))
                            .as_ref()
                            != Some(&token.arguments)
                        || request.params.input_responses.is_some()
                        || request.params.request_state.is_some()
                    {
                        return Err(WireError::Protocol);
                    }
                    token
                        .phase
                        .compare_exchange(ISSUED, FREEZING, Ordering::AcqRel, Ordering::Acquire)
                        .map_err(|_| WireError::Protocol)?;
                    (
                        Kind::Call(Arc::clone(&token.action)),
                        Some(extension),
                        Some(serde_json::to_value(&r.id).map_err(|_| WireError::Protocol)?),
                    )
                }
                _ => return Err(WireError::Protocol),
            },
            ClientJsonRpcMessage::Notification(r)
                if matches!(
                    r.notification,
                    ClientNotification::InitializedNotification(_)
                ) =>
            {
                self.lifecycle
                    .compare_exchange(1, 2, Ordering::AcqRel, Ordering::Acquire)
                    .map_err(|_| WireError::Protocol)?;
                (Kind::Initialized, None, None)
            }
            _ => return Err(WireError::Protocol),
        };
        let mut writer = Limited(Vec::new());
        serde_json::to_writer(&mut writer, &message).map_err(|_| WireError::Bound)?;
        let body = writer.0;
        let digest = format!("{:x}", Sha256::digest(&body));
        if let Some(Extension(token)) = &token {
            token
                .phase
                .compare_exchange(FREEZING, QUEUED, Ordering::AcqRel, Ordering::Acquire)
                .map_err(|_| WireError::Protocol)?;
        }
        Ok(Frozen {
            kind,
            body,
            id,
            digest,
            token,
            ack: None,
        })
    }
}
impl Transport<RoleClient> for ClosedTransport {
    type Error = WireError;
    fn send(
        &mut self,
        message: ClientJsonRpcMessage,
    ) -> impl std::future::Future<Output = std::result::Result<(), WireError>> + Send + 'static
    {
        let frozen = self.freeze(message);
        let sender = self.send.clone();
        async move {
            let mut frozen = frozen?;
            let (send, receive) = oneshot::channel();
            frozen.ack = Some(send);
            sender.try_send(frozen).map_err(|_| WireError::Bound)?;
            receive.await.map_err(|_| WireError::Protocol)?
        }
    }
    async fn receive(&mut self) -> Option<ServerJsonRpcMessage> {
        self.receive.recv().await
    }
    async fn close(&mut self) -> std::result::Result<(), WireError> {
        self.control.cancel();
        self.receive.close();
        Ok(())
    }
}
pub(super) async fn catalog(
    peer: &Peer<RoleClient>,
    session: Uuid,
) -> std::result::Result<(), BrokerFailure> {
    let mut request = rmcp::model::ListToolsRequest::default();
    request.extensions.insert(CatalogExtension(session));
    // Raw full declarations are captured by the HTTP driver before rmcp parses
    // this result. The SDK's normalized Tool model is not our catalog identity.
    match peer
        .send_request(ClientRequest::ListToolsRequest(request))
        .await
    {
        Ok(rmcp::model::ServerResult::ListToolsResult(_)) => Ok(()),
        _ => Err(BrokerFailure::Protocol),
    }
}
pub(super) async fn call(
    peer: &Peer<RoleClient>,
    session: Uuid,
    action: Arc<Action>,
    tool: String,
    arguments: Value,
) -> std::result::Result<(), BrokerFailure> {
    let params = CallToolRequestParams::new(tool.clone()).with_arguments(
        arguments
            .as_object()
            .cloned()
            .ok_or(BrokerFailure::Protocol)?,
    );
    let mut request = CallToolRequest::new(params);
    request.extensions.insert(Extension(Arc::new(Token {
        original: action.original,
        session,
        tool,
        arguments,
        phase: AtomicU8::new(ISSUED),
        action,
    })));
    // One request only. InputRequired/task responses are terminal unsupported
    // observations; they never trigger a second tool call or polling request.
    match peer
        .send_request(ClientRequest::CallToolRequest(request))
        .await
    {
        Ok(rmcp::model::ServerResult::CallToolResult(_)) => Ok(()),
        _ => Err(BrokerFailure::Protocol),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn real_sdk_peer_preserves_private_token_and_freezes_its_generated_id() {
        use rmcp::{
            model::{ClientCapabilities, ClientConfig, Implementation, ProtocolVersion},
            ServiceExt,
        };
        let _scope = tracing::subscriber::set_default(tracing::subscriber::NoSubscriber::default());
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            let session=Uuid::new_v4();let control=SessionControl::new();
            let(transport,mut outgoing,incoming)=ClosedTransport::new(session,control.clone());
            let action=Arc::new(Action::new());let original=action.original;
            let fixture=tokio::spawn(async move {
                let mut init=outgoing.recv().await.unwrap();let id=init.id.clone().unwrap();
                assert!(matches!(init.kind,Kind::Initialize));init.acknowledge(Ok(()));
                incoming.send(serde_json::from_value(json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"bounded-fixture","version":"1"}}})).unwrap()).await.unwrap();
                let mut ready=outgoing.recv().await.unwrap();assert!(matches!(ready.kind,Kind::Initialized));ready.acknowledge(Ok(()));
                let mut list=outgoing.recv().await.unwrap();let id=list.id.clone().unwrap();assert!(matches!(list.kind,Kind::Catalog));list.acknowledge(Ok(()));
                incoming.send(serde_json::from_value(json!({"jsonrpc":"2.0","id":id,"result":{"tools":[]}})).unwrap()).await.unwrap();
                let mut call=outgoing.recv().await.unwrap();let id=call.id.clone().unwrap();
                let body:Value=serde_json::from_slice(&call.body).unwrap();assert_eq!(body["id"],id);assert_eq!(body["params"]["arguments"],json!({"owner":"o","repo":"r"}));
                assert_eq!(call.digest,format!("{:x}",Sha256::digest(&call.body)));
                if let Kind::Call(action)=&call.kind {assert_eq!(action.original,original);}else{panic!("expected original call");}
                assert!(!String::from_utf8_lossy(&call.body).contains(&original.to_string()));
                call.claim_token().unwrap();assert!(call.claim_token().is_err());call.acknowledge(Ok(()));
                incoming.send(serde_json::from_value(json!({"jsonrpc":"2.0","id":id,"result":{"content":[]}})).unwrap()).await.unwrap();
                // Keep the receive side alive until the actual close path runs.
                control.cancelled_future().await;
            });
            let config=ClientConfig::new(ClientCapabilities::default(),Implementation::new("test","1")).with_protocol_version(ProtocolVersion::V_2025_11_25);
            let service=config.serve(transport).await.unwrap();catalog(service.peer(),session).await.unwrap();
            call(service.peer(),session,action,"issue_read".into(),json!({"owner":"o","repo":"r"})).await.unwrap();
            service.cancel().await.unwrap();fixture.await.unwrap();
        });
    }
    #[test]
    fn sdk_extension_cloning_never_reissues_or_changes_native_tool_bytes() {
        let session = Uuid::new_v4();
        let control = SessionControl::new();
        let (transport, _out, _in) = ClosedTransport::new(session, control);
        transport.lifecycle.store(3, Ordering::Release);
        let action = Arc::new(Action::new());
        let arguments = json!({"owner":"o","repo":"r"});
        let extension = Extension(Arc::new(Token {
            original: action.original,
            session,
            tool: "issue_read".into(),
            arguments: arguments.clone(),
            phase: AtomicU8::new(ISSUED),
            action,
        }));
        let mut request = CallToolRequest::new(
            CallToolRequestParams::new("issue_read")
                .with_arguments(arguments.as_object().unwrap().clone()),
        );
        request.extensions.insert(extension.clone());
        let message = ClientJsonRpcMessage::request(
            ClientRequest::CallToolRequest(request.clone()),
            rmcp::model::NumberOrString::Number(1),
        );
        let frozen = transport.freeze(message.clone()).unwrap();
        assert!(transport.freeze(message).is_err());
        frozen.claim_token().unwrap();
        assert!(frozen.claim_token().is_err());
        request.params.name = "write_anything".into();
        assert!(transport
            .freeze(ClientJsonRpcMessage::request(
                ClientRequest::CallToolRequest(request),
                rmcp::model::NumberOrString::Number(2)
            ))
            .is_err());
    }
}
