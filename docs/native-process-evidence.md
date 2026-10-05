# Native process evidence (TERM-01 / EVID-01)

This source slice retains native PTY intent and observations in the encrypted Store. The named-task increment adds private host metadata delivery and a durable pending-task fence. Native compilation and focused process/workbench tests have passed; fresh assembled and installed qualification remain open, as does Stop before the start owner is published. Raw task output remains a bounded in-memory stream.

## Retained identity and evidence

`prepare_native_process` receives a trusted native `PrepareNativeProcess` descriptor: `requestId`, `projectId`, `originalProjectRevision`, exact `WorkingCopyBinding`, `kind`, `canonicalCwd`, literal `program` and `args`, optional task definition identity/version, and optional native service session ID. Preparation admits `ptyShell`; the named-task increment also admits `namedTask` with an exact task definition/version and native service session ID. There is no environment, conversation ID, provider, inferred executable hash, or check result. Native preparation assigns `processRunId`, `projectLifecycleGeneration`, core instance/generation, and `preparedAtMs`. The original descriptor digest is distinct from the retained, credential-redacted descriptor digest; `descriptorRedacted` and `redactionVersion` label any change. Literal argv identity does not pin executable bytes or shell startup files.

The immutable intent precedes launch. `launchIssued` is durably acknowledged before spawn is attempted; a second writer verification follows immediately before spawn. The PTY session ID and native writer run ID equal the prepared process run ID. Failure before invoking spawn is `launchNotStarted`; a failed spawn invocation is `spawnFailed`. A lost acknowledgment never authorizes replay. Exact retries return original receipts; changed request/event input is rejected. Reopening a broker returns an error identifying the original retained run rather than spawning it again.

A different terminal request while a terminal is active receives its own retained intent and `launchNotStarted` observation, then an error rather than another request’s successful terminal view. Exact retries of that rejected request never launch, even after the active terminal exits or the broker reopens. If retaining the no-launch observation fails, the original retained intent still prevents replay and the error exposes pending evidence.

Native-only observation entrypoints select the source. The renderer cannot submit observation source or data. `nativeLauncher` records launch/spawn/uncertainty metadata; `nativeWaitid` accepts only the observed leader exit. The `leaderExited` event is retained immediately after waitid/WNOWAIT, before descendant cleanup, with observed start/end times, independent monotonic duration, and exactly one exit code or signal. Exit zero never becomes a passed check. Wall clocks may move backwards, so duration is not recomputed from timestamps.

All retained observations label `outputCoverage: omitted` and `descendantSettlement: unverified`. Live PTY output remains bounded and partial; arbitrary text typed into or printed by the PTY is unstructured and is not parsed into command/check receipts. Existing writer cleanup logic alone determines its existing settlement result; evidence records cannot release or recreate writers.

## Storage, bounds, and reopen

Each transaction attributes the project index, bounded per-run companion projection, immutable command receipt, and event to the exact project through `CommitInventory`. Core and project lifecycle revision guards fence writes; new observations must also match the intent’s original lifecycle generation. A per-project index pages immutable batches with a pinned upper revision; it does not accumulate the entire project history in a projection. A run retains at most five observations. Valid progression is prepared → launchIssued → spawnObserved → leaderExited, with explicit launchNotStarted/spawnFailed/observationUnknown branches. A later cleanup uncertainty may follow a known leader exit while retaining that outcome. Terminal states cannot start again. An observation bound or persistence error is pending/unknown, never permission to replay.

History reads authenticate project inventory/lifecycle but do not resolve the filesystem, so replaced or unavailable working copies do not erase retained evidence. New launch preparation and launchIssued require the original live binding and project selection revision. Newly observed outcomes after launch may still be retained after a copy changes. New observations from a different core instance/generation are rejected; original duplicate acknowledgments remain readable. Incomplete old-core history is shown as unknown without synthesizing exit, duration, a handle, or a writer. `liveCoreMatches` is descriptive, not a live-owner proof. Every receipt/history/page exposes `executionAvailable: false`.

Before spawn, intent and launch-issued persistence must succeed. After spawn, a bounded native queue assigns exact event IDs and revisions before delivery, and a separate consumer saves observations without blocking the process-control waiter. Pending and completed delivery owners remain available while an unknown terminal view awaits explicit original-request recovery. Late persistence keeps that pending receipt stable; read-only polling cannot clear it. The exact retry can publish the advanced retained receipt, but only the original native waiter’s independent settlement result can change unknown to exited. No process effect is repeated. A crash can lose unacknowledged metadata; a restarted broker returns history without recreating a handle or writer. Pre-terminal setup failures whose metadata was not retained remain history-only uncertainty and cannot replay. Named-task metadata uses the separate bounded push/ACK transport described below; it has no separate host journal.

## Wire integration

`TerminalStart` requires `requestId`; native code does not silently create one. `TerminalView.evidence` is optional for compatibility with older saved UI fixtures and contains:

- `requestId`, `processRunId`, and `receipt`.
- `persistence: retained | pending`, `pendingObservations`, and nullable `detail`.
- `executionAvailable: false`.

The receipt has `projectId`, `processRunId`, `commandId`, optional `eventId`, run `revision`, `projectSequence`, original `requestDigest`, `duplicate`, and `executionAvailable: false`.

Registered history and original-request adapters:

- `ide_terminal_history({ projectId, processRunId })` returns intent, latest receipt, bounded observations, `liveCoreMatches`, `observationPending`, historical phase, and `executionAvailable: false`.
- `ide_terminal_evidence_page({ projectId, afterRevision?, throughRevision?, limit })` returns up to 16 immutable batches, pagination cursors, and `executionAvailable: false`.
- `ide_terminal_request_inspect({ projectId, requestId })` reads the original receipt without reconstructing a launch from the current shell or selected revision. Only the original live core/lifecycle/copy owner can return a terminal handle; missing or historical records never permit dispatch.
- `ide_terminal_request_stop({ projectId, requestId })` sets the existing owner’s Stop flag without acquiring Store, start, output or metadata locks. Its acknowledgment does not settle the process; a missing owner remains unresolved. Before the owner is published, this endpoint has no cancellation latch: a start waiting for preparation or Store access may still launch later after a `found: false` response. Post-owner Stop tests do not qualify that earlier window.

The exact DTOs are in `crates/orchestrator/src/native_process_evidence.rs`; native live-delivery metadata is in `apps/desktop/src-tauri/src/ide_terminal_evidence.rs`.

## Validation scope

Component and assembled results, including original failed attempts and corrected fixtures, are recorded in [the current verification register](verification/product-completion-20261005/checks.json). The full frontend, packaging and packaged-service checks have passing results. All 40 native workbench tests passed after the original-request, late metadata and exact ACK repairs; 18 coordinator process-evidence tests also passed. Fresh whole-workspace and installed qualification remain separate. No component result establishes installed behavior.


## Named-task push and durable acknowledgment increment

`ide_task_start` accepts `requestId`, `sessionId`, exact `binding`, `expectedProjectId`, `expectedProjectRevision`, `taskId`, and reviewed `version`. It returns `taskRunId`, the latest native receipt, `persistence: retained | pending`, `duplicate`, and `executionAvailable: false`. A response acceptance is not presented as an observed process start. Generic renderer `taskStart` and every `_native*` method fail explicitly. Shared TypeScript contracts, native registration and the retained frontend owner are integrated; exact-candidate qualification remains open.

The native tools-service owner requests the packaged host's current definition, prepares the immutable intent with that service's native UUID, and commits launchIssued before sending the private start frame. The packaged host rechecks the definition/version immediately before invoking spawn and uses the native processRunId. The task version hashes the reviewed definition; npm/pnpm may later reread mutable files, so this does not certify immutable executed script bytes or a pinned executable.

The host emits `taskObservationV1` frames with stable run/event IDs, sequence, observed timestamp and typed metadata. Task stdout/stderr travel through separate JSON-encoded output-event data and cannot become top-level private frames. The native stdout reader routes request replies immediately and puts only bounded private metadata frames on a separate eight-entry consumer channel. That consumer supplies the original native service ID, binding and project identity; JSON cannot choose source provenance. Store success precedes a private `taskAckV1` write. The ACK write is bounded to 500 ms and holds no Store, task-state or request-reply lock. Stop uses the ordinary responsive request route.

The host retains at most five metadata frames, sends the head immediately plus at most four exact retransmissions, and does not send the next frame until the exact head ACK arrives. Exhaustion remains pending; another launch is prohibited. Explicit original-request recovery can retransmit one exact queued frame without resetting the automatic retry budget or creating another run. Control-stream closure is absorbing: late ACKs, timers and helper exits cannot restart delivery. Up to 128 native run identities per service prevent accidental replay after acknowledged completion; reaching that bound refuses preparation before creating a new intent. A closed original control stream retains unknown rather than synthesizing a result. This queue is memory only: process/host crashes may lose unacknowledged observations, which remain pending/unknown in durable history.

A project-attributed per-working-copy Store companion records the pending task alongside every task intent and observation transaction. Restarting the app or Node service cannot bypass it. Only a durably retained leaderExited, spawnFailed or explicit launchNotStarted observation clears this evidence-delivery barrier; unknown does not. This never releases a writer or proves descendant settlement. A genuinely unresolved run requires future explicit reconciliation; no automatic retry or reconciliation producer is added.

The generated `services-origin.json` now records the exact task helper and service dispatcher hashes. Native queue, original-request, lifecycle and lost-reply regressions are authored; use the verification register above for their actual execution status. Installed terminal/task outcome and reopen acceptance remain open.
