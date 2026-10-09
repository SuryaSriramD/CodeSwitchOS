# Ordinary endpoint route assessment

Source assessment, 2026-10-09. No accepting profile, activation issuer, provider
request, credential read, runtime modification or host configuration change.
This records why the current endpoint candidate remains refused and what an
implementation must actually resolve.

## Observed containment failure

Root native attempt62 retained the actual V2 failure: the restricted process
could connect to the machine's assigned nonloopback IPv4 address on the allowed
port in both initial and self-exec epochs. The exact loopback positive control
and the other route denials do not cancel that failure. V1/V2 assertions,
deadlines and evidence remain unchanged. The V3 wildcard-listener draft is
unqualified: desktop socket creation followed by CLOEXEC has an alias window,
and a helper dying can release its port while the provider remains capable.
Stop/recovery metadata does not supply physical containment.

The separate disposable fileport probe tests whether a parent-held kernel right
preserves the original port after helper kill/reap. It deliberately also shows
that the right can be converted into a usable socket descriptor. It therefore
does not provide an inert provider-inherited lifetime token or resolve parent-
only and simultaneous parent/helper death. See
[probe scope](ordinary-endpoint-fileport-probe.md).

## Pinned Codex transport evidence

The following findings inspect the exact 0.153.4 source commit
`3d2ee51ca2d5db578f328aa75e20aa22c0197c9a`. They are source facts about the selected
path, not proof of the installed binary's loaded-image identity.

- [Provider configuration](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/model-provider-info/src/lib.rs),
  blob `3fb3e87a2aa9b034713687b20b7f11c38b182389`, exposes a base URL, headers,
  authentication and retry settings. Its actual provider structure has no Unix
  socket or custom connector field.
- [Model client](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/core/src/client.rs),
  blob `9f03c939e09c87824aabb6108c051786908d6204`, constructs the Responses
  transport through `create_client_for_route` and `ReqwestTransport`.
  [HTTP builder](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/http-client/src/client_builder.rs),
  blob `9f374293a1025c875bf0cc24be48c7201993c50c`, supplies no Unix connector
  selection in that path. A lower-level library capability alone is not an
  exposed runtime configuration.
- [Transport](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/http-client/src/transport.rs),
  blob `337b1e86759e230cc32823e50a98292a78c1b9d3`, builds ordinary requests on
  the selected HTTP client. Merely changing a URL scheme does not install a
  Unix connector.
- [App Server transport](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/app-server-transport/src/transport/mod.rs),
  blob `c8b0e57e44e242b56da20c44a42ce2bcc956cf73`, supports a Unix control
  channel. This carries App Server JSON-RPC; it does not relocate the process's
  outbound Responses client to Unix transport.
- [Network proxy](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/network-proxy/src/http_proxy.rs),
  blob `8d9670a41d6b5f2726f92db3c83075e9cd9efa34`, recognizes an explicit Unix
  upstream header. Its input listener remains TCP. The
  [upstream connector](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/network-proxy/src/upstream.rs),
  blob `f523327427cce06df99c1ac933709f89bc322f71`, therefore does not remove
  the unsafe TCP permission between this provider and a local proxy.

These actual construction paths establish no selectable Unix-domain Responses
route for the pinned runtime. This conclusion does not assert that every
repository component or future runtime lacks Unix support.

An HTTPS local URL also does not establish an exclusive original trust pin.
[Custom CA handling](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/http-client/src/custom_ca.rs),
blob `5a2e51c32068921eea2a07ceed5e0a35245280e1`, adds custom roots; it does not
replace the root set with a per-original leaf/SPKI pin. The inspected legacy
client construction retains custom-CA fallback to system roots. No new accepting
claim can be derived from a CA environment variable.

## Existing product boundary and next decision

[PRODUCT_TRACKER](../../PRODUCT_TRACKER.md) D09 and PR-064–066 preserve official
runtime-owned sign-in and no credential brokerage. FUTURE-07 / PR-067 puts
API/cloud modes behind a separate scope decision and forbids using them as a
subscription failure fallback. A direct coordinator Responses client supplied
with copied consumer credentials or a new API key is not an available
replacement within the current scope. Denying CLI networking while supplying no
supported request transport would only disable execution.

[IMPLEMENTATION_PLAN](../../IMPLEMENTATION_PLAN.md) A1.2 permits investigating
stronger isolation when a required native boundary cannot qualify. The next
complete candidate must therefore establish either an actually supported
official-runtime local transport/exclusive pin, or a separately designed
isolation boundary that makes provider access impossible when its endpoint
owner dies. Such a design still needs official account provenance, exact
approved request/charge admission, descendants/startup controls and original
lifetime custody; moving a TCP socket to another ordinary process alone is
insufficient. No isolation implementation or new billing mode is selected here.

The existing original request, Fresh owner, durable startup, shared transmission,
Stop, body gate and actual peer observations remain useful foundations. None is
promoted to accepting authority by this assessment. Claude's exact account and
endpoint proof remains a separate unresolved provider gate.
