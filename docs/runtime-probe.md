# Managed runtime probe owner

This slice adds a Rust-only owner for bounded Codex account and configuration observations through the managed runner. It does not admit a model turn, enroll an execution profile, release a workspace fence, or prove that native startup had no effects. Development fixtures use synthetic children only.

## Wire and API

`RunnerScope::RuntimeProbe { probe_id, purpose: CodexAccountConfigurationV1 }` uses protocol version 4 and the wire field `probeId`. Its run, action and dispatch IDs must be nil; core, runner and probe identities must be nonnil. Ordinary writer and supervisor launches retain version 3 and their existing serialized bytes. Each launch validates its own exact version/scope combination. `NativeTransport::attach` rejects probe bindings.

`CoordinatorService::prepare_runtime_probe` accepts a trusted `PrepareRuntimeProbe`, a retained `ManagedWorkspaceExecution`, a trusted `WorkerLaunchConfiguration`, and bounded volume-operation options. The request has no deserializer or desktop endpoint. A fresh acknowledged intent returns `RuntimeProbePreparation { record, owner: Some(...) }`. Exact retries return authenticated history with `owner: None`; neither restart nor saved metadata reconstructs an owner.

`RuntimeProbeOwner::{start,poll,stop,record}` controls one helper lifetime. `runtime_probe_history` reads authenticated historical records. `record` exposes only acknowledged durable state, while an immutable pending commit retains its exact payload across lost replies. Subsequent Stop, PID and terminal observations are recorded separately after that pending commit is reconciled.

## Exact binding and authority

The intent binds the selected approved job, project and plan revisions, assignment and supervisor generations, originating core, subscription connection identity and revision, purpose authorization, prepared workspace allocation and capture, physical directory identity, measured runtime/helper files, launch and protocol digests, application version and timeout. The original Rust-only preparation path binds the existing project admission policy and selected profile metadata. The desktop path instead requires a dedicated, authenticated probe-only authorization with its exact fixed launch and purpose identity; it neither creates nor reinterprets an inference policy or enrolled profile. Absent explicit authorization, the legacy path retains its existing serialized binding and request digest. Neither path requires or creates execution qualification.

Preparation commits intent before any launch. Only the originating retained owner may claim a `LifecycleKind::RuntimeProbe` operation for the exact registered workspace. It is an explicit mutation fence: it excludes new overlapping writers, prepare and detach operations. Generic lifecycle execution and recovery cannot adopt or settle it.

Before spawn and each fixed write, the owner rechecks current core, exact plan selection, prepared job, subscription connection, the applicable original policy or probe-only authorization, physical allocation and held directory, measured file identity and retained lifecycle claim. Selected-plan reads use bounded persisted project/selection projections rather than replaying UI event history. Native preflight and full file measurements run outside the dispatch lock.

## Fixed exchange and observations

The only application frames are, in order:

1. `initialize`.
2. `initialized` notification.
3. `account/read` with `refreshToken: false`.
4. `config/read` with `includeLayers: false` and the exact held working directory.
5. `account/read` with `refreshToken: false`.

There are no thread, turn, authentication-refresh, arbitrary RPC, tool-response or renderer-supplied frames. Supported launch arguments are exactly `app-server --stdio -c analytics.enabled=false`; unsupported I/O modes, environment names, paths or bounds fail before intent creation. The actual `RunnerClient` launches with the held directory descriptor.

The shared status-message classifier preserves installation-inspection parsing behavior. The probe rejects server requests rather than answering them. It bounds combined output to 128 KiB and 128 messages, requires exact response identities and framing, and checks the two account reports for equality. Only allowlisted typed account/configuration facts are retained; raw provider output, environment and account labels are not persisted. Every outgoing frame has a durable intent hash and an actual runner write receipt. Facts require all five writes, all four responses, actual input closure and a strictly validated successful terminal result; both files are measured again afterward.

`execution_available` and `execution_eligible` remain false. File equality does not prove which bytes executed. Subscription report consistency does not prove credential precedence, stable native account identity, billing behavior, effective permission enforcement, startup containment, descendant quiescence or effect correctness. Configuration coverage is explicitly partial. No qualification gates are automatically completed.

## Failure and restart

The owner has a maximum ten-second runtime, bounded output, a bounded finish deadline and Stop handling. Once fenced, buffered Started may add its observed PID but cannot restore Started authority. Stop after terminal is an idempotent history/persistence retry. Old-core owners can stop their owned process but cannot append new current-core evidence or regain launch authority.

Typed facts may finish with phase `Observed`; the lifecycle operation becomes `Uncertain` and keeps its durable exclusion fence. Terminal/PID exit alone never claims descendant cleanup or releases the workspace. Dropping the owner drops its process/resource ownership but leaves the durable fence. A later explicit reconciliation mechanism is still required before this workspace can be used again.

## Verification and remaining integration

Verified coverage includes legacy version-3 bytes and version/scope rejection, fixed protocol parsing, genuine synthetic managed-runner receipts, output fragmentation and malformed/contradictory responses, unsupported launches, Stop with a buffered Started event, lost commit acknowledgment, current-authority revocation, restart without relaunch, model-transport rejection, history tampering and retained writer/detach/prepare fences.

The isolated slice passed 210 orchestrator unit tests, 50 provider-library tests, 50 runner tests and 113 admission/execution/native-transport/plan integration tests. Runner tests ran serially with unchanged deadlines; the initial parallel run hit the existing three-second startup fixture deadline in three client tests, and its log is retained. The existing ignored `coordinator_fixture_entry` is a helper entry point. The first owner run also exposed an incorrect outer test-fixture expectation after plan Stop; the corrected fixture preserves all authority-rejection, no-spawn and retained-fence assertions. Strict Clippy across all targets and features for the three changed Rust crates passed. Formatting and the eight owner tests passed again at final handoff after the internal staged-record naming cleanup. Assembled application verification remains the integration owner's responsibility.

The [desktop lifecycle integration](managed-runtime-probe-desktop.md) now implements the retained application owner, explicit Start/Stop/read contract and bounded historical presentation. The managed-workspace UI provides explicit controls and retains pending request identities across navigation. Genuine installed-runtime qualification, still-unproved gates and explicit workspace reconciliation remain open. No installed provider or account was invoked while developing either slice.
