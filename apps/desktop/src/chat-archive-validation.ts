import type {
  ChatArchiveBackfillProgress, ChatArchiveEventRequest, ChatArchivePage, ChatArchivePageRequest,
  ChatEvidenceData, ChatEvidenceEvent, ChatEvidenceIdentity, ChatEvidenceReadResult,
  ChatEvidenceSearchRequest, ChatEvidenceSearchResult, ChatRawEvidence,
} from "@codeswitchos/shared";

const ERROR = "Saved chat evidence is inconsistent or belongs to another selection. Read it again.";
function requireValue(condition: unknown): asserts condition { if (!condition) throw new Error(ERROR); }
const integer = (value: unknown): value is number => Number.isSafeInteger(value) && (value as number) >= 0;
const uuid = (value: unknown): value is string => typeof value === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value) && value !== "00000000-0000-0000-0000-000000000000";
const hash = (value: unknown) => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
const text = (value: unknown, bytes = 1048576): value is string => typeof value === "string" && new TextEncoder().encode(value).length <= bytes;
function object(value: unknown): asserts value is Record<string, unknown> { requireValue(value !== null && typeof value === "object" && !Array.isArray(value)); }
function texts(value: unknown, limit = 256) { requireValue(Array.isArray(value) && value.length <= limit && value.every(item => text(item))); }
export const chatEvidenceKinds = ["userMessage", "assistantMessage", "providerObservation", "providerCommandResult", "fileObservation", "turnStatus", "checkpointReference", "historicalSnapshot", "nativeTransportBatch"] as const;
function kind(value: unknown) { requireValue(chatEvidenceKinds.includes(value as typeof chatEvidenceKinds[number])); }

function identity(value: ChatEvidenceIdentity, projectId: string, conversationId?: string | null) {
  object(value);
  requireValue(value.projectId === projectId && uuid(value.projectId) && uuid(value.conversationId) && uuid(value.turnId) && uuid(value.originatingRequestId));
  requireValue(!conversationId || value.conversationId === conversationId);
  requireValue(value.provider === "codex" || value.provider === "claude");
  for (const item of [value.runId, value.admissionId]) requireValue(item === null || uuid(item));
  for (const item of [value.nativeSessionId, value.accountBinding, value.runtimeVersion, value.runtimeFingerprint, value.requestedModel, value.effectiveModel, value.requestedEffort, value.effectiveEffort]) requireValue(item === null || text(item, 65536));
}
function raw(value: ChatRawEvidence) {
  object(value);
  if (value.status === "captured") {
    object(value.blob);
    requireValue(hash(value.blob.hash) && integer(value.blob.size) && value.blob.size <= 67108864 && typeof value.redacted === "boolean" && value.redaction_version === 1);
  } else requireValue((value.status === "omitted" || value.status === "unavailable") && text(value.reason));
}
function data(value: ChatEvidenceData) {
  object(value); kind(value.kind);
  switch (value.kind) {
    case "nativeTransportBatch": {
      const observation = value.observation; object(observation);
      requireValue(observation.format === 1 && integer(observation.batchSequence) && observation.batchSequence > 0 && hash(observation.batchDigest));
      for (const stream of [observation.stdout, observation.stderr]) {
        object(stream); requireValue(integer(stream.bytes) && integer(stream.chunks) && hash(stream.digest) && (stream.bytes === 0 || stream.chunks > 0));
      }
      requireValue(observation.stdout.bytes + observation.stderr.bytes <= 2 * 1024 * 1024 && observation.stdout.chunks + observation.stderr.chunks <= 65536);
      requireValue(typeof observation.exitObserved === "boolean" && (observation.exitCode === null || (integer(observation.exitCode) && observation.exitCode <= 2147483647)) && (observation.exitSignal === null || (integer(observation.exitSignal) && observation.exitSignal > 0 && observation.exitSignal <= 2147483647)));
      requireValue((observation.exitCode === null || observation.exitSignal === null) && (observation.exitObserved || (observation.exitCode === null && observation.exitSignal === null)));
      object(observation.cleanup);
      requireValue(["pending", "failed", "drained"].includes(observation.cleanup.state));
      if (observation.cleanup.state === "drained") for (const flag of [observation.cleanup.streamComplete, observation.cleanup.captureComplete, observation.cleanup.cancelled, observation.cleanup.timedOut]) requireValue(typeof flag === "boolean");
      break;
    }
    case "userMessage": requireValue(text(value.text)); break;
    case "assistantMessage": requireValue(text(value.text) && typeof value.complete === "boolean"); break;
    case "providerObservation": requireValue(text(value.name) && text(value.summary)); break;
    case "providerCommandResult": requireValue(text(value.command) && text(value.output) && (value.exit_code === null || (Number.isSafeInteger(value.exit_code) && value.exit_code >= -2147483648 && value.exit_code <= 2147483647))); break;
    case "fileObservation": requireValue(text(value.summary)); texts(value.paths); break;
    case "turnStatus": requireValue(text(value.phase) && (value.detail === null || text(value.detail))); break;
    case "checkpointReference": requireValue(text(value.reference)); break;
    case "historicalSnapshot": {
      const source = value.source; object(source);
      requireValue(text(value.text) && text(value.entry_kind) && source.projectionKey === "desktop.direct-chat-journal.v1" && text(source.commandId) && integer(source.revision) && source.revision > 0 && hash(source.snapshotSha256) && hash(source.entrySha256));
      for (const item of [source.conversationIndex, source.turnIndex, source.entryIndex]) requireValue(integer(item));
      requireValue(source.legacyEventSequence === null || integer(source.legacyEventSequence)); texts(source.omissions); break;
    }
  }
}
export function validateChatEvidenceEvent(value: ChatEvidenceEvent, request: { projectId: string; conversationId?: string | null }) {
  object(value);
  requireValue((value.format === 1 || value.format === 2) && uuid(value.commandId) && uuid(value.eventId) && uuid(value.coreInstance) && integer(value.coreGeneration) && integer(value.conversationSequence) && value.conversationSequence > 0);
  requireValue(text(value.recordedAt, 128) && Number.isFinite(Date.parse(value.recordedAt)) && (value.sourceEventId === null || text(value.sourceEventId)) && typeof value.normalizedRedacted === "boolean");
  identity(value.identity, request.projectId, request.conversationId); data(value.data); raw(value.raw);
  requireValue(value.data.kind === "nativeTransportBatch" ? value.format === 2 && value.raw.status === "omitted" : value.format === 1);
  return value;
}
export function validateChatEvidenceSearch(value: ChatEvidenceSearchResult, request: ChatEvidenceSearchRequest) {
  object(value);
  requireValue(value.projectId === request.projectId && integer(value.lifecycleGeneration) && value.executionAvailable === false && typeof value.hasMore === "boolean" && Array.isArray(value.matches) && value.matches.length <= request.limit);
  const seen = new Set<string>();
  for (const hit of value.matches) {
    object(hit); identity(hit.identity, request.projectId, request.conversationId); kind(hit.kind); raw(hit.raw); texts(hit.omissions);
    requireValue(uuid(hit.commandId) && uuid(hit.eventId) && integer(hit.conversationSequence) && hit.conversationSequence > 0 && text(hit.preview, 2048) && typeof hit.previewTruncated === "boolean" && typeof hit.normalizedRedacted === "boolean" && text(hit.recordedAt, 128) && Number.isFinite(Date.parse(hit.recordedAt)));
    requireValue((request.provider === null || hit.identity.provider === request.provider) && (request.kind === null || hit.kind === request.kind));
    requireValue(!seen.has(hit.eventId)); seen.add(hit.eventId);
  }
  return value;
}
export function validateChatEvidenceRead(value: ChatEvidenceReadResult, request: ChatArchiveEventRequest) {
  object(value);
  requireValue(value.projectId === request.projectId && integer(value.lifecycleGeneration) && value.executionAvailable === false);
  validateChatEvidenceEvent(value.event, request);
  requireValue(value.event.commandId === request.commandId && value.event.eventId === request.eventId);
  return value;
}
export function validateChatArchivePage(value: ChatArchivePage, request: ChatArchivePageRequest) {
  object(value);
  requireValue(value.executionAvailable === false && typeof value.hasMore === "boolean" && Array.isArray(value.batches) && value.batches.length <= request.limit);
  requireValue(value.throughRevision === null || integer(value.throughRevision));
  requireValue(request.throughRevision === null || value.throughRevision === request.throughRevision);
  let previous = request.afterRevision ?? 0; let lastSequence = 0;
  const seen = new Set<string>();
  for (const batch of value.batches) {
    object(batch); object(batch.receipt); const receipt = batch.receipt;
    requireValue(receipt.projectId === request.projectId && receipt.conversationId === request.conversationId && uuid(receipt.commandId) && integer(receipt.revision) && receipt.revision > previous && receipt.revision <= (value.throughRevision ?? 0) && hash(receipt.requestDigest) && typeof receipt.duplicate === "boolean");
    requireValue(Array.isArray(batch.events) && batch.events.length > 0 && batch.events.length <= 32 && integer(receipt.firstConversationSequence) && receipt.firstConversationSequence > lastSequence && integer(receipt.lastConversationSequence) && receipt.lastConversationSequence === receipt.firstConversationSequence + batch.events.length - 1);
    batch.events.forEach((event, index) => {
      validateChatEvidenceEvent(event, request);
      requireValue(event.commandId === receipt.commandId && event.conversationSequence === receipt.firstConversationSequence + index && !seen.has(event.eventId)); seen.add(event.eventId);
    });
    previous = receipt.revision; lastSequence = receipt.lastConversationSequence;
  }
  requireValue(value.nextRevision === (value.batches.length ? previous : request.afterRevision));
  requireValue(!value.hasMore || (value.batches.length > 0 && previous < (value.throughRevision ?? 0)));
  return value;
}
export function validateChatBackfill(value: ChatArchiveBackfillProgress | null) {
  if (value === null) return null;
  object(value);
  requireValue(value.format === 1 && value.executionAvailable === false && typeof value.complete === "boolean");
  for (const item of [value.revision, value.throughJournalRevision, value.afterJournalRevision, value.recoveredObservations, value.repeatedSnapshots, value.emptyConversationSnapshots, value.unrepresentedJournalRevisions, value.deletedProjectSnapshotEntries]) requireValue(integer(item));
  requireValue(value.afterJournalRevision <= value.throughJournalRevision);
  if (value.source !== null) {
    object(value.source); requireValue(text(value.source.commandId) && hash(value.source.snapshotSha256) && integer(value.source.revision) && value.source.revision > value.afterJournalRevision && value.source.revision <= value.throughJournalRevision);
    for (const item of [value.source.conversation, value.source.turn, value.source.entry]) requireValue(integer(item));
  }
  return value;
}

export function chatEvidenceText(value: ChatEvidenceData): string {
  switch (value.kind) {
    case "nativeTransportBatch": return `Native output batch ${value.observation.batchSequence}: stdout ${value.observation.stdout.bytes} bytes, stderr ${value.observation.stderr.bytes} bytes. Raw content omitted. Exit code: ${value.observation.exitCode ?? "unavailable"}. Parsed results remain separate.`;
    case "userMessage": case "assistantMessage": case "historicalSnapshot": return value.text;
    case "providerObservation": return `${value.name}\n${value.summary}`;
    case "providerCommandResult": return `${value.command}\nExit code: ${value.exit_code ?? "unavailable"}\n${value.output}`;
    case "fileObservation": return `${value.summary}\n${value.paths.join("\n")}`;
    case "turnStatus": return `${value.phase}${value.detail ? `\n${value.detail}` : ""}`;
    case "checkpointReference": return value.reference;
  }
}
