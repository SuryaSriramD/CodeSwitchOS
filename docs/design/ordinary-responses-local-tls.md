# Genuine local Responses TLS fixtures

This source candidate exercises the existing Responses transport against a
disposable loopback TLS server. It does not issue ResponsesActivation, enroll a
provider, contact DNS/provider endpoints, qualify an installed runtime, or enable
archive submission.

The production constructor still fixes standard public trust roots,
`chatgpt.com`, and the previously pinned public socket peer. The configuration
helper shares ring, safe TLS versions, HTTP/1.1 ALPN, disabled resumption/early
data/client authentication and bounded buffering. Only `cfg(test)` construction
can provide the included public rustls test CA and exact local socket pair. There
is no permissive certificate verifier or clock override.

The server uses the real rustls server engine and original accepted loopback
socket. Both directions deliberately fragment encrypted records under fixed
three-second fixture deadlines. No worker is detached. The authored cases are:

1. Valid chain/name, fragmented handshake/request/response and authenticated close.
2. Wrong name and unknown CA fail before any application request plaintext.
3. Complete HTTP bytes without TLS close_notify remain unsuccessful.
4. Authenticated TLS close does not hide a truncated HTTP body.
5. A replacement actual socket cannot adopt the original TLS connection.
6. The original retained Send control closes that exact established TLS socket;
   a foreign original control does not. The writer remains held and the gateway
   cannot rearm or retry.

The sixth case uses the existing genuine native Send/writer/run/process fixture
and its explicitly synthetic admission/qualification setup. Attaching a test TLS
socket only supplies an existing resource for negative cancellation; it is not
positive provider identity or a Responses activation issuer. No provider request
is sent. The gate stays in its original pre-accept phase until cancellation.

TLS EOF is a protocol observation: rustls can return zero after authenticated
close_notify before physical TCP EOF. The code does not infer process exit,
descendant settlement, or writer release from it. The full HTTP framing check is
still required before response delivery.

All six cases are authored; source review and central execution are separate
checks. No local native tests or compile jobs were run for this checkpoint. The central
harness must retain any failure and source snapshot. Remaining production gates
include the actual original local-peer SDK qualification, same-process account
and request commitments, loaded-image/configuration/descendant containment,
the full route matrix, and a genuine ResponsesActivation issuer.

Independent data specialist source review found no scoped trust/custody blocker.
The six new cases remain unexecuted at source handoff.
