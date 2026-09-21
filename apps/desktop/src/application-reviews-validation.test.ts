import { describe, expect, it } from "vitest";
import {
  acceptNewerReceipt, newReviewRequest, validateClassificationPage, validateReviewHistory,
  validateReviewLookup, validateReviewOperation, validateReviewPage, validateReviewRead,
  validateReviewReceipt,
} from "./application-reviews-validation";
import {
  candidate, change, classification, classificationPage, digest, history, operation,
  page, read, readId, receipt, request,
} from "./application-reviews-test-fixtures";
import { id } from "./integration-candidates-test-fixtures";

// Synthetic states test rejection and controller contracts. Actual native serde
// outputs are verified separately and are not replaced by these constructors.
function mutate(value: unknown, path: string, replacement: unknown): unknown {
  const cloned = structuredClone(value);
  let target = cloned as Record<string, unknown>;
  const parts = path.split(".");
  for (const key of parts.slice(0, -1)) target = target[key] as Record<string, unknown>;
  target[parts.at(-1)!] = replacement;
  return cloned;
}
describe("saved review identity and durable phase validation", () => {
  it("derives only exact candidate pins and rejects a conflict candidate", () => {
    expect(newReviewRequest(candidate, request.commandId)).toEqual(request);
    const conflict = structuredClone(candidate);
    conflict.record.outcome = "conflicts";
    expect(() => newReviewRequest(conflict, request.commandId)).toThrow();
  });
  it.each([
    ["phase revision mismatch", "revision", 2],
    ["changed candidate", "request.candidateId", id(990)],
    ["wrong original command source", "source.commandId", `application-review:${id(990)}:3`],
    ["unsafe event sequence", "source.eventSequence", Number.MAX_SAFE_INTEGER + 1],
    ["null Ready manifest", "manifestDigest", null],
    ["excessive delta union", "changeCount", 100_001],
    ["excessive before bytes", "beforeImageBytes", 268_435_457],
    ["excessive retained attributes", "beforeXattrBytes", 67_108_865],
    ["invented application permission", "applicationAvailable", true],
    ["unexpected field", "consent", true],
  ])("rejects %s", (_name, path, replacement) => {
    expect(() => validateReviewReceipt(mutate(receipt(), path as string, replacement), request)).toThrow();
  });
  it("retains the newer original receipt and rejects changed immutable planned facts", () => {
    const ready = receipt(), planned = receipt("planned");
    expect(acceptNewerReceipt(ready, planned)).toEqual(ready);
    expect(acceptNewerReceipt(planned, ready)).toEqual(ready);
    expect(acceptNewerReceipt(ready, { ...ready, duplicate: true })?.duplicate).toBe(true);
    expect(() => acceptNewerReceipt(planned, { ...ready, changeCount: 2 })).toThrow();
    expect(() => acceptNewerReceipt(ready, { ...ready, source: { ...ready.source, eventId: id(999) } })).toThrow();
  });
  it.each([
    ["Ready without receipt", { phase: "ready", inFlight: false, ownerRetained: false }],
    ["Ready with incomplete receipt", { phase: "ready", inFlight: false, ownerRetained: false, receipt: receipt("planned") }],
    ["terminal owner resurrection", { phase: "stopped", inFlight: false, ownerRetained: true }],
    ["retry while working", { retryAvailable: true }],
    ["retry after Stop", { phase: "persistencePending", inFlight: false, retryAvailable: true, stopRequested: true }],
  ])("rejects impossible operation: %s", (_name, patch) => {
    expect(() => validateReviewOperation({ ...operation(), ...(patch as object) }, request)).toThrow();
  });
  it("accepts a sampled local state older than an authenticated newer receipt", () => {
    const value = {
      request, attempt: "inFlight", operation: operation(request, { receipt: receipt("planned") }), receipt: receipt(),
    };
    expect(validateReviewLookup(value, request).receipt?.phase).toBe("ready");
    expect(() => validateReviewLookup({ ...value, receipt: receipt("intent") }, request)).toThrow();
    expect(() => validateReviewLookup({ ...value, attempt: "unseen" }, request)).toThrow();
  });
});
describe("saved review read and metadata bounds", () => {
  it.each([
    ["wrong observation", "readId", id(999)],
    ["wrong read kind", "kind", "inspect"],
    ["in-flight completed result", "inFlight", true],
    ["missing completed result", "result", null],
    ["reconstructed owner", "result.summary.ownerAvailable", true],
    ["substituted manifest", "result.summary.receipt.manifestDigest", "1".repeat(64)],
  ])("rejects read %s", (_name, path, replacement) => {
    expect(() => validateReviewRead(mutate(read(), path as string, replacement), { request, readId }, "open", digest)).toThrow();
  });
  it("preserves exact decimal u64 identity and Unicode paths without normalization", () => {
    const result = validateReviewPage(page(), { request, manifestDigest: digest, after: 0 }, receipt());
    expect(result.changes[0].before?.identity).toEqual({ device: "18446744073709551615", inode: "9007199254740993" });
    expect(result.changes[0].path).toBe(change().path);
  });
  it.each([
    ["rounded inode", "changes.0.before.identity.inode", 9_007_199_254_740_993],
    ["leading zero inode", "changes.0.before.identity.inode", "01"],
    ["oversized u64", "changes.0.before.identity.device", "18446744073709551616"],
    ["wrong original revision", "request.expectedRevision", 2],
    ["wrong manifest", "manifestDigest", "0".repeat(64)],
    ["wrong total", "totalChanges", 2],
    ["unsupported page cursor", "after", 1],
    ["spurious next page", "nextAfter", 128],
    ["path traversal", "changes.0.path", "src/../secret"],
    ["reserved Git path", "changes.0.path", ".git/config"],
    ["oversized fingerprint", "changes.0.before.fingerprint.bytes", 33_554_433],
    ["mode disagrees with fingerprint", "changes.0.before.mode", 0o755],
    ["wrong executable mapping", "changes.0.installedMode", 0o755],
    ["impossible ancestor depth", "changes.0.originalParentDepth", 2],
    ["wrong retained ordinal", "changes.0.retainedName", change(1).retainedName],
    ["attribute image length mismatch", "changes.0.before.callerAccessibleXattrs.encodedBytes", 1],
    ["raw attribute injection", "changes.0.before.callerAccessibleXattrs.values", []],
  ])("rejects metadata %s", (_name, path, replacement) => {
    expect(() => validateReviewPage(mutate(page(), path as string, replacement), { request, manifestDigest: digest, after: 0 }, receipt())).toThrow();
  });
  it("enforces complete page cardinality and UTF-8 path order across pages", () => {
    const first = page();
    first.totalChanges = 129;
    first.changes = Array.from({ length: 128 }, (_, index) => change(index));
    first.nextAfter = 128;
    const saved = { ...receipt(), changeCount: 129 };
    const request0 = { request, manifestDigest: digest, after: 0 };
    validateReviewPage(first, request0, saved);
    const second = { ...first, after: 128, changes: [change(128)], nextAfter: null };
    validateReviewPage(second, { ...request0, after: 128 }, saved, first.changes[127].path);
    expect(() => validateReviewPage(second, { ...request0, after: 128 }, saved, second.changes[0].path)).toThrow();
    first.changes.pop();
    expect(() => validateReviewPage(first, request0, saved)).toThrow();
  });
});
describe("classification and durable discovery stay data only", () => {
  it("accepts the complete native safe-integer timestamp range without rounding", () => {
    const value = mutate(read("classify"), "result.summary.completedAtUnixMs", Number.MAX_SAFE_INTEGER);
    const result = validateReviewRead(value, { request, readId }, "classify", digest);
    expect(result.result?.kind === "classify" && result.result.summary.completedAtUnixMs).toBe(Number.MAX_SAFE_INTEGER);
    expect(() => validateReviewRead(
      mutate(value, "result.summary.completedAtUnixMs", Number.MAX_SAFE_INTEGER + 1),
      { request, readId }, "classify", digest,
    )).toThrow();
  });
  it("retains Unknown without effect or resume permission", () => {
    const summary = classification();
    const value = validateClassificationPage(classificationPage(), { request, readId, manifestDigest: digest, after: 0 }, summary);
    expect(value.entries[0].kind).toBe("unknown");
    expect(value.canResume).toBe(false);
    expect(value.provesEffectExecution).toBe(false);
    expect(() => validateClassificationPage({ ...value, canResume: true }, { request, readId, manifestDigest: digest, after: 0 }, summary)).toThrow();
    expect(() => validateClassificationPage({ ...value, readId: id(999) }, { request, readId, manifestDigest: digest, after: 0 }, summary)).toThrow();
  });
  it("rejects mismatched classification totals and per-page kind counts", () => {
    const view = read("classify");
    expect(() => validateReviewRead(mutate(view, "result.summary.counts.before", 1), { request, readId }, "classify", digest)).toThrow();
    const value = classificationPage();
    value.entries[0].kind = "after";
    expect(() => validateClassificationPage(value, { request, readId, manifestDigest: digest, after: 0 }, classification())).toThrow();
  });
  it("preserves unreadable history issues and exact saved requests", () => {
    const value = history();
    value.entries.push({ commandId: null, receipt: null, issue: "malformedKey" });
    value.scannedKeys = 2;
    expect(validateReviewHistory(value, { projectId: request.projectId, cursorToken: null, limit: 16 })).toEqual(value);
    expect(() => validateReviewHistory(mutate(value, "entries.1.receipt", receipt()), { projectId: request.projectId, cursorToken: null, limit: 16 })).toThrow();
    expect(() => validateReviewHistory({ ...value, projectId: id(999) }, { projectId: request.projectId, cursorToken: null, limit: 16 })).toThrow();
    expect(() => validateReviewHistory({ ...value, nonAtomic: false }, { projectId: request.projectId, cursorToken: null, limit: 16 })).toThrow();
  });
});
