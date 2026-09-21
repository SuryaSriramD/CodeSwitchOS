# Native experiment controls: IPC v1

This is the locked renderer contract for the original-owner experiment broker. It exposes explicit requests and bounded observations. It does not add qualification, cleanup, restart adoption or arbitrary launch inputs.

## Commands

| Tauri command | Arguments | Result |
| --- | --- | --- |
| `prepare_native_experiment` | `{request:{commandId,expectedCapacityRevision:0}}` | View |
| `run_experiment_positive_control` | `{request:{experimentId,commandId,expectedIntentRevision:1,expectedIntentDigest}}` | View |
| `run_experiment_restricted_canary` | `{request:{experimentId,commandId,expectedIntentRevision:1,expectedIntentDigest,expectedPositiveRevision:2,expectedPositiveDigest}}` | View |
| `get_native_experiment_status` | none | View or null |
| `get_native_experiment_history` | none | History |
| `stop_native_experiment` | `{request:{experimentId}}` | View |

All keys use camelCase. Requests reject unknown or duplicate fields. UUID inputs are nonnil, canonical lowercase hyphenated strings of length 36. Digests are exactly 64 lowercase hexadecimal characters. Revisions accept only the literal values above. No paths, flags, environment, actor, native frames or caller-selected runtime are accepted.

Prepare and history require a ready runtime and run their broker calls on the blocking pool. Positive, restricted, status and Stop use only the broker; they never acquire a Runtime or Store lock. Reads do not advance owners or dispatch actions. Prepare never automatically runs either canary stage.

## Live View

```ts
type View = {
  version: 1;
  revision: number;
  prepare: { commandId: string; expectedCapacityRevision: 0 };
  experimentId: string;
  phase: Phase;
  running: boolean;
  ownerRetained: boolean;
  stopRequested: boolean;
  activeCommandId: string | null;
  positiveCommandId: string | null;
  restrictedCommandId: string | null;
  persistencePending: boolean;
  issue: Issue | null;
  evidence: Evidence;
  executionAvailable: false;
};
type Phase = 'checking' | 'preparing' | 'prepared' | 'positiveRunning'
  | 'positiveObserved' | 'restrictedRunning' | 'restrictedObserved'
  | 'persistencePending' | 'stopped' | 'preflightUnavailable'
  | 'reservationUncertain' | 'historyOnly' | 'reconciliationRequired';
type Issue = 'signingUnavailable' | 'candidateUnavailable' | 'candidateMismatch'
  | 'stopped' | 'persistence' | 'reservationUncertain' | 'historicalReservation'
  | 'ownerLost' | 'nativeUncertain' | 'sourceUnavailable';
```

Live `experimentId` identifies the attempted reservation; it does not prove a durable reservation exists. View intentionally omits volume/workspace identities. A nonnull reservation evidence field is an acknowledged saved observation. Live revision is an in-memory control revision, not a journal revision or a restart continuation capability.

## Evidence and History

```ts
type Evidence = {
  reservation: StageEvidence | null;
  preparation: StageEvidence | null;
  configuration: StageEvidence | null;
  intent: StageEvidence | null;
  positive: StageEvidence | null;
  restricted: StageEvidence | null;
};
type StageEvidence = {
  revision: number;
  phase: EvidencePhase;
  commandId: string;
  eventId: string;
  eventSequence: number;
  recordDigest: string;
};
type EvidencePhase = 'reserved' | 'intent' | 'allocationStarted'
  | 'allocationObserved' | 'preparationStarted' | 'prepared'
  | 'stagingStarted' | 'staged' | 'claimed' | 'observed' | 'stopped'
  | 'reconciliationRequired';
type History = {
  version: 1;
  readCore: string;
  readGeneration: number;
  experimentId: string | null;
  volumeId: string | null;
  workspaceId: string | null;
  originatingCore: string | null;
  originatingGeneration: number | null;
  evidence: Evidence;
  readOnly: true;
  executionAvailable: false;
};
```

All output numbers are safe integers. Revisions, generations and event sequences are positive except `expectedCapacityRevision:0`. Stage revision maxima: reservation 1, preparation 8, configuration 4, intent/positive/restricted 2. The six evidence slots are fixed; there are no pages or unbounded arrays. Evidence `commandId` is an opaque receipt identifier, not necessarily a UUID: 1–256 ASCII characters from `[A-Za-z0-9._:-]`. Event IDs are canonical nonnil UUIDs. Record digests are lowercase SHA-256. Preserve all exact command IDs and hashes. Stage revisions/phases are independent; do not infer that all six reads form an atomic snapshot.

History resource/core identities are either all absent when no reservation exists, or copied from the authenticated original reservation. They are never synthesized from attempted live IDs. Historical evidence supplies no live owner. History is a sequence of authenticated read observations, not current eligibility.

## Explicit action and retry semantics

Keep the original Prepare command ID while its reply is unresolved. Preserve exact positive/restricted request bodies, including expected digests, on lost replies and explicit retries. A matching old command returns cached status. Only an explicit repetition of an identical suspended command may retry its pending acknowledgment; it cannot repeat a process/input effect, reserve again or reset Stop. A new command ID cannot restore ownership. Failed preflight/reservation lanes have no rearm command.

Positive requires the retained prepared owner and acknowledged intent revision 1. Restricted requires that same owner, its privately observed positive control and acknowledged positive revision 2. History or a copied observation cannot meet the private prerequisite. The UI must not chain these actions automatically.

Stop takes only the exact current experiment ID. It is a repeated safe control request on the original sticky token, not a durable command receipt. `stopRequested` does not prove process exit, EOF, cleanup, reconciliation or release. When Prepare's initial reply is lost before an experiment ID is known, read status to recover the exact ID; never invent one. Navigation must retain unresolved command identities. App restart leaves saved history inspectable but cannot reconstruct an owner.

App Exit requests Stop; the broker's current shutdown path does not service the stage drain or guarantee a final receipt. Exit may prevent its background Drop from completing. Claim or pending history can remain uncertain; the reserved workspace is never automatically cleaned up or released.

Native error text is not exposed. The adapter returns fixed messages for invalid requests, unavailable runtime/status/history and uncertain action replies. An error is not proof that an action did not commit. Inspect status/history and retain the exact request.

## Verification boundary

IPC tests use pure DTOs, local Store fixtures or the broker's test-only synthetic seam. This work does not invoke provider processes, Keychain, APFS helpers or models. Physical qualification and reconciliation remain unproved.

The implemented adapter uses pure DTO/background-call fixtures and an inert broker; no new injection seam was needed. All 14 IPC tests and all 79 desktop tests passed on the final Rust sources, along with strict desktop all-target/all-feature Clippy and workspace formatting checks. Tests ran serially with incremental compilation disabled. No source or fixture correction was needed after compilation. This validates the IPC boundary, not actual native enrollment, provider execution or qualification.
