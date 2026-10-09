import type { ChatProvider } from "./direct-chat-api";

export interface CheckpointEvidenceRequest {
  projectId: string;
  conversationId: string;
  checkpointCommandId: string;
  expectedDigest: string;
}
interface CheckpointSource {
  epoch: string;
  revision: string;
  lifecycleRevision: string;
  canonicalBodySha256: string;
  canonicalBodyBytes: string;
}
export interface CheckpointEvidence {
  schema: "codeswitchos.continuation-checkpoint.evidence.v1";
  projectId: string;
  conversationId: string;
  checkpointCommandId: string;
  checkpointSchemaVersion: number;
  handoffId: string | null;
  sourceConversationId: string;
  sourceProvider: ChatProvider;
  targetProvider: ChatProvider;
  content: string;
  contentSha256: string;
  recordedOmittedTurns: number;
  recordedOmissions: string[];
  recordedDenials: { commands: boolean; fileWrites: boolean };
  headerSource: CheckpointSource;
  handoffSource: CheckpointSource | null;
  interpretation: "historicalDtoWithLegacyDefaults";
  rawProviderEvidenceAvailable: false;
  executionAvailable: false;
  omissions: string[];
}
export type CheckpointEvidenceObservation = { state: "available"; evidence: CheckpointEvidence }
  | { state: "unavailable"; reason: string };
const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value);
const uuid = (value: unknown) => typeof value === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value)
  && value !== "00000000-0000-0000-0000-000000000000";
const hash = (value: unknown) => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
const counter = (value: unknown) => typeof value === "string" && /^(0|[1-9][0-9]{0,19})$/.test(value);
const source = (value: unknown): value is CheckpointSource => record(value) && uuid(value.epoch) && counter(value.revision)
  && value.revision !== "0" && counter(value.lifecycleRevision) && hash(value.canonicalBodySha256) && counter(value.canonicalBodyBytes);
const provider = (value: unknown) => value === "codex" || value === "claude";
const strings = (value: unknown): value is string[] => Array.isArray(value) && value.every(item => typeof item === "string");
/** Observation validation only. This preview has no Save, resume or admission action. */
export function validateCheckpointEvidence(value: unknown, request: CheckpointEvidenceRequest): CheckpointEvidenceObservation {
  const fail = () => { throw Error("The saved context preview does not match this original checkpoint."); };
  if (!record(value) || new TextEncoder().encode(JSON.stringify(value)).length > 512 * 1024) return fail();
  if (value.state === "unavailable" && typeof value.reason === "string" && value.reason.length > 0 && value.reason.length <= 2048) {
    return { state: "unavailable", reason: value.reason };
  }
  const e = value.evidence;
  if (value.state !== "available" || !record(e) || e.schema !== "codeswitchos.continuation-checkpoint.evidence.v1"
    || !uuid(e.projectId) || !uuid(e.conversationId) || !uuid(e.checkpointCommandId) || !uuid(e.sourceConversationId)
    || e.projectId !== request.projectId || e.conversationId !== request.conversationId || e.checkpointCommandId !== request.checkpointCommandId
    || !hash(e.contentSha256) || e.contentSha256 !== request.expectedDigest || typeof e.content !== "string"
    || new TextEncoder().encode(e.content).length > 96 * 1024 || !e.content.length
    || ![0, 1, 2].includes(e.checkpointSchemaVersion as number) || !provider(e.sourceProvider) || !provider(e.targetProvider)
    || !Number.isSafeInteger(e.recordedOmittedTurns) || (e.recordedOmittedTurns as number) < 0
    || !strings(e.recordedOmissions) || !strings(e.omissions) || !record(e.recordedDenials)
    || typeof e.recordedDenials.commands !== "boolean" || typeof e.recordedDenials.fileWrites !== "boolean"
    || !source(e.headerSource) || e.interpretation !== "historicalDtoWithLegacyDefaults"
    || e.executionAvailable !== false || e.rawProviderEvidenceAvailable !== false) return fail();
  if (e.checkpointSchemaVersion === 2) {
    if (!uuid(e.handoffId) || !source(e.handoffSource) || e.handoffSource.epoch !== e.headerSource.epoch
      || e.handoffSource.lifecycleRevision !== e.headerSource.lifecycleRevision) return fail();
  } else if (e.handoffId !== null || e.handoffSource !== null) return fail();
  return value as unknown as CheckpointEvidenceObservation;
}
