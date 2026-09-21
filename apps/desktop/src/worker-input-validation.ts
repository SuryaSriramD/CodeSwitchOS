import type {
  WorkerInputAnswerInput, WorkerInputAnswerReceipt, WorkerInputAnswers,
  WorkerInputQuestion, WorkerInputRequestView, WorkerInputTurnView,
  WorkerTurnStopInput, WorkerTurnStopReceipt, WorkerTurnView,
} from "@codeswitchos/shared";

const bytes = (text: string) => new TextEncoder().encode(text).length;
const uuid = (value: unknown): value is string => typeof value === "string"
  && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value)
  && value !== "00000000-0000-0000-0000-000000000000";
const digest = (value: unknown): value is string => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
const integer = (value: unknown, minimum = 0): value is number => Number.isSafeInteger(value) && Number(value) >= minimum;
const text = (value: unknown, maximum: number): value is string => typeof value === "string"
  && value.length > 0 && bytes(value) <= maximum && !value.includes("\0");
const identifier = (value: unknown): value is string => typeof value === "string" && /^[A-Za-z0-9_.:/-]{1,256}$/.test(value);
const command = (value: unknown): value is string => typeof value === "string" && /^[A-Za-z0-9_.:-]{1,128}$/.test(value);
function requireInput(ok: unknown): asserts ok {
  if (!ok) throw new Error("The native input response could not be verified. Refresh its original status before continuing.");
}
function object(value: unknown): asserts value is Record<string, unknown> {
  requireInput(value !== null && typeof value === "object" && !Array.isArray(value));
}
function shape(value: unknown, keys: string[]): asserts value is Record<string, unknown> {
  object(value);
  requireInput(Object.keys(value).length === keys.length && keys.every(key => Object.hasOwn(value, key)));
}
function question(value: WorkerInputQuestion) {
  shape(value, ["id", "header", "question", "isOther", "isSecret", "options"]);
  requireInput(identifier(value.id) && text(value.header, 256) && text(value.question, 2048)
    && typeof value.isOther === "boolean" && typeof value.isSecret === "boolean");
  if (value.options !== null) {
    requireInput(Array.isArray(value.options) && value.options.length >= 1 && value.options.length <= 8);
    for (const option of value.options) {
      shape(option, ["label", "description"]);
      requireInput(text(option.label, 256) && text(option.description, 1024));
    }
  }
}
export function unavailableInputReason(request: WorkerInputRequestView): string | null {
  if (request.content === "unavailableSensitive") return "This request contains sensitive details and cannot be answered here.";
  if (request.content === "unavailableSize") return "The full request is too large to review here. Answers are unavailable.";
  if (!request.questions || !request.nativeIdentity) return "The original request details are unavailable.";
  if (request.questions.some(item => item.isSecret)) return "Secret input is unsupported. This request cannot be answered here.";
  if (request.questions.some(item => item.options && new Set(item.options.map(option => option.label)).size !== item.options.length))
    return "The request has ambiguous option labels and cannot be answered here.";
  return null;
}
export function validateWorkerInputAnswers(answers: WorkerInputAnswers, questions?: WorkerInputQuestion[]): WorkerInputAnswers {
  object(answers);
  const ids = Object.keys(answers);
  requireInput(ids.length >= 1 && ids.length <= 3 && ids.every(identifier));
  for (const values of Object.values(answers)) {
    requireInput(Array.isArray(values) && values.length >= 1 && values.length <= 8
      && values.every(value => text(value, 2048) && value.trim().length > 0) && new Set(values).size === values.length);
  }
  requireInput(bytes(JSON.stringify(answers)) <= 8192);
  if (questions) {
    requireInput(ids.length === questions.length && questions.every(item => Object.hasOwn(answers, item.id)));
    for (const item of questions) {
      question(item);
      requireInput(!item.isSecret && (!item.options || new Set(item.options.map(option => option.label)).size === item.options.length));
      if (item.options && !item.isOther) requireInput(answers[item.id].every(value => item.options!.some(option => option.label === value)));
    }
  }
  return answers;
}
export function validateWorkerInputAnswer(value: WorkerInputAnswerInput): WorkerInputAnswerInput {
  shape(value, ["commandId", "dispatchId", "inputId", "expectedRevision", "requestDigest", "answers"]);
  requireInput(command(value.commandId) && uuid(value.dispatchId) && uuid(value.inputId)
    && integer(value.expectedRevision, 1) && digest(value.requestDigest));
  validateWorkerInputAnswers(value.answers);
  return value;
}
export function sameWorkerInputAnswer(a: WorkerInputAnswerInput, b: WorkerInputAnswerInput) {
  return a.commandId === b.commandId && a.dispatchId === b.dispatchId && a.inputId === b.inputId
    && a.expectedRevision === b.expectedRevision && a.requestDigest === b.requestDigest
    && JSON.stringify(Object.keys(a.answers).sort().map(id => [id, a.answers[id]]))
      === JSON.stringify(Object.keys(b.answers).sort().map(id => [id, b.answers[id]]));
}
export function validateWorkerInputReceipt(value: WorkerInputAnswerReceipt, expected?: WorkerInputAnswerInput): WorkerInputAnswerReceipt {
  shape(value, ["commandId", "request", "revision", "state", "message"]);
  validateWorkerInputAnswer(value.request);
  requireInput(value.commandId === value.request.commandId && integer(value.revision)
    && ["queued", "applying", "persisted", "written", "rejected", "retryRequired", "reconciliationRequired"].includes(value.state)
    && (value.message === null || text(value.message, 4096)));
  if (["persisted", "written"].includes(value.state)) requireInput(value.revision > value.request.expectedRevision);
  if (["queued", "applying", "rejected", "retryRequired"].includes(value.state)) requireInput(value.revision === 0);
  if (value.state === "reconciliationRequired") requireInput(value.revision === 0 || value.revision > value.request.expectedRevision);
  if (expected) requireInput(sameWorkerInputAnswer(value.request, expected));
  return value;
}
function request(value: WorkerInputRequestView, turn: WorkerInputTurnView) {
  shape(value, ["inputId", "requestDigest", "identityDigest", "profileDigest", "revision", "binding", "nativeIdentity",
    "questions", "content", "deadlineMs", "phase", "answerAvailable", "nativeResolved", "answerCommandId", "answerDigest"]);
  requireInput(uuid(value.inputId) && digest(value.requestDigest) && digest(value.identityDigest) && digest(value.profileDigest)
    && integer(value.revision, 1) && value.revision <= turn.revision && integer(value.deadlineMs, 1)
    && ["fullSafe", "unavailableSensitive", "unavailableSize"].includes(value.content)
    && ["awaitingUser", "intentRecorded", "queued", "written", "resolved", "invalidated", "unknown"].includes(value.phase)
    && typeof value.answerAvailable === "boolean" && typeof value.nativeResolved === "boolean"
    && (value.answerCommandId === null || command(value.answerCommandId)) && (value.answerDigest === null || digest(value.answerDigest)));
  shape(value.binding, ["coreInstance", "coreGeneration", "runId", "actionId", "dispatchId", "authorityDigest"]);
  requireInput(uuid(value.binding.coreInstance) && integer(value.binding.coreGeneration, 1) && digest(value.binding.authorityDigest)
    && value.binding.runId === turn.runId && value.binding.actionId === turn.actionId && value.binding.dispatchId === turn.dispatchId);
  if (value.nativeIdentity !== null) {
    shape(value.nativeIdentity, ["requestId", "nativeSessionId", "nativeTurnId", "itemId"]);
    shape(value.nativeIdentity.requestId, ["kind", "value"]);
    const id = value.nativeIdentity.requestId;
    requireInput(identifier(value.nativeIdentity.nativeSessionId) && identifier(value.nativeIdentity.nativeTurnId) && identifier(value.nativeIdentity.itemId));
    requireInput(id.kind === "text" ? identifier(id.value)
      : id.kind === "number" && typeof id.value === "string" && /^(0|-?[1-9][0-9]{0,18})$/.test(id.value)
        && BigInt(id.value) >= -(2n ** 63n) && BigInt(id.value) <= 2n ** 63n - 1n);
  }
  if (value.content === "fullSafe") {
    requireInput(value.nativeIdentity !== null && Array.isArray(value.questions) && value.questions.length >= 1 && value.questions.length <= 3);
    value.questions.forEach(question);
    requireInput(new Set(value.questions.map(item => item.id)).size === value.questions.length);
  } else requireInput(value.questions === null);
  if (value.answerAvailable) requireInput(turn.live && turn.phase === "running" && value.phase === "awaitingUser"
    && !value.nativeResolved && value.answerCommandId === null && value.answerDigest === null && unavailableInputReason(value) === null);
}
export function workerInputIdentity(turn: WorkerInputTurnView, value: WorkerInputRequestView) {
  return JSON.stringify([turn.projectId, turn.runId, turn.actionId, turn.dispatchId, value.inputId,
    value.requestDigest, value.identityDigest, value.profileDigest, value.binding, value.nativeIdentity,
    value.questions, value.content, value.deadlineMs]);
}
export function validateWorkerInputTurns(value: WorkerInputTurnView[]): WorkerInputTurnView[] {
  requireInput(Array.isArray(value) && value.length <= 16);
  const ids = new Set<string>();
  for (const turn of value) {
    shape(turn, ["dispatchId", "projectId", "runId", "actionId", "revision", "phase", "requests", "commands", "live"]);
    requireInput([turn.dispatchId, turn.projectId, turn.runId, turn.actionId].every(uuid) && !ids.has(turn.dispatchId)
      && integer(turn.revision) && ["running", "stopping", "finished", "retryRequired"].includes(turn.phase)
      && typeof turn.live === "boolean" && Array.isArray(turn.requests) && turn.requests.length <= 8
      && Array.isArray(turn.commands) && turn.commands.length <= 16);
    ids.add(turn.dispatchId);
    turn.requests.forEach(item => request(item, turn));
    requireInput(new Set(turn.requests.map(item => item.inputId)).size === turn.requests.length);
    const commands = new Set<string>();
    for (const receipt of turn.commands) {
      validateWorkerInputReceipt(receipt);
      requireInput(receipt.request.dispatchId === turn.dispatchId && !commands.has(receipt.commandId));
      commands.add(receipt.commandId);
      const original = turn.requests.find(item => item.inputId === receipt.request.inputId);
      if (original) requireInput(original.requestDigest === receipt.request.requestDigest);
    }
  }
  requireInput(bytes(JSON.stringify(value)) <= 8 * 1024 * 1024);
  return value;
}

/** Read only the existing worker-turn fields needed for independent original Stop. */
export function validateInputStopViews(values: WorkerTurnView[]): WorkerTurnView[] {
  requireInput(Array.isArray(values) && values.length <= 64);
  const ids = new Set<string>();
  for (const view of values) {
    object(view);
    requireInput([view.dispatchId, view.projectId, view.runId, view.actionId].every(uuid) && !ids.has(view.dispatchId)
      && integer(view.revision, 1) && typeof view.live === "boolean" && typeof view.stopAvailable === "boolean"
      && Array.isArray(view.stops) && view.stops.length <= 16);
    ids.add(view.dispatchId);
    for (const receipt of view.stops) {
      validateInputStopReceipt(receipt);
      requireInput(receipt.request.dispatchId === view.dispatchId);
    }
  }
  return values;
}
export function validateInputStopReceipt(value: WorkerTurnStopReceipt, expected?: WorkerTurnStopInput): WorkerTurnStopReceipt {
  shape(value, ["request", "state", "cancellationRequested"]);
  shape(value.request, ["commandId", "dispatchId", "expectedRevision"]);
  requireInput(command(value.request.commandId) && uuid(value.request.dispatchId) && integer(value.request.expectedRevision, 1)
    && ["requested", "alreadyEnded", "reconciliationRequired"].includes(value.state)
    && value.cancellationRequested === (value.state === "requested"));
  if (expected) requireInput(value.request.commandId === expected.commandId && value.request.dispatchId === expected.dispatchId
    && value.request.expectedRevision === expected.expectedRevision);
  return value;
}
