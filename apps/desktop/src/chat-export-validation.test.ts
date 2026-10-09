import { describe, expect, it } from "vitest";
import type { ChatExportOperation, ChatExportPage } from "@codeswitchos/shared";
import fixture from "../../../docs/fixtures/chat-export-wire-v1.json";
import { acceptExportUpdate, validateChatExportOperation, validateChatExportPage } from "./chat-export-validation";
const ready = () => structuredClone(fixture.ready) as ChatExportOperation;
const saved = () => structuredClone(fixture.saved) as ChatExportOperation;
const validate = (value: ChatExportOperation) => validateChatExportOperation(value, { projectId: fixture.context.projectId, operationId: value.operationId });
function writing(): ChatExportOperation {
  const value = saved(); const { seal: _seal, ...rest } = value as Extract<ChatExportOperation, { phase: "saved" }>;
  return { ...rest, phase: "writing", controlRevision: 3 };
}
describe("native export receipts", () => {
  it("accepts the new evidence format with the frozen original coverage and refuses invented versions", () => {
    const value=ready() as Extract<ChatExportOperation,{phase:"ready"}>;
    value.seal.format="codeswitchos.project-evidence.v2";
    const native={domain:"nativeFileOperation",status:"selected",reason:"Original native observation"};
    value.domainCoverage.push(native);value.seal.domainCoverage.push({...native});
    expect(validate(value)).toBe(value);
    value.seal.format="codeswitchos.project-evidence.v3";
    expect(validate(value)).toBe(value);
    value.seal.format="codeswitchos.project-evidence.v4";
    expect(()=>validate(value)).toThrow();
  });

  it("accepts the shared Rust wire contract without treating metadata as execution authority", () => {
    expect(validate(ready()).phase).toBe("ready"); expect(validate(saved()).phase).toBe("saved");
    const page = structuredClone(fixture.page) as ChatExportPage;
    page.lifecycleGeneration++; // historical operations retain their original generation
    expect(validateChatExportPage(page, { projectId: page.projectId, afterOperationId: null, throughOperationId: null, limit: 8 })).toBe(page);
  });
  it.each(["watermark", "totals", "digest", "coverage", "output"])("rejects mismatched ready %s", kind => {
    const value = ready() as Extract<ChatExportOperation, { phase: "ready" }>;
    if (kind === "watermark") value.seal.throughSequence--;
    if (kind === "totals") value.seal.totals.events++;
    if (kind === "digest") value.seal.evidenceDigest = "c".repeat(64);
    if (kind === "coverage") value.seal.domainCoverage[0].reason = "unapproved coverage";
    if (kind === "output") value.progress.writtenBytes++;
    expect(() => validate(value)).toThrow();
  });
  it("rejects foreign identities, unsafe integers, malformed basenames and inconsistent saved byte counts", () => {
    const value = saved() as Extract<ChatExportOperation, { phase: "saved" }>;
    expect(() => validateChatExportOperation(value, { projectId: "foreign", operationId: value.operationId })).toThrow();
    for (const changed of [
      { ...value, watermark: Number.MAX_SAFE_INTEGER + 1 },
      { ...value, fileName: "../history.tar" },
      { ...value, seal: { ...value.seal, writtenBytes: value.seal.writtenBytes + 1 } },
      { ...value, executionAvailable: true },
    ]) expect(() => validate(changed as ChatExportOperation)).toThrow();
  });
  it("retains independent version floors and rejects changed data at an equal revision", () => {
    const previous = writing();
    expect(acceptExportUpdate(previous, structuredClone(previous))).toBe(true);
    expect(acceptExportUpdate(previous, { ...previous, controlRevision: previous.controlRevision - 1 })).toBe(false);
    expect(acceptExportUpdate(previous, { ...previous, progress: { ...previous.progress, revision: previous.progress.revision - 1 } })).toBe(false);
    expect(() => acceptExportUpdate(previous, { ...previous, progress: { ...previous.progress, evidenceDigest: "c".repeat(64) } })).toThrow();
    expect(() => acceptExportUpdate(previous, { ...previous, fileName: "different.tar" })).toThrow();
    const terminal = saved() as Extract<ChatExportOperation, { phase: "saved" }>;
    expect(() => acceptExportUpdate(terminal, { ...terminal, seal: { ...terminal.seal, manifestSha256: "c".repeat(64) } })).toThrow();
  });
  it("permits native interrupted observation but never regresses it or another terminal phase", () => {
    const previous = writing();
    const interrupted: ChatExportOperation = { ...previous, phase: "interrupted", reason: "Original worker unavailable", partial: true };
    expect(acceptExportUpdate(previous, interrupted)).toBe(true);
    expect(acceptExportUpdate(interrupted, previous)).toBe(false);
    expect(acceptExportUpdate(interrupted, { ...interrupted, reason: "Original core unavailable" })).toBe(true);
    expect(() => acceptExportUpdate(interrupted, { ...interrupted, partial: false })).toThrow();
    expect(acceptExportUpdate(interrupted, saved())).toBe(false);
  });
  it("rejects out-of-order or out-of-range discovery and altered page boundaries", () => {
    const page = structuredClone(fixture.page) as ChatExportPage;
    const request = { projectId: page.projectId, afterOperationId: null, throughOperationId: page.throughOperationId, limit: 8 };
    expect(() => validateChatExportPage({ ...page, operations: [...page.operations].reverse() }, request)).toThrow();
    expect(() => validateChatExportPage({ ...page, nextOperationId: null }, request)).toThrow();
    expect(() => validateChatExportPage({ ...page, throughOperationId: null }, request)).toThrow();
  });
});
