import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { createHash } from "node:crypto";
import { describe, expect, it } from "vitest";
import type { WorkerToolScopeContextRequest, WorkerToolScopeHistoryRequest } from "@codeswitchos/shared";
import {
  sameToolScopeReceipt, validateToolScopeContext, validateToolScopeHistory, validateToolScopeLookup,
  validateToolScopeReceipt, validateToolScopeRequest, validateToolScopeStatus,
} from "./worker-tool-scope-validation";

// Deliberately unset until the actual encrypted native producer succeeds.
// No fixture file or successful source claim exists in this source-only draft.
const producerSha256: string | null = "c5a6d39ad11a48ddc6d340f1f00c1d85736cbc1640a3a8734a05022ba0e28fdc";
const sourceTest = "worker_tool_scope::tests::encrypted_scope_journey_exports_actual_native_wire";
const names = ["initialContext", "save", "saveStatus", "savedContext", "replace", "replacedContext", "ineligibleContext", "revoke", "revokedContext", "historyFirst", "historySecond", "historicalReceiptAfterRestart", "conflictingReceiptAfterRestart", "conflictStatus", "absentReceipt"];
function fixture() {
  expect(producerSha256, "The original successful native wire must be copied and pinned before this suite runs.").not.toBeNull();
  const bytes = readFileSync(resolve(process.cwd(), "src/__fixtures__/worker-tool-scope-wire.json"));
  expect(createHash("sha256").update(bytes).digest("hex")).toBe(producerSha256);
  const envelope = JSON.parse(bytes.toString("utf8")) as { schemaVersion: number; sourceTest: string;
    provenance: { kind: string; productionQualified: boolean; executionAvailable: boolean };
    cases: { name: string; kind: string; request: unknown; response: unknown }[] };
  expect(envelope.schemaVersion).toBe(1); expect(envelope.sourceTest).toBe(sourceTest);
  expect(envelope.provenance).toEqual({ kind: "encrypted-core-native-tool-scope-test", productionQualified: false, executionAvailable: false });
  expect(envelope.cases.map(sample => sample.name)).toEqual(names);
  const sample = (name: string) => { const found = envelope.cases.find(item => item.name === name); if (!found) throw new Error(name); return found; };
  return { envelope, sample };
}

describe("worker tool scope original Rust wire", () => {
  it("consumes every original native case byte-for-byte through the strict boundary", () => {
    const { envelope, sample } = fixture(), first = sample("initialContext");
    const original = validateToolScopeContext(first.response, first.request as WorkerToolScopeContextRequest);
    for (const entry of envelope.cases) {
      switch (entry.kind) {
        case "context": validateToolScopeContext(entry.response, entry.request as WorkerToolScopeContextRequest); break;
        case "mutation": validateToolScopeReceipt(entry.response, validateToolScopeRequest(entry.request)); break;
        case "status": validateToolScopeStatus(entry.response, validateToolScopeRequest(entry.request)); break;
        case "lookup": validateToolScopeLookup(entry.response, validateToolScopeRequest(entry.request)); break;
        case "history": validateToolScopeHistory(entry.response, entry.request as WorkerToolScopeHistoryRequest, original.identity); break;
        default: throw new Error(`Unknown producer case ${entry.kind}`);
      }
    }
    expect(original.current).toBeNull(); expect(original.binding).not.toBeNull();
    expect(original.assignmentTitle.length).toBeGreaterThan(0);
    expect(original.identity.snapshotId).toMatch(/^[0-9a-f]{64}$/);
  });
  it("preserves replaced revoked and paged original evidence without qualification", () => {
    const { sample } = fixture(), first = sample("initialContext");
    const original = validateToolScopeContext(first.response, first.request as WorkerToolScopeContextRequest);
    const saved = validateToolScopeReceipt(sample("save").response), replaced = validateToolScopeReceipt(sample("replace").response), revoked = validateToolScopeReceipt(sample("revoke").response);
    expect([saved.record.revision, replaced.record.revision, revoked.record.revision]).toEqual([1, 2, 3]);
    expect(revoked.record.state).toBe("revoked");
    const stale = sample("ineligibleContext"), context = validateToolScopeContext(stale.response, stale.request as WorkerToolScopeContextRequest);
    expect(context.identity).toEqual(original.identity); expect(context.binding).toBeNull();
    expect(context.saveAvailable).toBe(false); expect(context.revokeAvailable).toBe(true);
    expect(context.executionAvailable).toBe(false); expect(context.qualificationAvailable).toBe(false);
    const one = sample("historyFirst"), two = sample("historySecond");
    const page1 = validateToolScopeHistory(one.response, one.request as WorkerToolScopeHistoryRequest, original.identity);
    const page2 = validateToolScopeHistory(two.response, two.request as WorkerToolScopeHistoryRequest, original.identity);
    expect(page2.request.after).toBe(page1.nextCursor); expect(page2.nextCursor).toBeNull();
    const receipts = [...page1.items, ...page2.items]; expect(receipts.map(item => item.record.revision)).toEqual([1, 2, 3]);
    expect(receipts.every((item, index) => sameToolScopeReceipt(item, [saved, replaced, revoked][index]))).toBe(true);
  });
  it("keeps restart historical acknowledgment conflict and absence distinct", () => {
    const { sample } = fixture(), saved = validateToolScopeReceipt(sample("save").response);
    const history = sample("historicalReceiptAfterRestart"), lookup = validateToolScopeLookup(history.response, validateToolScopeRequest(history.request));
    expect(lookup.receipt?.duplicate).toBe(true); expect(lookup.conflict).toBeNull(); expect(lookup.inFlight).toBe(false);
    expect(sameToolScopeReceipt(lookup.receipt!, saved)).toBe(true);
    const clash = sample("conflictingReceiptAfterRestart"), conflict = validateToolScopeLookup(clash.response, validateToolScopeRequest(clash.request));
    expect(conflict.receipt).toBeNull(); expect(sameToolScopeReceipt(conflict.conflict!, saved)).toBe(true);
    const state = sample("conflictStatus"), status = validateToolScopeStatus(state.response, validateToolScopeRequest(state.request));
    expect(status.operation?.conflict).not.toBeNull(); expect(status.operation?.receipt).toBeNull();
    expect(status.operation?.verifiedAbsent).toBe(false); expect(status.operation?.inFlight).toBe(false);
    const missing = sample("absentReceipt"), absent = validateToolScopeLookup(missing.response, validateToolScopeRequest(missing.request));
    expect(absent.receipt).toBeNull(); expect(absent.conflict).toBeNull(); expect(absent.inFlight).toBe(false);
  });
});
