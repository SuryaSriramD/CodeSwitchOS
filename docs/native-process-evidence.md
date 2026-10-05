# Native process evidence (TERM-01 / EVID-01)

This source slice retains native PTY intent and observations in the encrypted Store. Native compilation, focused tests, and installed behavior qualification are pending. The subsequent named-task increment adds private host metadata delivery and a durable pending-task fence; it is also uncompiled and unqualified. Raw task output remains a bounded in-memory stream.

## Retained identity and evidence

`prepare_native_process` receives a trusted native `PrepareNativeProcess` descriptor: `requestId`, `projectId`, `originalProjectRevision`, exact `WorkingCopyBinding`, `kind`, `canonicalCwd`, literal `program` and `args`, optional task definition identity/version, and optional native service session ID. Preparation admits `ptyShell`; the named-task increment also admits `namedTask` with an exact task definition/version and native service session ID. There is no environment, conversation ID, provider, inferred executable hash, or check result. Native preparation assigns `processRunId`, `projectLifecycleGeneration`, core instance/generation, and `preparedAtMs`. The original descriptor digest is distinct from the retained, credential-redacted descriptor digest; `descriptorRedacted` and `redactionVersion` label any change. Literal argv identity does not pin executable bytes or shell startup files.

The immutable intent precedes launch. `launchIssued` is durably acknowledged before spawn is attempted; a second writer verification follows immediately before spawn. The PTY session ID and native writer run ID equal the prepared process run ID. Failure before invoking spawn is `launchNotStarted`; a failed spawn invocation is `spawnFailed`. A lost acknowledgment never authorizes replay. Exact retries return original receipts; changed request/event input is rejected. Reopening a broker returns an error identifying the original retained run rather than spawning it again.

A different terminal request while a terminal is active receives its own retained intent and `launchNotStarted` observation, then an error rather than another request’s successful terminal view. Exact retries of that rejected request never launch, even after the active terminal exits or the broker reopens. If retaining the no-launch observation fails, the original retained intent still prevents replay and the error exposes pending evidence.

Native-only observation entrypoints select the source. The renderer cannot submit observation source or data. `nativeLauncher` records launch/spawn/uncertainty metadata; `nativeWaitid` accepts only the observed leader exit. The `leaderExited` event is retained immediately after waitid/WNOWAIT, before descendant cleanup, with observed start/end times, independent monotonic duration, and exactly one exit code or signal. Exit zero never becomes a passed check. Wall clocks may move backwards, so duration is not recomputed from timestamps.

All retained observations label `outputCoverage: omitted` and `descendantSettlement: unverified`. Live PTY output remains bounded and partial; arbitrary text typed into or printed by the PTY is unstructured and is not parsed into command/check receipts. Existing writer cleanup logic alone determines its existing settlement result; evidence records cannot release or recreate writers.

## Storage, bounds, and reopen

Each transaction attributes the project index, bounded per-run companion projection, immutable command receipt, and event to the exact project through `CommitInventory`. Core and project lifecycle revision guards fence writes; new observations must also match the intent’s original lifecycle generation. A per-project index pages immutable batches with a pinned upper revision; it does not accumulate the entire project history in a projection. A run retains at most five observations. Valid progression is prepared → launchIssued → spawnObserved → leaderExited, with explicit launchNotStarted/spawnFailed/observationUnknown branches. A later cleanup uncertainty may follow a known leader exit while retaining that outcome. Terminal states cannot start again. An observation bound or persistence error is pending/unknown, never permission to replay.

History reads authenticate project inventory/lifecycle but do not resolve the filesystem, so replaced or unavailable working copies do not erase retained evidence. New launch preparation and launchIssued require the original live binding and project selection revision. Newly observed outcomes after launch may still be retained after a copy changes. New observations from a different core instance/generation are rejected; original duplicate acknowledgments remain readable. Incomplete old-core history is shown as unknown without synthesizing exit, duration, a handle, or a writer. `liveCoreMatches` is descriptive, not a live-owner proof. Every receipt/history/page exposes `executionAvailable: false`.

PTY metadata delivery keeps at most five pending observations in memory with their original event IDs and expected revisions. A later native observation can retry the exact earlier persistence request before appending the new observation. No process effect is repeated. A final unacknowledged observation remains explicitly pending in TerminalView; a crash can lose such unacknowledged metadata, leaving the last retained state unknown after reopen. Named-task metadata uses the separate bounded push/ACK transport described below; it has no separate host journal.

## Wire integration

`TerminalStart` requires `requestId`; native code does not silently create one. `TerminalView.evidence` is optional for compatibility with older saved UI fixtures and contains:

- `requestId`, `processRunId`, and `receipt`.
- `persistence: retained | pending`, `pendingObservations`, and nullable `detail`.
- `executionAvailable: false`.

The receipt has `projectId`, `processRunId`, `commandId`, optional `eventId`, run `revision`, `projectSequence`, original `requestDigest`, `duplicate`, and `executionAvailable: false`.

Read-only native adapters (registration and shared TypeScript integration are owned by the lead):

- `ide_terminal_history({ projectId, processRunId })` returns intent, latest receipt, bounded observations, `liveCoreMatches`, `observationPending`, historical phase, and `executionAvailable: false`.
- `ide_terminal_evidence_page({ projectId, afterRevision?, throughRevision?, limit })` returns up to 16 immutable batches, pagination cursors, and `executionAvailable: false`.

The exact DTOs are in `crates/orchestrator/src/native_process_evidence.rs`; native live-delivery metadata is in `apps/desktop/src-tauri/src/ide_terminal_evidence.rs`.

## Validation scope

Source has 12 focused Store regressions covering lost preparation acknowledgment/reopen, exact retry vs changed input, phase/source guards, known leader outcome with unknown descendants, copy replacement before/after launch, project inventory and lifecycle fences, foreign identities, redaction, bounded progression, pinned project pagination, unattributed history rejection, and no-launch evidence after launchIssued. The 18-case `ide_workspace` suite includes actual PTY exit persistence, no replay after broker reopen, changed live command rejection, failed-spawn history, conflicting-request rejection/retry/reopen, and missing request identity refusal. These tests are queued and their results must be recorded before qualification; they do not establish installed behavior.


## Named-task push and durable acknowledgment increment

`ide_task_start` accepts `requestId`, `sessionId`, exact `binding`, `expectedProjectId`, `expectedProjectRevision`, `taskId`, and reviewed `version`. It returns `taskRunId`, the latest native receipt, `persistence: retained | pending`, `duplicate`, and `executionAvailable: false`. A response acceptance is not presented as an observed process start. Generic renderer `taskStart` and every `_native*` method fail explicitly. Shared TypeScript generation and native registration remain integration work owned by the lead.

The native tools-service owner requests the packaged host's current definition, prepares the immutable intent with that service's native UUID, and commits launchIssued before sending the private start frame. The packaged host rechecks the definition/version immediately before invoking spawn and uses the native processRunId. The task version hashes the reviewed definition; npm/pnpm may later reread mutable files, so this does not certify immutable executed script bytes or a pinned executable.

The host emits `taskObservationV1` frames with stable run/event IDs, sequence, observed timestamp and typed metadata. Task stdout/stderr travel through separate JSON-encoded output-event data and cannot become top-level private frames. The native stdout reader routes request replies immediately and puts only bounded private metadata frames on a separate eight-entry consumer channel. That consumer supplies the original native service ID, binding and project identity; JSON cannot choose source provenance. Store success precedes a private `taskAckV1` write. The ACK write is bounded to 500 ms and holds no Store, task-state or request-reply lock. Stop uses the ordinary responsive request route.

The host retains at most five metadata frames, sends the head immediately plus at most four exact retransmissions, and does not send the next frame until the exact head ACK arrives. Exhaustion remains pending; another launch is prohibited. Up to 128 native run identities per service prevent accidental replay after acknowledged completion; reaching that bound refuses preparation before creating a new intent. A closed original control stream retains unknown rather than synthesizing a result. This queue is memory only: process/host crashes may lose unacknowledged observations, which remain pending/unknown in durable history.

A project-attributed per-working-copy Store companion records the pending task alongside every task intent and observation transaction. Restarting the app or Node service cannot bypass it. Only a durably retained leaderExited, spawnFailed or explicit launchNotStarted observation clears this evidence-delivery barrier; unknown does not. This never releases a writer or proves descendant settlement. A genuinely unresolved run requires future explicit reconciliation; no automatic retry or reconciliation producer is added.

The source increment adds three Store regressions (16 process tests total, including the lifecycle-generation follow-up), four deterministic host transport tests, one additional real host pending/Stop/framing fixture, and two native service regressions for bypass refusal and renderer-independent observed result retention (nine service cases total). None have run yet. The existing resource generator includes `task-evidence.cjs` in hostHashes; `services-origin.json` must be refreshed through that generator during the lead's packaging integration before building the updated service payload.
