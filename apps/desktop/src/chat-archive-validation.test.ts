import { describe, expect, it } from "vitest";
import type { ChatArchivePage, ChatEvidenceEvent, ChatEvidenceReadResult, ChatEvidenceSearchRequest, ChatEvidenceSearchResult } from "@codeswitchos/shared";
import fixture from "../../../docs/fixtures/chat-evidence-wire-v1.json";
import { chatEvidenceText, validateChatArchivePage, validateChatBackfill, validateChatEvidenceEvent, validateChatEvidenceRead, validateChatEvidenceSearch } from "./chat-archive-validation";

const exact = () => structuredClone(fixture.readResult) as ChatEvidenceReadResult;
const search = () => structuredClone(fixture.searchResult) as ChatEvidenceSearchResult;
const event = exact().event;
const request = { projectId: event.identity.projectId, conversationId: event.identity.conversationId, commandId: event.commandId, eventId: event.eventId };
const query: ChatEvidenceSearchRequest = { projectId: request.projectId, query: "cargo", conversationId: null, provider: null, kind: null, limit: 20 };
function page(): ChatArchivePage { return { batches: [{ receipt: { projectId: request.projectId, conversationId: request.conversationId, commandId: request.commandId, revision: 1, firstConversationSequence: 1, lastConversationSequence: 1, requestDigest: "a".repeat(64), duplicate: false }, events: [exact().event] }], nextRevision: 1, throughRevision: 2, hasMore: true, executionAvailable: false }; }
const pageRequest = { projectId: request.projectId, conversationId: request.conversationId, afterRevision: null, throughRevision: null, limit: 4 };

describe("canonical chat wire and scope", () => {
  it("reads the Rust golden wire without renaming persisted enum fields or inventing exit success", () => {
    expect(validateChatEvidenceRead(exact(), request).event.data).toEqual({ kind: "providerCommandResult", command: "cargo test", output: "observed output", exit_code: null });
    expect(chatEvidenceText(event.data)).toContain("Exit code: unavailable");
    expect(validateChatEvidenceSearch(search(), query).matches).toHaveLength(1);
    const historical = structuredClone(fixture.historicalEvent) as ChatEvidenceEvent;
    expect(validateChatEvidenceEvent(historical, request).raw.status).toBe("unavailable");
    expect(chatEvidenceText(historical.data)).toBe("Retained historical snapshot.");
  });
  it("rejects foreign or substituted original event identities", () => {
    for (const change of [(v: ChatEvidenceReadResult) => { v.projectId = "foreign"; }, (v: ChatEvidenceReadResult) => { v.event.identity.conversationId = "00000000-0000-0000-0000-000000000099"; }, (v: ChatEvidenceReadResult) => { v.event.commandId = "00000000-0000-0000-0000-000000000099"; }, (v: ChatEvidenceReadResult) => { v.event.eventId = "00000000-0000-0000-0000-000000000099"; }]) {
      const value = exact(); change(value); expect(() => validateChatEvidenceRead(value, request)).toThrow();
    }
  });
  it("rejects search hits outside filters, duplicates, and oversized previews", () => {
    expect(() => validateChatEvidenceSearch(search(), { ...query, provider: "claude" })).toThrow();
    expect(() => validateChatEvidenceSearch(search(), { ...query, kind: "userMessage" })).toThrow();
    const duplicate = search(); duplicate.matches.push(duplicate.matches[0]); expect(() => validateChatEvidenceSearch(duplicate, query)).toThrow();
    const oversized = search(); oversized.matches[0].preview = "雪".repeat(683); expect(() => validateChatEvidenceSearch(oversized, query)).toThrow();
    const execution = { ...search(), executionAvailable: true } as unknown as ChatEvidenceSearchResult; expect(() => validateChatEvidenceSearch(execution, query)).toThrow();
  });
  it("validates frozen page watermarks and per-event receipt sequence", () => {
    expect(validateChatArchivePage(page(), pageRequest).hasMore).toBe(true);
    expect(() => validateChatArchivePage(page(), { ...pageRequest, throughRevision: 3 })).toThrow();
    expect(() => validateChatArchivePage(page(), { ...pageRequest, afterRevision: 1 })).toThrow();
    const broken = page(); broken.batches[0].events[0].conversationSequence = 2; expect(() => validateChatArchivePage(broken, pageRequest)).toThrow();
    const foreign = page(); foreign.batches[0].events[0].identity.projectId = "00000000-0000-0000-0000-000000000099"; expect(() => validateChatArchivePage(foreign, pageRequest)).toThrow();
    const missing = page(); missing.batches = []; missing.nextRevision = null; expect(() => validateChatArchivePage(missing, pageRequest)).toThrow();
  });
  it("rejects a fabricated recovery cursor or execution-capable recovery response", () => {
    const progress = { format: 1 as const, revision: 1, throughJournalRevision: 4, afterJournalRevision: 2, source: null, recoveredObservations: 3, repeatedSnapshots: 1, emptyConversationSnapshots: 0, unrepresentedJournalRevisions: 0, deletedProjectSnapshotEntries: 0, complete: false, executionAvailable: false as const };
    expect(validateChatBackfill(progress)).toEqual(progress);
    expect(() => validateChatBackfill({ ...progress, afterJournalRevision: 5 })).toThrow();
    expect(() => validateChatBackfill({ ...progress, source: { commandId: "old", revision: 1, snapshotSha256: "a".repeat(64), conversation: 0, turn: 0, entry: 0 } })).toThrow();
  });
});


it("reads native format 2 with explicit omissions and refuses format or native outcome substitution", () => {
  const native = exact().event;
  native.format = 2;
  native.raw = { status: "omitted", reason: "Raw native transport content is omitted." };
  native.data = { kind: "nativeTransportBatch", observation: {
    format: 1, batchSequence: 1, batchDigest: "a".repeat(64),
    stdout: { bytes: 7, chunks: 1, digest: "b".repeat(64) }, stderr: { bytes: 0, chunks: 0, digest: "c".repeat(64) },
    exitObserved: true, exitCode: null, exitSignal: null,
    cleanup: { state: "drained", streamComplete: true, captureComplete: true, cancelled: true, timedOut: false },
  } };
  expect(validateChatEvidenceEvent(native, request)).toEqual(native);
  expect(chatEvidenceText(native.data)).toContain("Exit code: unavailable");
  for (const mutate of [
    (v: ChatEvidenceEvent) => { v.format = 1; },
    (v: ChatEvidenceEvent) => { v.raw = { status: "unavailable", reason: "missing" }; },
    (v: ChatEvidenceEvent) => { if (v.data.kind === "nativeTransportBatch") v.data.observation.exitCode = -1; },
    (v: ChatEvidenceEvent) => { if (v.data.kind === "nativeTransportBatch") { v.data.observation.exitCode = 0; v.data.observation.exitObserved = false; } },
    (v: ChatEvidenceEvent) => { if (v.data.kind === "nativeTransportBatch") { v.data.observation.exitCode = 0; v.data.observation.exitSignal = 9; } },
    (v: ChatEvidenceEvent) => { if (v.data.kind === "nativeTransportBatch") v.data.observation.stdout.bytes = 2097153; },
  ]) { const bad = structuredClone(native); mutate(bad); expect(() => validateChatEvidenceEvent(bad, request)).toThrow(); }
  const old = exact().event; old.format = 2; expect(() => validateChatEvidenceEvent(old, request)).toThrow();
});
