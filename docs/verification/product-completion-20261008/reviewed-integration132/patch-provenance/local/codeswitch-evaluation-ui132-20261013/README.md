# Retained evaluation preparation UI

This patch contains five frontend source/test files against root revision `36d4479dc4e784d945a5f1ab88cc376e46a08703`. Native task/IPC registration and the root IPC artifact are separate, root-owned integration work. No root source or Cargo work was performed by this artifact packaging.

The UI retains each original request and bound native call before submission. Status remains independently available when submission never returns. Navigation, remount, or native-call replacement retains old originals and their original status/Stop ports. Repeated status cannot regress joined evidence or replace an immutable result; conflicting/malformed replies block further preparation. An already requested Stop is repeated only against the same original after admission is observed. The union of retained original requests remains capped at eight.

The native task view includes required `historyOnly`. A live preparation result can update the local preparation display only after actual join and when the original remains current, unstopped and free of recovery/integrity errors. A cold historical result is shown separately as authenticated retained evaluation history; it never supplies fresh preparation/Run authority. The existing independently authenticated saved-evaluation catalogue remains a separate route. Exact bounded JSON accounting accepts a valid 1 MiB native result and rejects one byte above the limit before cloning. Starting another preparation requires the prior native result phase accepted by admission (`prepared` or `evaluated`).

## Validation evidence

- `frontend1-result.json`: first isolated development attempt. All 31 tests in three files passed. TypeScript failed because the temporary workspace copy omitted two existing JSON fixtures (`chat-evidence-wire-v1.json` and `chat-export-wire-v1.json`). The logs retain those missing-module diagnostics. The requested `nice` priority adjustment was denied; commands continued at ordinary priority.
- `frontend2-result.json`: after repairing the temporary test-workspace copy and copying the exact final owner source/test delta, TypeScript `--noEmit` passed and all **33 tests in three files passed**. Tests ran with one Vitest worker.
- `source-manifest.json` records root source before, final source after, patch digest, and evidence digests. All five final source files exactly match `frontend2-source-before.json` and the actual frontend2 test-workspace files. The source files in this artifact have not changed after that test.
- Connections independently source-reviewed original identity, lost replies, predecessor ports, monotonicity, negative Stop, bounds and historical provenance. Root additionally reviewed exact JSON byte accounting and preparation phase gating. Broader existing saved-evaluation action flows were not independently requalified by this scoped review.

These are **isolated scratch development checks** while root native131 was running. Recorded wall-clock durations are not latency qualification. This artifact makes no installed, native-task, provider, runtime-qualification or production-release acceptance claim. Both failed and passing attempts are preserved rather than combined into one clean result.

## Integration

Apply `changes.patch` to the stated root baseline (or inspect/reconcile any later contextual changes). Include the separately reviewed native evaluation-preparation task and root IPC registration before the next integrated candidate. Re-run integrated frontend/native checks on that exact candidate. The patch adds the owner module and its tests and changes `LearningEvaluation.tsx`, `LearningEvaluation.test.tsx`, and `learning-memory.test.tsx`.
