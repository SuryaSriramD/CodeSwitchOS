# Native provider feasibility

Last inspected: 2026-09-15. This records implemented provider primitives and
fixture verification. Native model execution and beta qualification remain
unavailable.

## Observed installation and protocol

| Provider | Locally observed | App connector | Current execution state |
| --- | --- | --- | --- |
| Claude Code | `2.1.232 (Claude Code)`; `auth status --json`, stream JSON and explicit resume options in help | Explicit status-only CLI; event adapter fixtures | Unavailable pending live authentication, billing, containment and lifecycle qualification |
| Codex | `codex-cli 0.153.4`; stdio and schema generation in `app-server --help` | Explicit status-only App Server stdio; event adapter fixtures | Unavailable pending live authentication, billing, containment and lifecycle qualification |

The local Codex schema was generated with the official CLI's
`app-server generate-json-schema --out /tmp/codeswitchos-provider-schema`.
The source advertises the App Server tooling as experimental. JSON notifications
and server request names were checked against this generated schema. Fixtures in
the provider crate are **synthetic reduced examples**, not recorded live sessions
and not exhaustive schema validation.

Initial inspection used installed version/help/schema generation commands and the Claude status handler for field names and semantics. On 16 September, explicit native-app status checks observed Claude signed out and Codex signed in through ChatGPT. The app saved a Codex metadata binding, reopened it, disconnected it, and confirmed official Codex authentication remained intact. No inference, provider login/logout, credential-file access or native-history import was performed.
Runtime discovery executes only `--version`; executable installation does not
establish connection or subscription status.

## Explicit account-status observation

The public blocking API is
`observe_connection(ProviderKind) -> Result<ConnectionObservation, ConnectionError>`.
The desktop must call it on a blocking worker only after an explicit user status
action. It is separate from automatic version discovery. The public API accepts
only the provider enum; command paths, arguments and RPC methods are private.

The fixed operations are:

| Provider | Outbound status operation | Completion requirement |
| --- | --- | --- |
| Claude | `auth status --json` | Bounded JSON plus documented exit/status pair: exit 0 with `loggedIn: true`, or exit 1 with `loggedIn: false` |
| Codex | `app-server --stdio -c analytics.enabled=false`; `initialize` request, `initialized` notification, then `account/read` with `refreshToken: false` | Correlated responses, stdin closure, successful process cleanup and valid complete output through EOF |

No login, logout, token refresh, account mutation, thread creation, turn creation,
history read or model request is sent. Credentials stay with the native provider.
The observer passes an explicit native-auth/provider environment allowlist and
uses `/` as its working directory. Selected-repository settings are not loaded
from its working directory; effective environment and configuration precedence
still require qualification. Status-only startup was exercised in the native app; model-session startup remains unqualified.

Returned observations contain installation/version, authentication state,
authentication mode, optional account fingerprint and masked label, UTC observation
time and fixed diagnostic text. Every result keeps `billingSource: unknown`,
`credentialPrecedenceVerified: false` and `executionEligible: false`.

- Claude subscription state requires a reported first-party `claude.ai` session
  with a recognized subscription type. API-key sources, forced console login,
  helpers, mixed credentials or third-party configuration cannot establish this
  subscription connection. The installed handler can report `loggedIn: true`
  from configuration alone, so API/cloud credential validity stays unknown.
- Codex ChatGPT identity is accepted only when the active provider also reports
  `requiresOpenaiAuth: true`. A cached ChatGPT identity with that flag false
  cannot establish the active connection. API-key and Bedrock reports remain
  ineligible; contradictory `account/updated` notifications invalidate a ChatGPT
  observation. A ChatGPT authentication mode does not prove a paid plan, remaining
  allowance or effective billing.
- Fingerprints are SHA-256 over a domain separator, provider and valid reported
  email, plus Claude organization ID when available. Labels are masked, such as
  `f***@e***`. Missing/invalid identity stays absent; generic labels and
  organization IDs alone never produce a fingerprint. The current Codex status
  schema lacks a stable account/workspace ID, so its email-derived fingerprint
  cannot distinguish workspaces belonging to the same email.
- Raw status JSON, stderr, email and token values are transient and are not
  returned, logged or persisted by this crate. Diagnostics are fixed enum values.
  Only the recognized numeric official version format is returned; unsupported
  version output fails closed. This is data minimization, not a claim of secure
  memory erasure or an anonymous identity hash.

The private serial JSON-RPC transport limits combined stdout/stderr to 128 KiB,
messages to 128, and status time to eight seconds after the four-second version
probe, plus bounded process cleanup. It rejects malformed frames, truncated EOF,
wrong/duplicate/late response IDs and result/error conflicts. It validates every
frame in a received batch and final output before emitting success. Notifications
are bounded and cannot supply identity evidence. Every server request, including
approval, token refresh and unknown tool requests, receives a fixed refusal while
stdin is open; requests during shutdown fail the observation. No arbitrary RPC
surface is exported to UI code.

These are provider-reported status observations, not a provider credential or
billing audit. The durable application service owns user authority, freshness,
binding revisions, masked persistence and consent to connect. Connecting an
account does not admit an inference turn.

## Implemented primitives

- `discover_runtimes` / `probe_runtime`: absolute-PATH executable discovery,
  bounded four-second version probe, separate installation/connection/capability
  labels. Every discovered native runtime remains execution-disabled.
- `observe_connection`: explicit, fixed official status transports and
  conservative identity parsing as described above. Verified with fake processes;
  installed account status remains untested.
- `NativeAdapter`, `ClaudeAdapter`, `CodexAdapter`: bounded JSON parsing,
  selected session/turn/text/tool/approval/completion normalization, unknown event
  names, and partial-coverage provenance. No unchecked raw payload retention.
- `JsonLineDecoder`: incremental newline framing before JSON parsing, bounded
  even for unterminated output, with explicit truncated-EOF failure.
- `codex_initialize` / `codex_initialized`: handshake frame construction used by
  the private status transport. No thread, inference or history operation is
  dispatched.
- `admit_inference`: exact account/provider/configuration binding checks,
  qualified-profile and credential-precedence requirements, subscription-only
  connector policy, unknown-charge blocking for unattended work, fresh
  account/revision/turn-bound acknowledgment for directed unknown-charge work,
  and no automatic API billing fallback.
- `NativeRunner`: explicit environment, absolute command and working directory,
  fresh Unix process group, nonblocking capped stdout/stderr, deadline/stop,
  and cooperating-descendant cleanup on stop, leader exit, and Rust `Drop`.
  Exit peeking uses `waitid(WNOWAIT)` so cleanup precedes leader reaping;
  post-exit capture drains to EOF or explicitly reports incomplete capture.
  Piped stdin and incremental capture are crate-private for the status transport;
  writes and output remain bounded.

The admission helper is a **pure decision**. The durable core must atomically
reserve budgets, consume any acknowledgment, bind scope, and persist dispatch
before executing. Provider-reported usage and local reservations do not reserve
provider quota or account for outside-client spending. A login label does not
establish effective credential precedence or a currency cap.

Normalized text is still untrusted and can contain secrets. The core must apply
redaction before persistence. Provider success is observed completion, never
validation. Native message/item/request/parent identifiers are retained where
available; core ingestion owns deduplication, ordering, and durable event IDs.

## Security boundaries still unqualified

**A process group is not a sandbox.** A process that calls `setsid` can escape
group cleanup, and `Drop` does not run if the coordinator is forcibly killed.
There is no proved parent-death watchdog, filesystem/network containment,
credential isolation, native-child admission or complete cancellation here.
The runner is an internal primitive and must not become arbitrary-command UI
IPC. Current provider integrations use fixed version probes and explicit
status-only operations. Native model turns remain unavailable.

The installed Claude help states that `--bare` skips OAuth/Keychain and requires
API authentication (or third-party provider credentials). **Do not use `--bare`
for the subscription connector.** `--safe-mode` advertises retained auth while
disabling customizations, but does not itself prove a restricted supervisor.
Both effective settings and all enabled tool surfaces require qualification.

Do not use permission bypass flags. Do not interpret a tool allowlist, native
worktree, or provider session as a physical isolation guarantee. Optional child
transcript forwarding is version-sensitive and is not enabled by these adapters.

## Next qualification work

1. Extend the observed status/binding path to provider-owned login and replacement/revocation through explicit
   status actions, including signed-out, missing identity, multiple-workspace,
   API/cloud and conflicting configuration cases. Confirm clean App Server exit
   and provider startup behavior. Test credential override precedence separately;
   status labels alone do not prove it.
2. Prove restricted supervisor tools and every enabled tool's filesystem,
   network, approval and cancellation boundary. Verify original/sibling roots,
   aliases, hook/MCP surfaces, caches, ports and detached children.
3. Integrate the implemented private runner/client with native streams and durable reconciliation; qualify escaped descendants, watchdog death and workspace generations on macOS.
4. Extend the private status transport into qualified native sessions only after
   admission and containment gates. Add real approval responses, cancellation,
   native resume and redacted durable event ingestion. Existing model-event
   adapters normalize fixtures only; the status transport refuses all server
   requests and cannot execute a turn.
5. Execute explicitly admitted subscription test turns for both supervisors
   against Claude+Codex, Claude+Claude and Codex+Codex worker pairs. All **six**
   configurations need separate evidence, including three sessions on one account.
6. Qualify read-only native children separately; leave writable delegation
   unavailable until writer fencing and per-child admission are enforceable.
7. Review provider integration/support terms before distribution and bind every
   qualified capability to exact runtime/configuration and test evidence.

## Verification commands

Verified on the development Mac: **36 provider tests passed**, Clippy completed
with warnings denied, and formatting passed. Earlier version-only discovery
detected both runtimes with `connectionStatus: notChecked` and
`nativeExecutionEnabled: false`. The build target was placed on the internal
volume to avoid external-volume build issues. The later native status/binding/reopen/disconnect checks are recorded in [implementation status](../Progress.md#current-completion-baseline); they do not qualify execution or billing.

```sh
CARGO_TARGET_DIR=/tmp/codeswitchos-target node scripts/native.mjs cargo test -p codeswitch-providers
CARGO_TARGET_DIR=/tmp/codeswitchos-target node scripts/native.mjs cargo clippy -p codeswitch-providers --all-targets -- -D warnings
CARGO_TARGET_DIR=/tmp/codeswitchos-target node scripts/native.mjs cargo fmt -p codeswitch-providers -- --check
```

Unit tests cover bounded output/timeouts, normal/nonzero exit, explicit stop,
cooperating descendants, drop cleanup, parser bounds and malformed data,
native parent/request identity, unknown statuses, partial coverage, non-retention
of unknown credential payloads, strict spending decisions and all six topology
identities. Fake-process status tests assert exact outbound methods and arguments,
server-request refusals, signed-out exit codes, malformed/duplicate/late replies,
truncated final output, timeouts, output floods, shutdown failures, mixed/cloud
reports, active-provider consistency and safe diagnostics. They do not prove live
provider behavior or hostile containment.

## Official references

- [Codex App Server](https://learn.chatgpt.com/docs/app-server): initialize then
  initialized handshake, `account/read`, active-provider authentication semantics,
  account updates, threads/turns/items, approvals, interrupt and resume.
- [Claude Code CLI reference](https://code.claude.com/docs/en/cli-reference):
  `auth status`, JSON output and signed-in/signed-out exit codes.
- [Claude Code programmatic execution](https://code.claude.com/docs/en/headless):
  stream JSON, completion events, partial messages and version-sensitive native
  subagent message forwarding.
- [Codex sandboxing](https://learn.chatgpt.com/docs/sandboxing) and
  [Claude Code sandboxing](https://code.claude.com/docs/en/sandboxing): native
  execution controls that still require application-specific qualification.
