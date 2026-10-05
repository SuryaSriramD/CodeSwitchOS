# Native process integration handoff

Source contracts: `crates/orchestrator/src/native_process_evidence.rs`, `apps/desktop/src-tauri/src/ide_terminal_evidence.rs`, and `apps/desktop/src-tauri/src/ide_task_evidence.rs`. These DTOs describe retained evidence; they never grant execution authority. Compilation, tests, and installed qualification remain pending.

## Native command registration

Add these existing handlers to `tauri::generate_handler!` in `apps/desktop/src-tauri/src/lib.rs`:

```rust
ide_workspace::ide_terminal_history,
ide_workspace::ide_terminal_evidence_page,
ide_workspace::ide_task_start,
```

`ide_services.rs` is re-exported through `ide_workspace`, so `ide_task_start` uses that namespace. Each frontend invoke wraps its argument as `{ request }`. Existing `ide_terminal_start` now requires a renderer-created non-nil UUID `requestId`; preserve the same ID and exact input for an unconfirmed original attempt. A different request while a terminal is active receives a retained no-launch result and an error; it must never be represented as the active terminal's successful response.

## TypeScript contract

Use the existing shared `WorkingCopyBinding` (`projectId`, `workingCopyId`, `rootGeneration`, all strings) and frontend `IdeScope`. Rust `Option` fields below serialize as explicit `null`, except `TerminalView.evidence`, which is omitted when absent. Numeric values are bounded counters/timestamps; validate safe integers before consuming them.

```ts
interface NativeTaskDefinition { taskId: string; version: string }
interface NativeProcessDescriptor {
  requestId: string; projectId: string; originalProjectRevision: number;
  binding: WorkingCopyBinding; kind: "ptyShell" | "namedTask";
  canonicalCwd: string; program: string; args: string[];
  definition: NativeTaskDefinition | null;
  nativeServiceSessionId: string | null;
}
interface NativeProcessIntent {
  format: number; descriptor: NativeProcessDescriptor; processRunId: string;
  projectLifecycleGeneration: number; coreInstance: string; coreGeneration: number;
  preparedAtMs: number; originalDescriptorDigest: string;
  retainedDescriptorDigest: string; descriptorRedacted: boolean; redactionVersion: number;
}
type NativeProcessData =
  | { kind: "launchIssued" }
  | { kind: "spawnObserved"; startedAtMs: number }
  | { kind: "launchNotStarted" | "spawnFailed" | "observationUnknown"; detail: string }
  | { kind: "leaderExited"; startedAtMs: number; endedAtMs: number;
      durationMs: number; exitCode: number | null; signal: string | null };
interface NativeProcessObservation {
  eventId: string; sequence: number;
  source: "nativeLauncher" | "nativeWaitid" | "packagedTaskHost";
  observedAtMs: number; recordedAtMs: number; data: NativeProcessData;
  detailRedacted: boolean; outputCoverage: "omitted";
  descendantSettlement: "unverified";
}
interface NativeProcessReceipt {
  projectId: string; processRunId: string; commandId: string; eventId: string | null;
  revision: number; projectSequence: number; requestDigest: string;
  duplicate: boolean; executionAvailable: false;
}
interface NativeProcessHistory {
  intent: NativeProcessIntent; receipt: NativeProcessReceipt;
  observations: NativeProcessObservation[]; liveCoreMatches: boolean;
  observationPending: boolean;
  phase: "prepared" | "launchIssued" | "spawnObserved" | "launchNotStarted"
       | "spawnFailed" | "leaderExited" | "unknown";
  executionAvailable: false;
}
interface NativeProcessBatch {
  format: number; receipt: NativeProcessReceipt;
  intent: NativeProcessIntent | null; observation: NativeProcessObservation | null;
}
interface NativeProcessPage {
  batches: NativeProcessBatch[]; nextRevision: number | null;
  throughRevision: number | null; hasMore: boolean; executionAvailable: false;
}
interface TerminalEvidence {
  requestId: string; processRunId: string; receipt: NativeProcessReceipt;
  persistence: "retained" | "pending"; pendingObservations: number;
  detail: string | null; executionAvailable: false;
}
// Extend existing IdeTerminal with: evidence?: TerminalEvidence
// Change existing startTerminal input to:
type TerminalStartInput = IdeScope & { requestId: string; rows: number; cols: number };
interface TerminalHistoryInput { projectId: string; processRunId: string }
interface TerminalEvidencePageInput {
  projectId: string; afterRevision?: number | null;
  throughRevision?: number | null; limit: number; // 1..16
}
interface TaskStartInput {
  requestId: string; sessionId: string; binding: WorkingCopyBinding;
  expectedProjectId: string; expectedProjectRevision: number;
  taskId: string; version: string;
}
interface TaskStartResult {
  taskRunId: string; receipt: NativeProcessReceipt;
  persistence: "retained" | "pending"; duplicate: boolean; executionAvailable: false;
}
```

## Frontend adapters and behavior

| Suggested API method | Native command | Result |
| --- | --- | --- |
| `terminalHistory(input)` | `ide_terminal_history` | `NativeProcessHistory` |
| `terminalEvidencePage(input)` | `ide_terminal_evidence_page` | `NativeProcessPage` |
| `startTask(input)` | `ide_task_start` | `TaskStartResult` |

Replace `DevelopmentServices.runTask`'s generic `{ method: "taskStart" }` call with `startTask`; generic `taskStart` and all `_native*` methods now reject. Keep the chosen native service, exact copy, project revision, reviewed task version, and request ID across awaits. Native task replies acknowledge retention/dispatch handling; no `started: true` field is exposed. Show actual running/exit state from native task observations, not from the start reply alone. Keep original-request inspection available after an unconfirmed response; never generate a replacement ID automatically.

Ordinary `ide_service_stop` stops the original service independently of its request/metadata waits. `taskStop` remains an ordinary service request for a running task, but stopping the whole tools service also cancels any pending native dispatch through its stop flag. A leader exit does not prove descendant cleanup or writer release. Current raw task/PTY output is bounded and not a durable command-output archive.

History pagination is pinned by `throughRevision`; continue with `nextRevision` and the same upper revision. Validate returned project/run/request/service/copy identities before rendering. A pending history from a different core becomes `unknown`, and no result recreates a process, writer, or inference grant.

## Packaging and checks

Run `scripts/prepare-ide-services.mjs` during integration to regenerate `services-origin.json`, including the new `task-evidence.cjs` hash. The specialist did not regenerate packaged output while the lead's assembled checks were running. After source integration, run the native process, IDE workspace/service, host transport, TypeScript/UI, and packaging checks in the lead's serialized verification queue. This handoff is a source contract, not verification evidence.
