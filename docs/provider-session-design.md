# Native session protocol adapters

Implemented in `crates/providers/src/session/`, with adversarial fixtures in
`crates/providers/tests/sessions.rs`. These are pure protocol state machines.
They construct bounded JSONL frames and correlate received provider messages;
they never spawn a runtime, write a pipe, log in, or authorize inference.

## Dispatcher contract

1. Build a `SessionProfile` from the exact runtime, effective configuration
   digest, selected model, and managed working directory. Its digest includes
   every protocol setting. This is configuration identity, not qualification.
2. Complete Codex's handshake and explicitly start or resume one selected session.
   Claude receives a selected session UUID in fixed CLI arguments. Opening a
   transport does not authorize a model turn.
3. The core prepares a fresh action and supplies its immutable `TurnBinding`.
   `TurnIntent` binds that action to the exact UTF-8 input and profile. The intent
   is neither deserializable nor cloneable, but it is still only proposal data.
4. `start_turn` constructs `OutboundFrame`. Its private fields preserve operation,
   binding, input digest, profile digest, and exact wire bytes. Only native turn
   builders can populate turn metadata. A caller cannot relabel a handshake or
   approval response as a turn.
5. The durable dispatcher verifies this frame against current admission and
   consumes its core permit before sending the exact bytes. It separately records
   transport inclusion and provider observations. It must not resend a partially
   written or uncertain frame.
6. Feed bounded, decoded JSONL frames from the private runner into `receive`.
   Persist normalized output after core redaction. A parser fault, unsupported
   server request, changed identity, transport failure or authority revocation
   requires runner stop and reconciliation. The state machine cannot do that I/O.
7. A completed native turn leaves its session idle. Every later turn needs a new
   core action, admission and permit. No follow-up is automatically generated.

Request, action, dispatch, message and native turn IDs cannot be reused inside a
session. The first core instance/generation remains fixed for that connection.
The durable core additionally prevents reuse across process restarts. The state
machine is intentionally not a substitute for the execution ledger.

## Codex 0.153.4

The default protocol follows the locally generated stable App Server schema. Handshake
responses, selected session IDs, effective model/provider, initial read-only
policy and approval routing are checked before the session becomes ready. Each
turn explicitly restores its policy. Writable protocol requests exclude `/tmp`
and inherited `TMPDIR` writable allowances and disable network access.

The adapter handles either order between `turn/started` and the matching
`turn/start` response. A delayed start response after completion remains attached
to the original action. Only a successful correlated start response emits
`ProviderAccepted`; creating/writing a frame does not. Interrupt acknowledgment
records a request outcome and does not prove process quiescence or clean files.

Command and file approvals carry exact request and originating item digests,
session/turn/action IDs, callback identity and proposed file diffs. Replies can
accept once, decline or cancel. Preparing a reply retains request validity and
does not itself apply cancellation. The reply can be prepared and locally claimed
once; the opaque claim retains its exact sealed frame. Validate before each write
and consume the claim only after correlated full-write observations. The protocol
claim is not a durable user decision or core execution permit. Item completion,
turn completion, cancellation or fencing revokes unsent replies. Delayed `serverRequest/resolved` messages
retain the original action binding. Session-wide approvals and policy amendments
are not emitted. Network, terminal-input, additional permission and unknown
request forms cannot receive an acceptance through this implementation.

The [official App Server documentation](https://learn.chatgpt.com/docs/app-server)
describes the lifecycle, JSONL transport, scoped approval callbacks and native
resume. Its current examples differ from the installed schema: this adapter uses
`untrusted` approval policy, not `unlessTrusted`. Installed 0.153.4 has no
restricted read-roots fields in `SandboxPolicy`. Consequently neither read-only
nor workspace-write protocol settings prove confidentiality outside the working
directory. Actual filesystem, credentials, child, network, budget and account
boundaries require independent profile qualification.

### Opt-in named permission profiles

`SessionProfile::with_codex_named_permissions_v01534` adds an explicit versioned
variant, with separate validated profile references for session open/resume and
the model turn. The effective-configuration digest and both references enter the
profile digest. Without this opt-in, legacy serialization and digests stay unchanged.

This variant negotiates the experimental API. Session open/resume sends
`permissions` without `sandbox`; turn start sends `permissions` without
`sandboxPolicy`. It checks the reported `activePermissionProfile` ID and expected
parent, along with cwd, model/provider and approval routing. Observed settings or
legacy sandbox-projection drift fences the session. The compatibility projection
does not establish the resolved permission boundary.

Ten pure protocol tests cover the variant, digest isolation, wire-field exclusion,
open/resume provenance, settings changes and turn correlation. The existing 26
session tests retain the default behavior. This is adapter support, not a qualified
runtime profile or production enrollment.

The open profile applies to the session RPC; it cannot constrain the App Server
process before that request. The pinned turn response has no permission-profile
echo, so acceptance is not enforcement evidence. Matching profile names cannot
prove unchanged resolved configuration. Actual launch/configuration, filesystem,
tool/child/network, credential/billing and cancellation boundaries remain A1 work.
Qualify real settings-notification ordering around open-to-turn transitions: the
adapter intentionally fences a late mismatched startup-profile observation.

## Claude Code 2.1.232

The [CLI reference](https://code.claude.com/docs/en/cli-reference) and
[programmatic execution guide](https://code.claude.com/docs/en/headless) establish
structured input/output and partial events. The
[official SDK message reference](https://code.claude.com/docs/en/agent-sdk/typescript)
describes user messages and UUID-bearing replay messages. Installed `--help`
confirmed the selected flags; SDK documentation is not evidence that the local
CLI's complete control protocol has been qualified.

The adapter builds user input with an explicit client UUID and session ID.
`InputEchoed` requires an exact replay UUID, session and input digest. It means
observable receipt, not understanding; it does not manufacture native turn IDs
or a separate provider-accepted event. Root prompts injected outside the admitted
input are rejected. Native child parent IDs remain in normalized evidence with
partial coverage. Results are provider reports, not validation evidence.

The initial CLI profile uses safe mode, selected read tools, `dontAsk`, explicit
empty MCP configuration and no fallback model. It never selects `--bare`, whose
installed help specifies API-only authentication. It does not establish a native
read boundary. Writable Claude profiles and stdio approval/interrupt control are
currently unavailable. An unexpected control request fences the adapter and
requires bound-runner stop; no speculative approval response is generated.

## Bounds and evidence

- Maximum user input: 128 KiB; provider frame: 1 MiB.
- Per session: 128 turns and 1,024 client/server request identities.
- Per Codex turn: 64 pending approvals and 256 observed item identities; retained
  approval items are individually capped at 128 KiB.
- Claude retains at most 8,192 event UUID/digest pairs, never their raw payloads.
- A protocol error fences the instance. Unknown payloads are not copied into
  normalized events. Raw approved-operation details remain untrusted input.

The tests cover handshake ordering, exact settings, repeated IDs, changed native
identity, late responses/resolutions, approval tampering, file diffs, unsupported
permissions, interruption, Claude replay mismatches, unsolicited prompts and
resource limits. They contain synthetic provider messages and perform no model
inference. Schema/help evidence is recorded in
[`verification/provider-session-protocol-20260916.json`](verification/provider-session-protocol-20260916.json).

The bounded `NativeTransport` pump now carries the sealed reply through guarded
writes and correlated receipts, including receipts after native resolution. Its
approval observations cannot advance startup context Included. The managed
worker bridge still stops on approval requests; see the
[partial approval implementation](approval-response-design.md).

Remaining production work includes full effective configuration qualification,
durable approval decisions/outbox and UI/admission, bounded waiting, resumability and
crash reconciliation against real native sessions, Claude permission control,
and all six topology gates. No live execution capability is enabled by these
protocol fixtures.
