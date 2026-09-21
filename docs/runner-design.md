# Private action watchdog

Implemented and fixture-verified on macOS, 2026-09-16. This package adds an
independent helper process for coordinator-loss cleanup. It does not enable
native Claude/Codex execution or qualify an OS sandbox.

## Ownership and control

`codeswitch-runner` is a library and helper binary. The trusted coordinator starts
one helper per durably admitted action, supplying inherited stdin/stdout pipes.
The helper accepts no command-line launch arguments, opens no listening socket,
and rejects non-pipe standard input/output. It never opens a public IPC endpoint.
This is an internal core protocol; no desktop renderer or provider tool can call
it through the application's current IPC.

```mermaid
sequenceDiagram
    participant C as Trusted coordinator
    participant H as Action watchdog
    participant P as Owned process group
    C->>H: Start with exact binding, command and bounds
    H->>P: Spawn through NativeRunner
    H->>C: Started with binding and process ID
    loop While core and action remain live
        C->>H: Heartbeat with same binding and increasing sequence
    end
    Note over H: EOF, heartbeat expiry, Stop, protocol error or lost result pipe
    H->>P: Stop group and reap leader
    H-->>C: Bounded terminal observation, when channel survives
```

The first `Start` or `StartAnchored` frame fixes protocol version, execution binding, explicit
command/environment, and policy for the helper's entire life. A second start,
changed binding, duplicate/out-of-order sequence, unknown command, invalid frame
or truncated stream stops the helper's admission and cancels its action. It
cannot accept a replacement action after failure, cancellation or completion.

`RunnerBinding` includes core instance/generation, run/action/dispatch/runner IDs,
an explicit `ProjectWriter { generation }` or `Supervisor { generation }` scope,
and the digest of the coordinator's exact authority/context/
configuration binding. The helper echoes and compares these values; it cannot
authenticate the digest or infer a durable execution permit from it. The core
must commit its dispatch and validate the relevant worker/supervisor authority
and account/budget/policy bindings before sending `Start`. Delivery of `Started` is an observation that a
process was spawned, not a durable receipt or proof of authorized effects.

Protocol version **3** requires the next contiguous control sequence for every
`Heartbeat`, `Stop`, `Input`, and `CloseInput`. Duplicate, skipped and older
sequences are rejected. Every frame carries the exact immutable binding. Only validated heartbeats refresh liveness. The configured runtime
limit does not move when a heartbeat arrives. EOF before admission prevents
spawning. A lost coordinator may leave an extra inherited writer elsewhere;
heartbeat expiry still ends the action when no valid new heartbeat arrives.

## Trusted parent client

The Rust-only `RunnerClient` owns the parent endpoints. Its API is:

```rust,ignore
let mut client = RunnerClient::launch(trusted_helper_path, launch)?;
match client.poll(Duration::from_millis(100))? {
    ClientPoll::Pending => {},
    ClientPoll::Started { process_id } => { /* correlate spawn evidence */ },
    ClientPoll::Output { sequence, stream, bytes } => { /* decode bounded provider events */ },
    ClientPoll::InputWritten { sequence, control_sequence, byte_count } => { /* pipe write only */ },
    ClientPoll::InputClosed { sequence, control_sequence } => { /* ordered pipe EOF */ },
    ClientPoll::Terminal(observation) => { /* persist bounded observation */ },
}
client.cancel()?; // Request stop; keep polling for its observation.
```

`binding()` returns the exact immutable launch binding and `launch_spec()` exposes
the actual immutable command/environment/policy supplied to the helper. `Terminal` owns a boxed
`TerminalObservation` and is delivered once. Subsequent polling returns `Closed`.
No renderer-supplied endpoint, credentials, parent environment or launch arguments
are passed to the helper. The supplied absolute helper path must already be trusted
by the caller; this package does not authenticate its signature or create authority.

The caller chooses a poll duration from zero to one second. A call services its
own heartbeat schedule (one third of the configured heartbeat timeout), so a
one-second poll works even with a 100-ms heartbeat timeout. Between calls the core
must return before the configured heartbeat timeout and while its durable authority
remains valid. There is no independent thread that keeps an abandoned action alive.
If the polling gap expires, the parent closes control instead of refreshing the old
action; the helper also independently enforces its own heartbeat deadline.

The client bounds control writes, result reads and frame memory, handles partial
I/O, and validates the complete binding, nonzero process ID, Started/Terminal
ordering, capture limits and effect/cleanup consistency. A spawn failure may produce
one correlated terminal without a Started frame, retaining unknown effects.
Duplicate, mismatched, malformed, oversized or truncated frames fail closed. Any
bytes after a terminal, including a delayed partial frame, fail closed. Terminal is
withheld until valid EOF and a successful helper exit; missing EOF or a live helper
expires instead of becoming completion. These checks do not authenticate a dishonest
helper or prove anything about provider completion or workspace contents.

Protocol, input-write and unrecoverable channel failures close both endpoints.
A broken control pipe while sending only Stop or Heartbeat can mean that the
helper has exited while valid results remain unread. The client then closes
control, forbids further input and drains results under the existing two-second
finish deadline. It still requires a valid terminal, EOF and successful helper
exit; Input/CloseInput write failures cannot use this path. `cancel()` requests
a bound Stop, retains concurrently observed results, and requires subsequent
polling; its return is not proof that a process stopped. Drop closes endpoints and
gives the helper one second for its own cleanup. If necessary it kills the owned
helper and polls reaping for another 250 ms, with no unbounded `wait()` call. That
fallback can bypass watchdog cleanup and emits no descendant or workspace proof.
An uninterruptible helper can remain unresolved after the bounded reap deadline.

Error values are fixed categories without raw helper stderr, command, environment,
or filesystem paths. Terminal output remains transient untrusted bytes and must be
redacted by the core before storage or display.

## Duplex provider transport

`RunnerPolicy.io_mode` explicitly chooses `TerminalCapture` (null child stdin,
terminal bytes only) or `Duplex` (a separate piped child stdin and incremental
stdout/stderr). Older protocol versions are rejected. A supervisor scope supplies
correlation without implying a project writer or a restricted tool profile.

After `Started`, `write_input(&[u8])` sends one nonempty chunk of at most 16 KiB
and returns its control sequence. This return proves only the private helper
frame was written. `InputWritten` subsequently observes all of that chunk reaching
the child's OS pipe. A partial child write followed by failure does not produce
that receipt. Neither observation proves provider acceptance or model acknowledgment.
`close_input()` queues EOF after every preceding chunk; `InputClosed` observes the
actual ordered pipe close. The client cannot send further input after this request.
Transport failures after a partial frame close the whole session; no sent frame is
automatically retried. A local `InputBackpressure` refusal sends no bytes and may be
retried after polling existing receipts.

`Output`, `InputWritten`, and `InputClosed` share one contiguous result sequence,
starting at 1. Chunk boundaries are arbitrary byte boundaries, including inside
UTF-8 and JSON; provider adapters must use their own bounded framing. Stdout and
stderr stay distinct, with the order in which the helper read them. This is not a
claim about the exact relative timing of independent OS pipes. Receipt correlation
rejects invented inputs, changed counts, gaps, replays, and unsolicited EOF.

The helper uses bounded nonblocking child writes and output drains. Heartbeats and
Stop are processed before each bounded I/O cycle. Input bytes never refresh the
heartbeat. An input that remains pending for one second stops with
`inputBackpressure`; a broken child stdin stops with `inputClosed`. Full or stalled
result queues stop execution, without silently discarding required protocol events
and then claiming successful delivery. If terminal reporting survives, missing
stream bytes are labeled incomplete. If the result pipe cannot flush, helper exit
fails and the client reports transport failure; the durable action stays uncertain.

Live result backpressure retains its 200-ms limit. After the cleanup attempt has
returned, the helper has a separate one-second window to flush its final result.
A 64-KiB capture becomes roughly 88 KiB after base64 encoding and can require
several pipe reads while the core validates durable state. This final loop accepts
no controls and performs no new native action. Runtime, heartbeat, cleanup and
input deadlines stay unchanged; incomplete delivery still fails. A returned
cleanup attempt, or a delivered terminal, does not establish descendant quiescence.

`TerminalObservation.stream` independently records the last result sequence,
stdout/stderr byte totals, actual child-pipe input byte count (which may include an
unreceipted partial input), ordered EOF observation, and output completeness. A
normal exit with incomplete output uses `outputIncomplete`. A complete live stream
can exceed the 64 KiB terminal capture: terminal capture still counts its discarded
bytes. The client verifies complete streams against byte totals and the exact
bounded capture prefix, and delivers all queued stream events before Terminal.
The protocol does not qualify provider schemas, approval policy or containment.

## Descriptor-anchored working directory

`RunnerClient::launch_anchored(helper, launch, directory_fd)` borrows an already
held directory descriptor. It duplicates that descriptor and checks its device,
inode and creation time against the requested directory. It sends a private
`StartAnchored` frame with the observed identity and the inherited descriptor
number. No JSON field can cause the helper to open a replacement directory.

The parent's descriptor stays close-on-exec. Only the helper child clears that
flag on its duplicate, using a `pre_exec` callback; the parent never changes its
working directory or descriptor flags. The helper independently checks the
inherited descriptor and path identity, restores close-on-exec, and holds the
directory through the action. The actual provider child uses `fchdir` on a held
duplicate before exec, instead of resolving `working_directory` again. That
duplicate closes on exec, so the provider receives its cwd without the helper's
open directory handle.

Replacing the path before helper validation prevents spawn. Replacing it after
validation cannot redirect the provider cwd to the replacement object. The core
must still detect that drift, retain its borrowed managed-volume handle and
validate enrollment, mount, repository, assignment and writer generations.
Anchoring cwd does not confine absolute paths, network access or descendants.
`directory_identity()` returns launch evidence, not a mounted-volume or permission
capability. The original path-based launch remains a primitive for probes and
fixtures; the managed worker bridge requires the anchored variant.

The native protocol adapter attaches before the first client poll/control call.
`is_fresh_transport()` lets it reject a client whose earlier observations may
already have been consumed.

## Bounds and shutdown

| Surface | Enforced bound |
| --- | --- |
| Initial start | Must arrive within five seconds |
| One control frame | 64 KiB of JSON, plus newline |
| One control poll | At most 64 KiB read and 64 decoded messages |
| Heartbeat timeout | 100–10,000 ms, immutable per helper |
| Action runtime | 1–3,600,000 ms, immutable per helper |
| Graceful stop | 0–250 ms before group kill |
| Terminal stdout/stderr capture | 1–64 KiB retained; excess bytes counted independently of streaming |
| One duplex input/output chunk | 16 KiB decoded bytes |
| Helper pending child input | 128 KiB and 32 requests; one-second age limit |
| Native unread stream queue | 256 KiB and 64 chunks; stop reading when full |
| One result frame | 128 KiB, plus newline |
| Helper result queue | 1 MiB and 256 frames, plus one reserved terminal frame |
| Parent pending event queue | 1 MiB decoded output and 256 observations |
| Final result flush | At most 200 ms after cleanup |
| Parent poll wait | 0–1 second; bounded I/O work each tick |
| Parent Start write | 200 ms |
| Parent heartbeat/Stop/input write | Smaller of 200 ms and heartbeat interval; complete input API bounded to 200 ms |
| Parent initial result | Started or correlated terminal within five seconds |
| Parent action deadline | Observed Started + runtime + two seconds; also capped from launch |
| Parent stop, polling-gap or terminal-to-EOF deadline | Two seconds; later events cannot extend an existing deadline |
| Parent drop cleanup/reap | One second for helper cleanup, then 250 ms after fallback kill |

Control reads and result writes use nonblocking inherited descriptors and bounded
work per poll. Raw writes account for partial output without stdio line buffering.
The helper ignores SIGPIPE so a dead reader produces a handled write error.
Result-pipe loss also cancels an action when its control writer remains open.
The helper performs process cleanup **before** attempting the final result flush.
An unread, full result pipe cannot keep it alive waiting to report its result.

The helper wraps the existing `codeswitch_providers::runner::NativeRunner`, with
an explicit environment, mode-selected private child stdin, capped terminal
stdout/stderr capture, bounded stream queues and a fresh process group. The action does not inherit the helper's control pipe. NativeRunner
peeks at exit without reaping, retaining the process-group leader's PID until
group cleanup to avoid signaling a recycled numeric PID. Cleanup includes
cooperating descendants on normal leader exit as well as cancellation.

The native runner's post-stop capture drain is bounded. As with any SIGKILL-based
process control, the operating system must allow a killed process to terminate;
this work does not prove hard deadlines for uninterruptible kernel operations.

A broken control pipe during a later Stop or heartbeat closes further input but preserves buffered result observations for exact binding, terminal, EOF and helper-exit validation. The initial Start frame also initializes heartbeat timing, but its sequence is zero and its write failure remains fatal. Input and CloseInput failures remain fatal and non-retryable. A deterministic real-pipe regression verifies that an initial Start failure cannot become cancellation success.

## Honest observations and recovery

`TerminalObservation` records the original binding, stop reason, optional process
ID and exit status, capped base64 output, truncation/completeness and the observed
cleanup path. A completed group-stop/leader-reap path is explicitly separate from
proof that all descendants are quiescent.

- If rejected before any spawn attempt, effects are `notExecuted`.
- After a spawn attempt, effects stay `unknown`, including exit code zero and
  spawn errors. A spawn call can fail after the child started, and successful
  process exit does not validate external effects.
- `descendantQuiescenceVerified` and `workspaceReconciled` always remain false.
- Lost, truncated or missing results never become successful completion. The
  durable core must preserve uncertainty and reconcile before releasing writer
  authority, replaying an action or authorizing a replacement.
- Output is transient untrusted data, not a diagnostic string. The core must
  redact it before storage or display. The helper writes no raw diagnostics,
  action commands, environment values or result files of its own.

There is deliberately no result-to-authority adapter in this crate. It cannot
release durable writer authority. No native provider was launched for this
package's verification.

## Verification and remaining gates

The earlier verification baseline included **38 tests** (two protocol tests, thirteen watchdog process
tests, thirteen parent-client process tests, five duplex process tests and five
descriptor-launch tests),
Clippy with warnings denied, and formatting. Fixture tests launch the helper
binary and harmless `/bin/sh` commands through
its real private pipes. They cover normal/nonzero exit, explicit stop, control
EOF, open-pipe heartbeat loss, immutable binding/sequence rejection, malformed
and truncated controls, output overflow, a lost reader and a full unread result
pipe. Descendant fixtures ignore SIGTERM to exercise escalation.

Parent-client tests use the real helper for exact binding, nonzero exit, bounded
capture, spawn failure, heartbeats during long polls, polling gaps and explicit
cancel/drop cleanup. Deliberately invalid helper fixtures exercise duplicate,
mismatched, unordered, truncated and delayed frames; fabricated cleanup/effect
claims; bad base64, capture bounds and process identity; failed exit; missing EOF;
blocked control writes; and a helper that keeps accepting heartbeats beyond its
runtime. These fixtures launch no provider, perform no inference, and grant no
workspace execution qualification.

Descriptor tests launch the actual helper and child to verify exact launch
metadata, inherited directory identity, child-input receipts, rejection of wrong
objects/symlinks/replaced paths, independent helper rejection of forged identity,
and closing the directory descriptor before provider exec. Two provider-runner
tests additionally replace the cwd path immediately before the final spawn and
verify writes reach only the held original object, and reject a non-directory FD.

Duplex fixtures verify an interactive roundtrip before process completion, split
input messages, stdout/stderr separation, actual write receipts and ordered EOF,
512 KiB output beyond terminal capture, heartbeat service under blocked child
stdin, explicit input deadline, child-closed stdin, and cancellation/drop under
backpressure. An unread live output fixture stops before a ten-second heartbeat
expires. Malformed duplex input and adversarial result fixtures reject changed
scope, sequence gaps/replays, invented input receipts and false terminal capture.

The coordinator-crash test starts a separate real coordinator process that owns
the helper's pipe endpoints, then sends that coordinator **SIGKILL**. It checks
that the helper, action leader and cooperating descendant stop without any
coordinator destructor or cleanup message. Its heartbeat timeout is ten seconds
while the stop assertion allows three, so heartbeat expiry cannot hide broken
pipe-loss detection. The ignored `coordinator_fixture_entry` test is the
subprocess entry point invoked by this test, not an omitted qualification case.

```sh
CARGO_TARGET_DIR=/tmp/codeswitchos-target node scripts/native.mjs cargo test -p codeswitch-runner
CARGO_TARGET_DIR=/tmp/codeswitchos-target node scripts/native.mjs cargo clippy -p codeswitch-runner --all-targets -- -D warnings
CARGO_TARGET_DIR=/tmp/codeswitchos-target node scripts/native.mjs cargo fmt -p codeswitch-runner -- --check
```

**Still unqualified:** a descendant can escape a process group with `setsid`;
killing the watchdog itself bypasses its cleanup code; no sandbox, filesystem or
network containment, native subagent admission, durable result ingestion,
workspace reconciliation or restart reconnection is implemented by this crate.
An independent watchdog death guarantee and escaped-child containment require
separate qualification. Native execution also still requires account/billing,
provider support, exact configuration and all role/topology gates. Process-group
fixture tests do not satisfy those requirements.
