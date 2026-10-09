# Original ordinary Responses gateway candidate

Source candidate, 2026-10-09. No production activation issuer, accepting runtime
profile, archive activation, provider call, account operation or network
configuration change is introduced. Local tests described below are authored,
not executed in this specialist checkout.

## Enforced boundary and actual owner

`NativeResponsesGate` retains the actual native loopback listener and one
unlogged random path credential. It supplies a one-time fixed configuration and
is consumed into `NativeGuardedLaunch` beside the original measured runtime,
wrapper, private immutable configuration and listener identity. A URL, matching
port, mutable CommandSpec or stored receipt cannot reconstruct that owner.
The existing `NativeOrdinarySend` retains it before stage5/scheduler/spawn. The
existing output loop pumps it through the original `ConversationTransmission`;
it is not a parallel admission path. Native Stop revokes the sockets before
process cleanup, and retains/polls its original cancelled resolver until reaped.
Neither HTTP completion nor Stop acknowledgment settles a writer.

The private, nonserializable activation must bind this gate, same process
allocation, exact launch/runtime, original native cancellation control, provider
account and credential commitment, immutable HTTP body commitment, model and
coordinator function names. Every effect uses the original spending admission
and rechecks current Core/project/connection/profile/signed policy and the
original one-way Stop signal. Activation claims the original transmission before
returning; duplicate activation or another listener cannot claim it again.

The transport accepts one bounded HTTP/1.1 request and rebuilds exactly
`POST https://chatgpt.com/backend-api/codex/responses`. Wrong path, credential,
account, input body, model, tool set, ambiguous length, duplicate JSON/header
keys, native provider tools, pipelining and unrecognized routing headers refuse
before DNS. Allowed metadata headers are discarded, never blindly forwarded.
Only the native fixed auth/account/JSON/SSE headers are reconstructed. DNS uses
the original measured fixed-host helper, exact challenge, complete terminal
result and approved public address set; one selected public peer/443 is used.
No ambient proxy, redirect, retry address, second accept or automatic reconnect
exists. Rustls uses the locked standard trust roots and exact chatgpt.com name,
no client authentication, resumption or early data. Peer address and original
admission are checked around each bounded socket operation.

Input is at most 1 MiB plus 16 KiB headers; response is at most 4 MiB plus 16 KiB
framing, with 16 KiB network slices and a 60-second original gate lifetime. The
whole response is buffered and framing validated after authenticated TLS close;
truncated/conflicting/chunk-extension/trailer/redirect replies never return a
partial successful response. This is a first-exchange candidate, not streaming
latency parity or a tool-loop continuation implementation. A second model
request requires its own actual admission boundary. A 16 MiB canonical buffer
allowance joins the existing pending owner's 64 MiB shared budget; this is not
an exact decoded-heap or process-memory accounting claim.

## Pinned upstream evidence

All Codex behavior below is pinned to 0.153.4 commit
`3d2ee51ca2d5db578f328aa75e20aa22c0197c9a`, not current documentation alone.

- [model-provider-info](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/model-provider-info/src/lib.rs),
  blob `3fb3e87a2aa9b034713687b20b7f11c38b182389`: custom provider supports an
  explicit base URL with OpenAI authentication; the ordinary ChatGPT default
  base is `https://chatgpt.com/backend-api/codex`. Built-in OpenAI table merging
  does not provide this custom override, so this is a separate template.
- [Responses endpoint](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/codex-api/src/endpoint/responses.rs),
  blob `69a8c686d142bc75548dd56c96cf33dcddda09a7`: ordinary Responses is POST
  `/responses`; Guardian paths are distinct and are not allowed here.
- [model client](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/core/src/client.rs),
  blob `9f03c939e09c87824aabb6108c051786908d6204`: HTTP/WebSocket selection,
  request compression and authentication recovery are additional behavior.
  The separate fixed template disables compression/WebSockets/request and
  stream retry settings, while the native gate independently prevents a second
  request. Those settings alone are not effective containment.

The original opaque TLS profile and legacy credential route remain unchanged.
The new factory alone selects the strict effective custom-config observation;
its composite launch digest binds the exact private fixed configuration as well
as the command. Reported subscription account metadata remains an observation,
not an exact bearer/organization proof or permission to spend.

## Remaining accepting prerequisites

There is deliberately no production `ResponsesActivation` constructor. The
following must be genuinely established by the retained original qualifier:

1. Actual loaded runtime/wrapper and helper provenance, immutable config/lazy
   branches, all native tool/descendant restrictions, same-process account and
   effective custom-config correlation, and every alternate OS route denied.
   V2 parser repairs/local controls are separate evidence and do not themselves
   qualify the provider. Reachable loopback aliases remain an explicit gate.
2. A genuine original-client authentication boundary. A secret local path plus
   loopback connectivity is not independent process identity; another local
   client must not be able to borrow it. Bearer/account commitments cannot be
   learned from the first unauthenticated request. No credential files or live
   enrollment were read/performed to invent these facts.
3. Pinned exact network-body derivation from approved input/context and native
   session, including provider-added fields. The request parser never learns
   that commitment from the incoming body. Model/tool names alone are not enough.
4. Real endpoint/TLS/header/complete-response compatibility and all failure
   controls, independently of protocol fixtures. Opaque TLS does not prove an
   HTTP path, account or charge. This terminating HTTP gateway is separate.
5. Existing exact project/template consent, finite account/project limits,
   signed runtime policy trust and explicit unknown-charge acknowledgment.
   No profile/template is automatically authorized by this candidate.

Claude exact organization/account initialization and an equivalent pinned
endpoint protocol remain unavailable; no fabricated cross-provider acceptance
is added. All archive writer/consumer/quiescence cutover gates remain separate.

## Source fixtures and registration

Seven framing/listener tests, two local TLS socket/bound tests, four joined
original Send/admission tests, two fixed recipe tests and one guarded config
fixture are authored. Joined admission uses the existing genuine encrypted
Store, original writer/run/Fresh, local process and single-use transmission;
qualification facts remain explicitly synthetic. No fixture contacts a provider
or DNS. Central registration adds the provider `responses_recipe` module and the
startup-tests `responses_tests` child. Root already locks rustls0.23.45 and
webpki-roots1.0.9; no dependency/version change is required.
