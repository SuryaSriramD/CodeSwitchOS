import type { SkillSaveHistoryCursor, SkillSaveHistoryPage, SkillSaveHistoryRequest, SkillSaveReceipt } from "@codeswitchos/shared";
import { same, validateSkillSave } from "./skills-hub-validation";
function invalid(): never { throw new Error("Saved Skills history is unavailable. No chooser or file write was started."); }
function object(value: unknown, keys: string): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) return invalid();
  const obj = value as Record<string, unknown>, expected = keys.split(" ");
  if (Object.keys(obj).length !== expected.length || expected.some(k => !Object.hasOwn(obj, k))) invalid();
  return obj;
}
function sequence(value: unknown): string {
  if (typeof value !== "string" || !/^(0|[1-9][0-9]{0,18})$/.test(value) || BigInt(value) > 9223372036854775807n) invalid();
  return value as string;
}
function cursor(value: unknown, project: string): SkillSaveHistoryCursor {
  const v = object(value, "projectId afterSequence throughSequence");
  if (v.projectId !== project) invalid();
  return { projectId: project, afterSequence: sequence(v.afterSequence), throughSequence: sequence(v.throughSequence) };
}
export function historyReceipt(value: unknown, project: string): SkillSaveReceipt {
  const obj = value && typeof value === "object" ? value as { request?: unknown } : invalid();
  // The normal exact receipt parser validates every request field before it is
  // used as a locator. A history row never becomes a live save owner.
  const view = validateSkillSave({ request: obj.request, receipt: value, activity: "none" }, obj.request as SkillSaveReceipt["request"]);
  if (!view.receipt || view.request.scope.expectedProjectId !== project) invalid();
  return view.receipt;
}
export function validateSkillSaveHistory(value: unknown, request: SkillSaveHistoryRequest): SkillSaveHistoryPage {
  const v = object(value, "projectId throughSequence nextCursor entries complete executionAvailable");
  if (v.projectId !== request.projectId || v.complete !== false || v.executionAvailable !== false) invalid();
  const through = sequence(v.throughSequence), after = request.cursor?.afterSequence ?? "0";
  if (request.cursor && (request.cursor.projectId !== request.projectId || through !== request.cursor.throughSequence)) invalid();
  if (BigInt(through) < BigInt(after) || !Array.isArray(v.entries) || v.entries.length > 8) invalid();
  let prior = BigInt(after);
  const entries = (v.entries as unknown[]).map(value => {
    const row = object(value, "eventSequence receipt unavailable"), seq = sequence(row.eventSequence);
    if (BigInt(seq) <= prior || BigInt(seq) > BigInt(through) || typeof row.unavailable !== "boolean") invalid();
    prior = BigInt(seq);
    if (row.unavailable !== (row.receipt === null)) invalid();
    return { eventSequence: seq, receipt: row.receipt === null ? null : historyReceipt(row.receipt, request.projectId), unavailable: row.unavailable as boolean };
  });
  const next = v.nextCursor === null ? null : cursor(v.nextCursor, request.projectId);
  if (next && (next.throughSequence !== through || BigInt(next.afterSequence) <= BigInt(after) || BigInt(next.afterSequence) < prior || BigInt(next.afterSequence) >= BigInt(through))) invalid();
  return { projectId: request.projectId, throughSequence: through, nextCursor: next, entries, complete: false, executionAvailable: false };
}
export function acceptHistoryReceipt(value: unknown, prior: SkillSaveReceipt): SkillSaveReceipt {
  if (value === null) throw new Error("The original save receipt is unavailable. No output was reopened.");
  const next = historyReceipt(value, prior.request.scope.expectedProjectId);
  if (!same(next.request, prior.request)) invalid();
  if (next.receiptRevision < prior.receiptRevision) return prior;
  if (prior.stage === "cancelled" && !same(next, prior)) invalid();
  if (next.contentHash !== prior.contentHash || next.fileCount !== prior.fileCount || next.rawBytes !== prior.rawBytes || next.contentBytes !== prior.contentBytes ||
      (prior.fileName !== null && next.fileName !== prior.fileName) ||
      (next.receiptRevision === prior.receiptRevision && !same(next, prior))) invalid();
  return next;
}
