import type {
  ApplicationReviewRequest, ApplicationReviewReceipt, ReviewOperationView,
  ReviewReadView, ReviewHistoryPage, ReviewFileObservation, ReviewChange,
  ReviewClassificationSummary, ReviewPage, ReviewClassificationPage,
} from "@codeswitchos/shared";
import { clean, id } from "./integration-candidates-test-fixtures";

// Synthetic controller states and adversarial mutation inputs only. These do
// not demonstrate native preparation, metadata observation or persistence.
export const candidate = clean.summary.receipt;
export const request: ApplicationReviewRequest = {
  commandId: id(901),
  projectId: candidate.record.request.selection.expectedProjectId,
  candidateId: candidate.record.candidateId,
  expectedRevision: 1,
  expectedMergeDigest: candidate.record.mergeDigest,
};
export const digest = "a".repeat(64);
export const readId = id(902);
export function receipt(phase: ApplicationReviewReceipt["phase"] = "ready", original = request): ApplicationReviewReceipt {
  const revision = ({ intent: 1, planned: 2, ready: 3 } as const)[phase];
  return {
    request: original, revision, phase,
    manifestDigest: revision === 1 ? null : digest,
    changeCount: revision === 1 ? null : 1,
    beforeImageBytes: revision === 1 ? null : 3,
    beforeXattrBytes: revision === 1 ? null : "candidateApplicationAccessibleXattrsV1\0".length + 4,
    source: {
      commandId: `application-review:${original.commandId}:${revision}`,
      eventId: id(910 + revision), eventSequence: revision, revision,
    },
    duplicate: false,
    applicationAvailable: false,
  };
}
export function operation(original = request, patch: Partial<ReviewOperationView> = {}): ReviewOperationView {
  return {
    request: original, revision: 1, phase: "preparing", inFlight: true,
    ownerRetained: true, stopRequested: false, retryAvailable: false,
    receipt: null, errorCode: null, applicationAvailable: false, ...patch,
  };
}
export function history(value = receipt()): ReviewHistoryPage {
  return {
    projectId: value.request.projectId,
    entries: [{ commandId: value.request.commandId, receipt: value, issue: null }],
    scannedKeys: 1, nextCursorToken: null, nonAtomic: true, applicationAvailable: false,
  };
}
export function file(): ReviewFileObservation {
  return {
    callerAccessibleXattrs: {
      version: 1, count: 0, nameBytes: 0, valueBytes: 0,
      encodedBytes: "candidateApplicationAccessibleXattrsV1\0".length + 4,
      sha256: "b".repeat(64),
    },
    identity: { device: "18446744073709551615", inode: "9007199254740993" },
    fingerprint: { gitObjectId: "c".repeat(40), contentHash: "d".repeat(64), bytes: 3, executable: false },
    mode: 0o644, uid: 501, gid: 20,
  };
}
export function change(index = 0): ReviewChange {
  return {
    path: `src/${String(index).padStart(6, "0")}-café-雪.txt`,
    before: file(), after: { ...file().fingerprint, contentHash: "e".repeat(64) },
    installedMode: 0o644, originalParentDigest: "f".repeat(64), originalParentDepth: 1,
    retainedName: `.codeswitch-application-${id(920).replaceAll("-", "")}-${String(index).padStart(6, "0")}`,
  };
}
export function page(): ReviewPage {
  return {
    request, manifestDigest: digest, after: 0, totalChanges: 1,
    changes: [change()], nextAfter: null, applicationAvailable: false,
  };
}
export function classification(): ReviewClassificationSummary {
  return {
    request, readId, manifestDigest: digest, completedAtUnixMs: 1_700_000_000_000,
    totalEntries: 1, counts: { before: 0, staged: 0, after: 0, displaced: 0, diverged: 0, unknown: 1 },
    gitUnchanged: true, canResume: false, provesEffectExecution: false, applicationAvailable: false,
  };
}
export function classificationPage(): ReviewClassificationPage {
  return {
    request, readId, manifestDigest: digest, after: 0, totalEntries: 1,
    entries: [{ path: change().path, kind: "unknown", target: file(), retained: null }],
    nextAfter: null, canResume: false, provesEffectExecution: false, applicationAvailable: false,
  };
}
export function read(kind: ReviewReadView["kind"] = "open"): ReviewReadView {
  return {
    request, readId, kind, revision: 2, phase: "complete", inFlight: false,
    stopRequested: false, errorCode: null, applicationAvailable: false,
    result: kind === "open"
      ? { kind, summary: { receipt: receipt(), currentInputsAvailable: false, ownerAvailable: false, applicationAvailable: false } }
      : kind === "classify" ? { kind, summary: classification() }
        : { kind, inspection: {
          receipt: receipt("planned"), plannedStreamsAuthenticated: false, ownerAvailable: false,
          blobs: [
            { reference: { hash: "1".repeat(64), size: 10 }, status: "verified" },
            { reference: { hash: "2".repeat(64), size: 20 }, status: "missing" },
          ],
        } },
  };
}
