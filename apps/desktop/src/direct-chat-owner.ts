import { RetainedDirectPreparation, preparationUuid, validatePreparation, type DirectPreparationIdentity, type DirectPreparationView } from "./direct-chat-preparation";
import { originalProfileAuthorization, profileConsentKey } from "./direct-chat-profile-consent";
import { sameRecall, type RecallSelection } from "./recall";
import type { DirectQuestionEvidenceGroup } from "./direct-async-question-api";
import type { SkillVersionRef } from "@codeswitchos/shared";
import type { ChatExecutionSettings, ChatProvider, DirectChatApi, DirectChatScope, DirectChatStatus, DirectChatTurn, DirectRequestReply } from "./direct-chat-api";
import { validateArchivedOperationView } from "./direct-chat-operation-view";

type PendingMessage = { commandId: string; intentId: string; prompt: string; provider: ChatProvider; parallelEnabled: boolean; settings: ChatExecutionSettings; workingCopyId?:string; selectedSkill?:SkillVersionRef; recall?: RecallSelection };
export type DirectHistoryObservation = { valid: boolean; generation: number };
type State = { preparation: { ready: boolean; stopping: boolean } | null; historyObservation: DirectHistoryObservation; value: DirectChatStatus | null; draft: string; busy: boolean; stopPending: boolean; error: string | null; uncertain: boolean; pending: PendingMessage | null; provider: ChatProvider; parallelEnabled: boolean; selectedSkill:SkillVersionRef|null; recall: RecallSelection | null; settings: ChatExecutionSettings };
const owners = new WeakMap<DirectChatApi, Map<string, DirectChatOwner>>();
const key = (scope: DirectChatScope) => JSON.stringify([scope.projectId, scope.conversationId]);
const defaultSettings = (): ChatExecutionSettings => ({ model: null, effort: null });
const refreshError = "Could not refresh this conversation. Try refreshing again.";
const nativeIdentity = (value: unknown): value is string => typeof value === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(value);
const sameSelectedSkill = (a: SkillVersionRef | null | undefined, b: SkillVersionRef | null | undefined) =>
  !a || !b ? !a && !b : a.namespace === b.namespace && a.name === b.name && a.version === b.version && a.bundleHash === b.bundleHash;
export const sameChatSettings = (a: ChatExecutionSettings | null | undefined, b: ChatExecutionSettings | null | undefined) =>
  (a?.model ?? null) === (b?.model ?? null) && (a?.effort ?? null) === (b?.effort ?? null);
const preferenceKey = (scope: DirectChatScope, provider: ChatProvider) => `codeswitchos.chat-settings.v1:${JSON.stringify([scope.projectId, scope.conversationId, provider])}`;
function loadSettings(scope: DirectChatScope, provider: ChatProvider): ChatExecutionSettings | null {
  try {
    const value = JSON.parse(localStorage.getItem(preferenceKey(scope, provider)) ?? "null");
    if (value && (value.model === null || (typeof value.model === "string" && value.model.length <= 200))
      && (value.effort === null || (typeof value.effort === "string" && value.effort.length <= 100))) return { model: value.model, effort: value.effort };
  } catch { /* A disabled preference store must not block coding. */ }
  return null;
}
function saveSettings(scope: DirectChatScope, provider: ChatProvider, settings: ChatExecutionSettings) {
  try { localStorage.setItem(preferenceKey(scope, provider), JSON.stringify(settings)); } catch { /* Native accepted settings remain durable. */ }
}
export const directChatTurnRunning = (turn: DirectChatTurn | undefined) => !!turn && ["queued", "preparing", "running", "stopping"].includes(turn.phase);
export const directChatPromptTooLong = (prompt: string) => new TextEncoder().encode(prompt.trim()).length > 32 * 1024;

// Older full-transcript observations remain readable during the additive
// migration. Native versioned views are authoritative even when their active
// or requested turn is outside the visible transcript window.
export const directChatActiveTurn = (value: DirectChatStatus | null | undefined) => {
  const view = value?.viewState;
  if (view?.version === 2) return view.active.state === "held" && view.active.request.state === "available" ? view.active.request.turn : undefined;
  return view ? view.activeTurn ?? undefined : value?.conversation?.turns.find(directChatTurnRunning);
};
export const directChatLatestTurn = (value: DirectChatStatus | null | undefined) => {
  const view = value?.viewState;
  if (view?.version === 2) return view.latest.state === "available" ? view.latest.turn ?? undefined : undefined;
  return view ? view.latestTurn ?? undefined : value?.conversation?.turns.at(-1);
};
/** Missing history or a terminal protocol phase cannot settle a retained owner. */
export const directChatOperationBlocked = (value: DirectChatStatus | null | undefined) => {
  const view = value?.viewState;
  return view?.version === 2 ? view.active.state !== "empty" || view.history.state !== "available" || view.latest.state !== "available"
    : !!directChatActiveTurn(value);
};
export const directChatConversationId = (value: DirectChatStatus | null | undefined) => value?.viewState?.conversationId ?? value?.conversation?.id;
// The original unversioned conversation contract omitted provider and decoded
// as Codex. Never infer a provider from the current picker or use this fallback
// for a versioned observation, missing conversation, or conflicting identities.
function originalStopProvider(value: DirectChatStatus | null | undefined): ChatProvider | undefined {
  if (!value || (value.viewState && value.viewState.provider === undefined)) return undefined;
  const providers = [value.viewState?.provider, value.conversation?.provider, value.provider]
    .filter(provider => provider !== undefined);
  if (providers.length === 0) return value.viewState === undefined && value.conversation ? "codex" : undefined;
  const provider = providers[0];
  return (provider === "codex" || provider === "claude") && providers.every(item => item === provider) ? provider : undefined;
}
export const directChatStopTarget = (value: DirectChatStatus | null | undefined) => {
  const view = value?.viewState;
  if (view?.version === 2) return view.active.state === "held" && view.originalControl?.canRequestStop === true
    && view.originalControl.canReply === false && view.originalControl.commandId === view.active.request.commandId
    && view.originalControl.turnId === view.active.request.turnId
    ? { conversationId: view.conversationId, turnId: view.originalControl.turnId } : undefined;
  const turn = directChatActiveTurn(value), conversation = value?.conversation;
  return conversation && turn ? { conversationId: conversation.id, turnId: turn.id } : undefined;
};
export const directChatStopRequested = (value: DirectChatStatus | null | undefined) =>
  value?.viewState?.version === 2 && !!directChatStopTarget(value) && value.viewState.originalControl?.stopRequested === true;
const directChatRequestedTurn = (value: DirectChatStatus, commandId: string) => {
  const view = value.viewState;
  if (view?.version === 2) return view.requested?.state === "available" && view.requested.commandId === commandId ? view.requested.turn : undefined;
  return view ? (view.requestedTurn?.commandId === commandId ? view.requestedTurn : undefined)
    : value.conversation?.turns.find(turn => turn.commandId === commandId);
};
const directChatReplyTurn = (value: DirectChatStatus | null, turnId: string) => {
  // Archived observations carry only the original negative control. A readable
  // provider request never supplies a qualified positive reply capability.
  if (value?.viewState?.version === 2) return undefined;
  const turn = value?.viewState ? directChatActiveTurn(value) : value?.conversation?.turns.find(turn => turn.id === turnId);
  return turn?.id === turnId ? turn : undefined;
};
export const directChatCanReply = (value: DirectChatStatus | null | undefined, turnId: string) =>
  !!value?.conversation && !!directChatReplyTurn(value, turnId);
function historyBinding(value: DirectChatStatus | null): string | null {
  const view = value?.viewState;
  if (view?.version !== 2 || view.history.state !== "available" || !view.history.identity || !view.history.pageSize) return null;
  return JSON.stringify([view.projectId, view.conversationId, view.provider, view.history.identity, view.history.pageSize]);
}
function validateViewState(value: DirectChatStatus) {
  if (value.viewState === undefined) return;
  const view = value.viewState, conversation = value.conversation;
  if (view?.version === 2) { validateArchivedOperationView(value, view); return; }
  if (!view || view.version !== 1 || !conversation || view.projectId !== conversation.projectId
    || view.conversationId !== conversation.id || view.provider !== (conversation.provider ?? value.provider)
    || ["activeTurn", "latestTurn", "requestedTurn"].some(field => !Object.prototype.hasOwnProperty.call(view, field))
    || [view.activeTurn, view.latestTurn, view.requestedTurn].some(turn => turn !== null && (!turn || typeof turn.id !== "string"
      || typeof turn.commandId !== "string" || typeof turn.prompt !== "string" || !Array.isArray(turn.events)))
    || (view.activeTurn !== null && (!directChatTurnRunning(view.activeTurn) || view.latestTurn === null))
    || [view.activeTurn, view.latestTurn, view.requestedTurn].some(turn => turn && conversation.turns.some(visible =>
      visible.id === turn.id && visible.commandId !== turn.commandId))) {
    throw new Error("The conversation operation observation is incomplete or belongs to another scope.");
  }
}

const utf8Length = (text: string) => new TextEncoder().encode(text).length;
const questionText = (value: unknown, bytes: number): value is string => typeof value === "string" && value.length <= bytes && !!value.trim()
  && utf8Length(value) <= bytes && !/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/u.test(value);
const questionId = (value: unknown): value is string => questionText(value, 1024) && !/[\n\t]/u.test(value);
const questionReference = (reference: DirectQuestionEvidenceGroup["rawEvidence"]) =>
  [reference.projectId, reference.conversationId, reference.commandId, reference.eventId];
const questionPairKey = (group: DirectQuestionEvidenceGroup) => JSON.stringify([questionReference(group.rawEvidence), questionReference(group.assistantEvidence)]);
export function snapshotDirectQuestionGroup(value: unknown): DirectQuestionEvidenceGroup | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const group = value as DirectQuestionEvidenceGroup;
  if (group.executionAvailable !== false || typeof group.identity !== "string" || !/^[a-f0-9]{64}$/.test(group.identity)
    || ![group.projectId, group.conversationId, group.turnId, group.originatingRequestId, group.runId, group.nativeThreadId, group.nativeTurnId, group.itemId, group.recordedAt].every(questionId)
    || !Number.isSafeInteger(group.messageSequence) || group.messageSequence < 1
    || !Number.isSafeInteger(group.lifecycleGeneration) || group.lifecycleGeneration < 0
    || !group.workingCopy || group.workingCopy.projectId !== group.projectId
    || ![group.workingCopy.workingCopyId, group.workingCopy.rootGeneration].every(questionId)
    || ![group.rawEvidence, group.assistantEvidence].every(reference => reference && questionReference(reference).every(questionId)
      && reference.projectId === group.projectId && reference.conversationId === group.conversationId)
    || group.rawEvidence.commandId === group.assistantEvidence.commandId
    || !Array.isArray(group.questions) || group.questions.length < 1 || group.questions.length > 3) return null;
  let total = 0;
  for (const question of group.questions) {
    if (!question || !questionText(question.title, 4096) || !(question.options === null || Array.isArray(question.options))) return null;
    if (question.options && (question.options.length > 8 || !Array.from(question.options).every(option => questionText(option, 1000)))) return null;
    total += utf8Length(question.title) + (question.options ?? []).reduce((sum, option) => sum + utf8Length(option), 0);
  }
  if (total > 16 * 1024) return null;
  // Explicit projection freezes the answer target and compares semantically,
  // independently of response property order or later caller mutation.
  return { identity: group.identity, projectId: group.projectId, conversationId: group.conversationId, turnId: group.turnId,
    originatingRequestId: group.originatingRequestId, runId: group.runId, nativeThreadId: group.nativeThreadId,
    nativeTurnId: group.nativeTurnId, itemId: group.itemId, messageSequence: group.messageSequence, recordedAt: group.recordedAt,
    workingCopy: { projectId: group.workingCopy.projectId, workingCopyId: group.workingCopy.workingCopyId, rootGeneration: group.workingCopy.rootGeneration },
    lifecycleGeneration: group.lifecycleGeneration,
    rawEvidence: { projectId: group.rawEvidence.projectId, conversationId: group.rawEvidence.conversationId, commandId: group.rawEvidence.commandId, eventId: group.rawEvidence.eventId },
    assistantEvidence: { projectId: group.assistantEvidence.projectId, conversationId: group.assistantEvidence.conversationId, commandId: group.assistantEvidence.commandId, eventId: group.assistantEvidence.eventId },
    questions: group.questions.map(question => ({ title: question.title, options: question.options === null ? null : [...question.options] })), executionAvailable: false };
}

/** A message receipt and its draft survive navigation; reading status never sends work. */
class DirectChatOwner {
  state: State;
  viewState = { scrollTop: 0, followBottom: true };
  private listeners = new Set<() => void>();
  private reading = false;
  private nativePreparation: RetainedDirectPreparation | null = null;
  private preparationDiscovery = false;
  private acknowledgedStop: { commandId: string; turnId: string } | null = null;
  private generation = 0;
  private connectionReadGeneration = 0;
  private connectionRefreshRequest: { pending: boolean; promise: Promise<void>; resolve: () => void } | null = null;
  private draftRevision = 0;
  private stagedQuestionPairs = new Set<string>();
  private questionStage: { group: DirectQuestionEvidenceGroup; context: string; invalidated: boolean } | null = null;
  private profileSending = false;
  private profileSource: { key: string; project: string; conversation: string; turn: string; command: string;
    reply: DirectChatApi["reply"]; status: DirectChatApi["status"]; stop: DirectChatApi["stop"];
    read: DirectChatApi["status"]; cancel: DirectChatApi["stop"] } | null = null;
  private profileReply: { key: string; commandId: string; response: DirectRequestReply; send: NonNullable<DirectChatApi["reply"]> } | null = null;
  private replies = new Map<string, { commandId: string; response: DirectRequestReply }>();
  constructor(private readonly api: DirectChatApi, private readonly scope: DirectChatScope, private readonly registry: Map<string, DirectChatOwner>) {
    this.state = { preparation: null, historyObservation: { valid: false, generation: 0 }, value: null, draft: "", busy: false, stopPending: false, error: null, uncertain: false, pending: null, provider: "codex", parallelEnabled: false, selectedSkill: null, recall: null,
      settings: loadSettings(scope, "codex") ?? defaultSettings() };
  }
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  snapshot = () => this.state;
  private update(patch: Partial<State>) {
    const busySettled = (this.state.busy || this.state.stopPending)
      && !(patch.busy ?? this.state.busy) && !(patch.stopPending ?? this.state.stopPending);
    if (Object.prototype.hasOwnProperty.call(patch, "draft")) ++this.draftRevision;
    this.state = { ...this.state, ...patch };
    // A scope/eligibility change invalidates an in-flight read even if later
    // observations return to the same copy or state (A → B → A).
    if (this.questionStage && this.questionContext(this.questionStage.group) !== this.questionStage.context) this.questionStage.invalidated = true;
    try { this.listeners.forEach(listener => listener()); }
    finally {
      // A connection observation waits for the original mutation to settle;
      // neither a timeout nor a sign-in callback can release its busy owner.
      if (busySettled && this.connectionRefreshRequest?.pending) void this.refresh();
    }
  }
  private questionContext(group: DirectQuestionEvidenceGroup): string | null {
    const { value, busy, stopPending, pending, uncertain, error, provider } = this.state;
    const conversation = value?.conversation;
    const turn = conversation?.turns.find(turn => turn.id === group.turnId);
    const latest = directChatLatestTurn(value);
    const message = turn?.events.find(event => event.sequence === group.messageSequence && event.kind === "message");
    if (busy || stopPending || pending || uncertain || error || !value?.runtimeAvailable || !value.signedIn || value.error
      || provider !== "codex" || conversation?.provider !== "codex" || !turn || !message
      || this.scope.projectId !== group.projectId || conversation.projectId !== group.projectId || conversation.id !== group.conversationId
      || (this.scope.conversationId !== null && this.scope.conversationId !== group.conversationId)
      || turn.commandId !== group.originatingRequestId || turn.error || latest?.error
      || directChatOperationBlocked(value)
      || [turn, latest].some(turn => turn && (["failed", "interrupted"].includes(turn.phase) || turn.requests?.some(request => request.state === "awaiting")))
      || !conversation.workingCopy || JSON.stringify([conversation.workingCopy.projectId, conversation.workingCopy.workingCopyId, conversation.workingCopy.rootGeneration])
        !== JSON.stringify([group.workingCopy.projectId, group.workingCopy.workingCopyId, group.workingCopy.rootGeneration])) return null;
    return JSON.stringify([conversation.id, provider, [conversation.workingCopy.projectId, conversation.workingCopy.workingCopyId, conversation.workingCopy.rootGeneration], turn.id, turn.commandId, turn.phase, message.sequence, message.text, latest?.id, latest?.phase]);
  }
  /** isCurrent must retain the selected-view epoch and external writer/unsaved-work
   * gates across the await. Native validation is read-only; this never sends work. */
  async stageQuestionAnswer(group: DirectQuestionEvidenceGroup, answers: string[], isCurrent: () => boolean): Promise<boolean> {
    if (!this.api.readAsyncQuestion || this.questionStage) return false;
    const original = snapshotDirectQuestionGroup(group);
    if (!original || !Array.isArray(answers) || answers.length !== original.questions.length
      || !Array.from(answers).every(answer => questionText(answer, 16 * 1024) && answer.length <= 4000)) return false;
    const pairKey = questionPairKey(original);
    const context = this.questionContext(original);
    if (context === null || this.stagedQuestionPairs.has(pairKey) || !isCurrent()) return false;
    const draftRevision = this.draftRevision;
    const addition = original.questions.map((question, index) => `${question.title}\n${answers[index]}`).join("\n\n");
    const draft = this.state.draft + (this.state.draft ? "\n\n" : "") + addition;
    if (utf8Length(draft) > 32 * 1024) return false;
    const attempt = { group: original, context, invalidated: false };
    this.questionStage = attempt;
    try {
      let read: DirectQuestionEvidenceGroup | null;
      try {
        read = snapshotDirectQuestionGroup(await this.api.readAsyncQuestion({ projectId: original.projectId, conversationId: original.conversationId,
          turnId: original.turnId, rawEvidence: { ...original.rawEvidence }, assistantEvidence: { ...original.assistantEvidence }, expectedIdentity: original.identity }));
      } catch { return false; }
      if (!isCurrent() || !read || JSON.stringify(read) !== JSON.stringify(original) || attempt.invalidated || this.draftRevision !== draftRevision
        || this.questionContext(original) !== context || this.stagedQuestionPairs.has(pairKey)) return false;
      // Fence before notifying subscribers: remounts/reentrant callbacks cannot
      // insert the same original pair again, even if the group digest changes.
      this.stagedQuestionPairs.add(pairKey);
      this.update({ draft, error: null });
      return true;
    } finally { if (this.questionStage === attempt) this.questionStage = null; }
  }
  setDraft = (draft: string) => this.update({ draft });
  setProvider = (provider: ChatProvider) => {
    if (this.state.busy || this.state.pending || this.state.uncertain || directChatConversationId(this.state.value) || this.state.provider === provider) return;
    ++this.generation;
    this.update({ historyObservation: this.invalidHistoryObservation(), provider, value: null, error: null, selectedSkill: null, recall: null, settings: loadSettings(this.scope, provider) ?? defaultSettings() });
    void this.refresh();
  };
  setSettings = (settings: ChatExecutionSettings) => {
    if (this.state.busy || this.state.pending || this.state.uncertain || directChatOperationBlocked(this.state.value)) return;
    const frozen = { ...settings };
    saveSettings({ ...this.scope, conversationId: this.state.value?.conversation?.id ?? this.scope.conversationId }, this.state.provider, frozen);
    this.update({ settings: frozen });
  };
  setRecall = (recall: RecallSelection | null) => { if (!this.state.busy && !this.state.pending && !this.state.uncertain && !directChatOperationBlocked(this.state.value)) this.update({ recall: recall ? structuredClone(recall) : null }); };
  setSkill = (selectedSkill:SkillVersionRef|null) => {if(!this.state.busy&&!this.state.pending&&!this.state.uncertain&&!directChatOperationBlocked(this.state.value))this.update({selectedSkill});};
  setParallelEnabled = (parallelEnabled: boolean) => {
    if (!this.state.busy && !this.state.pending && !this.state.uncertain && !directChatOperationBlocked(this.state.value)) this.update({ parallelEnabled });
  };
  private invalidHistoryObservation(): DirectHistoryObservation {
    const current = this.state.historyObservation;
    return current.valid ? { valid: false, generation: current.generation + 1 } : current;
  }
  private accept(value: DirectChatStatus, connectionRefresh = false) {
    try { this.acceptValidated(value, connectionRefresh); }
    catch (error) {
      this.update({ historyObservation: this.invalidHistoryObservation() });
      throw error;
    }
  }
  private acceptValidated(value: DirectChatStatus, connectionRefresh: boolean) {
    validateViewState(value);
    const conversation = value.conversation;
    const expected = directChatConversationId(this.state.value) ?? this.scope.conversationId;
    const observedId = directChatConversationId(value);
    if ((conversation && conversation.projectId !== this.scope.projectId)
      || (value.viewState && value.viewState.projectId !== this.scope.projectId)
      || (observedId && expected && observedId !== expected)) {
      throw new Error("The response belongs to another conversation.");
    }
    const consent = originalProfileAuthorization(value);
    if (consent) {
      const selected = profileConsentKey(consent);
      const prior = originalProfileAuthorization(this.state.value);
      if (this.profileReply && this.profileReply.key !== selected && prior
        && profileConsentKey(prior) === this.profileReply.key && ["applied","declined"].includes(prior.state)) this.profileReply = null;
      if (this.profileReply?.key === selected && consent.replyCommandId !== null
        && (consent.replyCommandId !== this.profileReply.commandId || consent.decision !== (this.profileReply.response.kind === "approval" ? this.profileReply.response.decision : null))) {
        throw new Error("The provider authorization reply differs from its original answer.");
      }
      if (prior && profileConsentKey(prior) === selected && prior.replyCommandId !== null) {
        if (consent.replyCommandId !== null && (consent.replyCommandId !== prior.replyCommandId || consent.decision !== prior.decision)) {
          throw new Error("The provider authorization changed its original answer.");
        }
        if (consent.replyCommandId === null || (prior.state === "applied" && consent.state === "queued")) {
          value = {...value,originalProfileAuthorization:prior};
        } else value = {...value,originalProfileAuthorization:consent};
      } else value = {...value,originalProfileAuthorization:consent};
      if (this.profileSource?.key !== selected) this.profileSource = {key:selected,project:consent.projectId,
        conversation:consent.conversationId,turn:consent.turnId,command:consent.originalCommandId,
        reply:this.api.reply,status:this.api.status,stop:this.api.stop,read:this.api.status.bind(this.api),cancel:this.api.stop.bind(this.api)};
    }
    const pending = this.state.pending;
    const receipt = pending && directChatRequestedTurn(value, pending.commandId);
    if (receipt && (receipt.prompt !== pending!.prompt || !sameChatSettings(receipt.requestedSettings, pending!.settings)
      || (receipt.parallelEnabled ?? false) !== pending!.parallelEnabled
      || (receipt.workingCopyId ?? null) !== (pending!.workingCopyId ?? null)
      || !sameSelectedSkill(receipt.selectedSkill, pending!.selectedSkill)
      || !sameRecall(receipt.recall, pending!.recall)
      || ((value.viewState?.provider ?? conversation?.provider) && (value.viewState?.provider ?? conversation?.provider) !== pending!.provider))) {
      throw new Error("The message receipt does not match its original execution settings.");
    }
    const control = value.viewState?.version === 2 ? value.viewState.originalControl : undefined;
    if (control?.stopRequested) this.acknowledgedStop = { commandId: control.commandId, turnId: control.turnId };
    else if (control && this.acknowledgedStop?.commandId === control.commandId && this.acknowledgedStop.turnId === control.turnId
      && value.viewState?.version === 2) {
      // A status/send response captured before the Stop acknowledgement cannot
      // clear the same original's one-way negative signal. Retain only one key.
      value = { ...value, viewState: { ...value.viewState, originalControl: { ...control, stopRequested: true } } };
    }
    const retained = this.state.value?.viewState;
    const legacyActive = value.viewState?.version !== 2 ? directChatActiveTurn(value) : undefined;
    if (retained?.version === 2 && retained.originalControl?.stopRequested
      && this.acknowledgedStop?.commandId === legacyActive?.commandId
      && this.acknowledgedStop?.turnId === legacyActive?.id
      && retained.conversationId === directChatConversationId(value)
      && retained.provider === originalStopProvider(value)) {
      // A stale active legacy reply cannot hide an already acknowledged native
      // signal. Preserve its exact requested-only observation, not a recreated
      // archive/history record. Original receipt validation above still applies.
      value = { ...value, conversation: null, viewState: retained };
    }
    const accepted = !!receipt;
    const provider = value.viewState?.version === 2 && value.viewState.provider === null
      ? this.state.provider : value.viewState?.provider ?? conversation?.provider ?? value.provider ?? this.state.provider;
    const firstConversation = !this.state.value?.conversation && !!conversation;
    let settings = this.state.settings;
    if (firstConversation || provider !== this.state.provider) {
      const scope = { ...this.scope, conversationId: conversation?.id ?? this.scope.conversationId };
      settings = pending?.settings ?? loadSettings(scope, provider) ?? conversation?.settings ?? defaultSettings();
      saveSettings(scope, provider, settings);
      if (accepted && this.scope.conversationId === null) {
        try { localStorage.removeItem(preferenceKey(this.scope, provider)); } catch { /* Optional preference storage. */ }
      }
    }
    if (observedId) {
      if (accepted && this.nativePreparation) {
        localStorage.setItem(`codeswitchos.chat-preparation.v1:${key({ projectId: this.scope.projectId, conversationId: observedId })}`,
          JSON.stringify({ sessionId: this.nativePreparation.request.sessionId, requestId: this.nativePreparation.request.requestId }));
      }
      this.registry.set(key({ projectId: this.scope.projectId, conversationId: observedId }), this);
      if (this.scope.conversationId === null && this.registry.get(key(this.scope)) === this) this.registry.delete(key(this.scope));
    }
    // An unresolved receipt must not erase the already displayed conversation.
    const displayed = !value.viewState && !conversation && pending && this.state.value?.conversation
      ? { ...value, conversation: this.state.value.conversation, viewState: this.state.value.viewState } : value;
    const unresolvedError = connectionRefresh && !accepted && (pending || this.state.uncertain)
      && this.state.error !== refreshError ? this.state.error : null;
    const binding = displayed === value ? historyBinding(value) : null;
    const currentHistory = this.state.historyObservation;
    const historyObservation = binding === null ? this.invalidHistoryObservation()
      : currentHistory.valid && binding === historyBinding(this.state.value) ? currentHistory
      : { valid: true, generation: currentHistory.generation + 1 };
    this.update({ historyObservation, value: displayed, provider, settings,
      ...(!this.state.value?.conversation && conversation ? { parallelEnabled: directChatLatestTurn(value)?.parallelEnabled ?? this.state.parallelEnabled } : {}), error: unresolvedError, ...(accepted ? { pending: null, uncertain: false,
      draft: this.state.draft.trim() === pending!.prompt ? "" : this.state.draft,selectedSkill:null,recall:null } : {}) });
  }
  adopt = (value:DirectChatStatus) => this.accept(value);
  /** Coalesce connection notifications behind the current read/mutation. This
   * invalidates status observations only; original execution authority stays put. */
  refreshConnection(): Promise<void> {
    let request = this.connectionRefreshRequest;
    if (!request) {
      let resolve!: () => void;
      const promise = new Promise<void>(done => { resolve = done; });
      request = { pending: false, promise, resolve };
      this.connectionRefreshRequest = request;
    }
    if (!request.pending) { request.pending = true; this.connectionReadGeneration++; }
    void this.refresh();
    return request.promise;
  }
  private originalProfileSource() {
    const source = this.profileSource, view = this.state.value?.viewState;
    return source && view?.version === 2 && view.active.state === "held"
      && source.project === view.projectId && source.conversation === view.conversationId
      && source.turn === view.active.request.turnId && source.command === view.active.request.commandId ? source : null;
  }
  async refresh() {
    if (this.api.preparation && !this.state.busy && !this.state.stopPending && !this.reading) {
      if (this.nativePreparation?.acknowledgmentAttempted) {
        try { await this.retirePreparation(); this.update({ uncertain: false, error: null }); }
        catch { this.update({ error: "Could not confirm preparation cleanup. Refresh retries only its exact acknowledgment." }); return; }
      }
      if (this.nativePreparation && !this.nativePreparation.sendAttempted) { await this.refreshPreparation(); return; }
      if (!this.nativePreparation && !this.preparationDiscovery) {
        try { if (await this.discoverPreparation()) { await this.refreshPreparation(); return; } }
        catch { this.update({ uncertain: true, preparation: { ready: false, stopping: false }, error: "The original message preparation is unavailable. Check its status before preparing another message." }); return; }
      }
    }
    if (this.reading || (this.state.busy && !this.profileSending) || this.state.stopPending) return;
    this.reading = true;
    const generation = this.generation;
    const connectionGeneration = this.connectionReadGeneration;
    const connectionRefresh = this.connectionRefreshRequest;
    const provider = this.state.provider;
    if (connectionRefresh) connectionRefresh.pending = false;
    try {
      const read = this.originalProfileSource()?.read ?? this.api.status.bind(this.api);
      const value = await read({ projectId: this.scope.projectId,
        provider,
        conversationId: directChatConversationId(this.state.value) ?? this.scope.conversationId,
        ...(this.state.pending ? { commandId: this.state.pending.commandId } : {}) });
      if (generation === this.generation && connectionGeneration === this.connectionReadGeneration) {
        if (connectionRefresh && [value.provider, value.conversation?.provider].some(observed => observed !== undefined && observed !== provider)) {
          throw new Error("The connection observation belongs to another provider.");
        }
        this.accept(value, !!connectionRefresh);
        if (this.nativePreparation?.sendAttempted && !this.state.pending) {
          await this.nativePreparation.status();
          if (this.nativePreparation.view?.consumed) await this.retirePreparation();
        }
      }
    } catch {
      if (generation === this.generation && connectionGeneration === this.connectionReadGeneration) {
        const originalError = connectionRefresh && (this.state.pending || this.state.uncertain) ? this.state.error : null;
        this.update({ historyObservation: this.invalidHistoryObservation(), error: originalError ?? refreshError });
      }
    } finally {
      this.reading = false;
      const stale = generation !== this.generation || connectionGeneration !== this.connectionReadGeneration;
      const queued = this.connectionRefreshRequest;
      if (queued && stale) queued.pending = true;
      // A provider choice can arrive while the old status request is in flight.
      if ((stale || queued?.pending) && !this.state.busy && !this.state.stopPending) void this.refresh();
      else if (queued && !queued.pending) {
        this.connectionRefreshRequest = null;
        queued.resolve();
      }
    }
  }
  async send(preferredWorkingCopyId?:string|null) {
    const prompt = this.state.draft.trim();
    if (directChatPromptTooLong(prompt)) { this.update({ error: "This message is too long. Shorten it before sending." }); return; }
    const value = this.state.value;
    if (!prompt || this.state.busy || this.state.uncertain || this.state.pending || !value?.runtimeAvailable || !value.signedIn || value.error
      || directChatOperationBlocked(value)) return;
    const conversationId=directChatConversationId(value)??this.scope.conversationId;
    // A new explicit peer/worktree choice binds only this first send. Omitting
    // original preserves native automatic peer creation for independent chats.
    const workingCopyId=conversationId?value.conversation?.workingCopy?.workingCopyId:(preferredWorkingCopyId&&preferredWorkingCopyId!=="original"?preferredWorkingCopyId:undefined);
    const input = { projectId: this.scope.projectId, conversationId, prompt, provider: this.state.provider, parallelEnabled: this.state.parallelEnabled, settings: { ...this.state.settings }, ...(workingCopyId?{workingCopyId}:{}),...(this.state.selectedSkill?{selectedSkill:{...this.state.selectedSkill}}:{}),...(this.state.recall?{recall:structuredClone(this.state.recall)}:{}) };
    ++this.generation;
    this.update({ busy: true, error: null });
    let submitted = false;
    try {
      if (this.api.preparation) {
        if (await this.discoverPreparation()) { await this.refreshPreparation(); return; }
        const session = await this.api.preparation.session();
        if (!preparationUuid(session.sessionId)) throw Error("The native preparation session is unavailable.");
        const original = new RetainedDirectPreparation(this.api.preparation, { sessionId: session.sessionId, requestId: crypto.randomUUID(), request: input });
        // Retain the original identity before native submission, including across
        // renderer reload. No prompt or provider credential enters this marker.
        localStorage.setItem(this.preparationKey(), JSON.stringify({ sessionId: original.request.sessionId, requestId: original.request.requestId }));
        this.nativePreparation = original;
        this.update({ preparation: { ready: false, stopping: false }, uncertain: true });
        const began = performance.now();
        await original.submit();
        while (!original.view?.joined && !original.view?.recoveryRequired && !original.stopRequested
          && performance.now() - began < 120_000) {
          await new Promise(resolve => setTimeout(resolve, 150));
          await original.status();
        }
        if (original.ready()) await this.sendPreparedOriginal();
        else await this.incorporatePreparation();
        return;
      }
      const prepared = await this.api.prepare(input);
      const frozen = prepared?.input;
      if (!prepared || !nativeIdentity(prepared.intentId) || !frozen || !nativeIdentity(frozen.commandId)
        || frozen.projectId !== input.projectId || frozen.conversationId !== input.conversationId || frozen.prompt !== input.prompt
        || frozen.provider !== input.provider || frozen.parallelEnabled !== input.parallelEnabled
        || (frozen.workingCopyId ?? null) !== (input.workingCopyId ?? null)
        || !sameChatSettings(frozen.settings, input.settings)
        || !sameSelectedSkill(frozen.selectedSkill, input.selectedSkill) || !sameRecall(frozen.recall, input.recall)) throw Error("Native message preparation did not match the requested input.");
      const pending: PendingMessage = { commandId: frozen.commandId, intentId: prepared.intentId, prompt, provider: input.provider,
        parallelEnabled: input.parallelEnabled, settings: input.settings, ...(workingCopyId?{workingCopyId}:{}), ...(input.selectedSkill?{selectedSkill:input.selectedSkill}:{}), ...(input.recall?{recall:input.recall}:{}) };
      this.update({ pending });
      submitted = true;
      const result = await this.api.send({ ...input, commandId: pending.commandId, intentId: pending.intentId });
      this.accept(result);
      if (this.state.pending) {
        // Only the exact live refusal is non-admission. A generic error, missing
        // history or a restored handle never makes the original request fresh.
        const refusal = result.submissionRefusal;
        if (refusal?.projectId === input.projectId && refusal.commandId === pending.commandId && refusal.intentId === pending.intentId && result.error) this.update({ pending: null });
        else this.update({ uncertain: true, error: "Waiting to recover your message. Refresh will check its status without sending it again." });
      }
    } catch {
      if (this.nativePreparation || this.state.preparation) {
        this.update({ uncertain: true, error: "The preparation reply was interrupted. Refresh checks the original request without preparing or sending another message." });
        return;
      }
      this.update(submitted
        ? { uncertain: true, error: "The send reply was interrupted. Refresh to recover your message; it will not be sent twice." }
        : { pending: null, uncertain: false, error: "Message preparation failed. Your message was not submitted; you can try preparing it again." });
    } finally { this.update({ busy: false }); }
  }
  private preparationKey() { return `codeswitchos.chat-preparation.v1:${key(this.scope)}`; }
  private async discoverPreparation(): Promise<boolean> {
    if (!this.api.preparation || this.nativePreparation) return this.nativePreparation !== null;
    if (this.preparationDiscovery) return true;
    this.preparationDiscovery = true;
    try {
      const saved = localStorage.getItem(this.preparationKey());
      let views: DirectPreparationView[];
      if (saved !== null) {
        const id = JSON.parse(saved) as DirectPreparationIdentity & { publication?: string; originConversationId?: string | null };
        if (!preparationUuid(id?.sessionId) || !preparationUuid(id?.requestId)) throw Error("Invalid original preparation identity");
        if (id.publication !== undefined) {
          if (!preparationUuid(id.publication) || !(id.originConversationId === null || preparationUuid(id.originConversationId))) throw Error("Invalid original acknowledgment");
          await this.api.preparation.acknowledge({ sessionId: id.sessionId, requestId: id.requestId, publication: id.publication });
          localStorage.removeItem(this.preparationKey());
          localStorage.removeItem(`codeswitchos.chat-preparation.v1:${key({ projectId: this.scope.projectId, conversationId: id.originConversationId })}`);
          this.update({ preparation: null, uncertain: false, error: null });
          return false;
        }
        views = [await this.api.preparation.status({ sessionId: id.sessionId, requestId: id.requestId })];
        if (views[0]?.sessionId !== id.sessionId || views[0]?.requestId !== id.requestId) throw Error("Different preparation original");
      } else views = await this.api.preparation.list();
      if (!Array.isArray(views) || views.length > 64) throw Error("Preparation catalogue is unavailable");
      const selected = views.filter(view => view?.request?.projectId === this.scope.projectId
        && ((view.request.conversationId ?? null) === this.scope.conversationId
          || (saved !== null && view.consumed && view.result !== null)));
      if (selected.length === 0 && saved === null && this.scope.conversationId !== null) {
        // A first Send may create a conversation before its reply reaches the
        // renderer. Match only through that consumed original's exact receipt.
        for (const candidate of views) {
          if (candidate?.request?.projectId !== this.scope.projectId || candidate.request.conversationId != null
            || !candidate.consumed || candidate.result === null) continue;
          const checked = await validatePreparation(candidate, candidate);
          const input = checked.result!.input;
          const receipt = await this.api.status({ projectId: input.projectId, conversationId: this.scope.conversationId,
            provider: input.provider, commandId: input.commandId });
          validateViewState(receipt);
          if (directChatConversationId(receipt) === this.scope.conversationId
            && (receipt.viewState?.projectId ?? receipt.conversation?.projectId) === this.scope.projectId
            && directChatRequestedTurn(receipt, input.commandId)?.commandId === input.commandId) selected.push(checked);
        }
      }
      if (selected.length > 1 || (saved !== null && selected.length !== 1)) throw Error("Original preparation needs recovery");
      if (selected.length === 0) return false;
      const view = selected[0];
      const original = new RetainedDirectPreparation(this.api.preparation, view);
      original.view = await validatePreparation(view, original.request);
      original.submitted = true;
      localStorage.setItem(this.preparationKey(), JSON.stringify({ sessionId: view.sessionId, requestId: view.requestId }));
      this.nativePreparation = original;
      this.update({ uncertain: true, preparation: { ready: !!original.ready(), stopping: view.stopped } });
      return true;
    } finally { this.preparationDiscovery = false; }
  }
  private async retirePreparation() {
    const original = this.nativePreparation;
    if (!original) return;
    if (!original.view?.publication) throw Error("Original preparation acknowledgment is unavailable");
    const marker = JSON.stringify({ sessionId: original.request.sessionId, requestId: original.request.requestId,
      publication: original.view.publication, originConversationId: original.request.request.conversationId ?? null });
    // Persist only after incorporation, before the exact metadata ACK. A lost
    // ACK can retire native status; its original token still recovers the ACK.
    localStorage.setItem(this.preparationKey(), marker);
    for (const conversationId of [original.request.request.conversationId, directChatConversationId(this.state.value)]) {
      if (conversationId !== undefined) localStorage.setItem(`codeswitchos.chat-preparation.v1:${key({ projectId: this.scope.projectId, conversationId })}`, marker);
    }
    await original.acknowledge();
    localStorage.removeItem(this.preparationKey());
    for (const conversationId of [original.request.request.conversationId, directChatConversationId(this.state.value)]) {
      if (conversationId !== undefined) localStorage.removeItem(`codeswitchos.chat-preparation.v1:${key({ projectId: this.scope.projectId, conversationId })}`);
    }
    this.nativePreparation = null;
    this.update({ preparation: null });
  }
  private async incorporatePreparation() {
    const original = this.nativePreparation;
    if (!original) return;
    const view = original.view;
    if (view?.consumed && view.result) {
      // A consumed preparation can only recover its original Send receipt.
      // Discovery and Refresh never re-submit it.
      original.sendAttempted = true;
      const input = view.result.input;
      this.update({ pending: { ...input, intentId: view.result.intentId, provider: input.provider ?? "codex", parallelEnabled: input.parallelEnabled ?? false, settings: input.settings ?? defaultSettings() }, uncertain: true, preparation: null });
      const result = await this.api.status({ projectId: input.projectId, conversationId: input.conversationId, provider: input.provider, commandId: input.commandId });
      this.accept(result);
      if (!this.state.pending) await this.retirePreparation();
      return;
    }
    if (original.terminalWithoutSend()) {
      await this.retirePreparation();
      this.update({ uncertain: false, error: view?.error ?? null });
      return;
    }
    this.update({ uncertain: true, preparation: { ready: !!original.ready(), stopping: original.stopRequested || !!view?.stopped },
      error: original.ready() ? null : view?.recoveryRequired ? "Message preparation needs native recovery. Its original request is retained." : "Your message is being prepared. Refresh checks the same request." });
  }
  async refreshPreparation() {
    if (!this.nativePreparation || this.reading) return;
    this.reading = true;
    try { await this.nativePreparation.status(); await this.incorporatePreparation(); }
    catch { this.update({ uncertain: true, error: "Could not recover the original message preparation. Refresh will check it again without submitting work." }); }
    finally { this.reading = false; }
  }
  async continuePreparation() {
    if (this.state.busy || !this.nativePreparation?.ready()) return;
    this.update({ busy: true, error: null });
    try { await this.nativePreparation.status(); if (this.nativePreparation.ready()) await this.sendPreparedOriginal(); else await this.incorporatePreparation(); }
    catch { this.update({ uncertain: true, error: "The original message needs recovery. Refresh checks its status without sending it again." }); }
    finally { this.update({ busy: false }); }
  }
  private async sendPreparedOriginal() {
    const original = this.nativePreparation;
    if (!original) return;
    const prepared = original.takeForSend();
    const input = prepared.input;
    const pending: PendingMessage = { ...input, intentId: prepared.intentId, provider: input.provider ?? "codex", parallelEnabled: input.parallelEnabled ?? false, settings: input.settings ?? defaultSettings() };
    this.update({ pending, uncertain: false, preparation: { ready: false, stopping: original.stopRequested } });
    try {
      const result = await this.api.send({ ...input, intentId: prepared.intentId });
      this.accept(result);
      if (this.state.pending) {
        const refusal = result.submissionRefusal;
        if (refusal?.projectId === input.projectId && refusal.commandId === input.commandId && refusal.intentId === prepared.intentId && result.error) this.update({ pending: null });
        else this.update({ uncertain: true, error: "Waiting to recover your original message. Refresh checks its status without sending again." });
      }
      await original.status();
      if (original.view?.consumed) this.update({ preparation: null });
      if (!this.state.pending && original.view?.consumed) await this.retirePreparation();
    } catch { this.update({ uncertain: true, error: "The send reply was interrupted. Refresh to recover your original message; it will not be sent twice." }); }
  }
  async stopPreparation() {
    const original = this.nativePreparation;
    if (!original || original.acknowledged || this.state.stopPending) return;
    this.update({ stopPending: true });
    try {
      await original.stop();
      if (!original.sendAttempted) await this.incorporatePreparation();
      else this.update({ preparation: original.view?.consumed ? null : { ready: false, stopping: true } });
    }
    catch { this.update({ uncertain: true, error: "Stop confirmation is unavailable. The original preparation remains held." }); }
    finally { this.update({ stopPending: false }); }
  }
  async stop() {
    if (this.nativePreparation && !directChatStopTarget(this.state.value)) { await this.stopPreparation(); return; }
    const target = directChatStopTarget(this.state.value);
    const turn = directChatActiveTurn(this.state.value);
    const view = this.state.value?.viewState;
    const commandId = view?.version === 2 ? view.originalControl?.commandId : turn?.commandId;
    const provider = originalStopProvider(this.state.value);
    if (!target || !commandId || !provider || this.state.stopPending || directChatStopRequested(this.state.value)) return;
    ++this.generation;
    // Original cancellation is independent of a pending positive reply, account
    // lookup, or status request. This slot never clears the positive busy owner.
    this.update({ stopPending: true, error: null });
    try {
      const cancel = this.originalProfileSource()?.cancel ?? this.api.stop.bind(this.api);
      const reply = await cancel({ projectId: this.scope.projectId, ...target });
      validateViewState(reply);
      const received = reply.viewState;
      const replyProvider = originalStopProvider(reply);
      if (replyProvider !== provider) throw Error("The original Stop provider changed.");
      if (received?.version === 2) {
        const acknowledgement = received.originalControl;
        if (received.projectId !== this.scope.projectId || received.conversationId !== target.conversationId
          || acknowledgement?.commandId !== commandId || acknowledgement.turnId !== target.turnId
          || !acknowledgement.stopRequested) throw Error("The original Stop acknowledgement could not be verified.");
      } else {
        // Compatibility with an older legacy backend: its full observation
        // must still contain this exact original. A v2 owner cannot downgrade.
        const exact = received?.version === 1
          ? [received.activeTurn, received.latestTurn, received.requestedTurn].find(item => item?.id === target.turnId)
          : reply.conversation?.turns.find(item => item.id === target.turnId);
        if (view?.version === 2 || reply.conversation?.projectId !== this.scope.projectId
          || reply.conversation.id !== target.conversationId || exact?.commandId !== commandId) {
          throw Error("The original Stop observation could not be verified.");
        }
      }
      const current = this.state.value;
      const currentView = current?.viewState;
      const currentCommand = currentView?.version === 2 && currentView.active.state === "held"
        ? currentView.active.request.commandId : directChatActiveTurn(current)?.commandId;
      const currentTurn = currentView?.version === 2 && currentView.active.state === "held"
        ? currentView.active.request.turnId : directChatActiveTurn(current)?.id;
      if (directChatConversationId(current) === target.conversationId
        && currentCommand === commandId && currentTurn === target.turnId
        && originalStopProvider(current) === provider) this.accept(reply);
    } catch { this.update({ error: "The Stop reply was interrupted. Retry Stop or refresh the original operation; its ownership remains held." }); }
    finally { this.update({ stopPending: false }); }
  }
  async replyProfileAuthorization(response: DirectRequestReply) {
    if (response.kind !== "approval" || this.state.busy || this.state.stopPending) return;
    let consent;
    try { consent = originalProfileAuthorization(this.state.value); } catch { return; }
    if (!consent || consent.state !== "pending" || directChatStopRequested(this.state.value)) return;
    const selected = profileConsentKey(consent), source = this.profileSource;
    if (!source || source.key !== selected || !source.reply || source.reply !== this.api.reply || source.status !== this.api.status || source.stop !== this.api.stop) {
      this.update({ error: "The original provider authorization source changed. Refresh this message." }); return;
    }
    let pending = this.profileReply;
    if (pending && (pending.key !== selected || JSON.stringify(pending.response) !== JSON.stringify(response))) {
      this.update({ error: "Recover the original provider decision before changing it." }); return;
    }
    if (!pending) {
      pending = { key:selected, commandId:crypto.randomUUID(), response:structuredClone(response), send:source.reply.bind(this.api) };
      this.profileReply = pending;
    }
    ++this.generation;
    this.profileSending = true;
    this.update({busy:true,error:null});
    try {
      const result = await pending.send({projectId:consent.projectId,conversationId:consent.conversationId,
        turnId:consent.turnId,requestId:consent.preview.id,commandId:pending.commandId,response:pending.response});
      const current = originalProfileAuthorization(this.state.value);
      if (current && profileConsentKey(current) === selected && this.profileSource === source) this.accept(result);
    } catch { this.update({error:"The provider decision reply was interrupted. Refresh or retry the same answer."}); }
    finally { this.profileSending = false; this.update({busy:false}); }
  }
  async reply(turnId: string, requestId: string, response: DirectRequestReply) {
    const conversation = this.state.value?.conversation;
    if (!conversation || !this.api.reply || this.state.busy || this.state.stopPending) return;
    const request = directChatReplyTurn(this.state.value, turnId)?.requests?.find(r => r.id === requestId);
    if (!request || request.state !== "awaiting") return;
    let pending = this.replies.get(requestId);
    if (pending && JSON.stringify(pending.response) !== JSON.stringify(response)) {
      this.update({ error: "Recover the original answer before changing it. Refresh this conversation." }); return;
    }
    if (!pending) { pending = { commandId: crypto.randomUUID(), response }; this.replies.set(requestId, pending); }
    ++this.generation;
    this.update({ busy: true, error: null });
    try {
      this.accept(await this.api.reply({ projectId: this.scope.projectId, conversationId: conversation.id, turnId, requestId, ...pending }));
    } catch { this.update({ error: "The answer reply was interrupted. Refresh or retry the same answer; it will not be applied twice." }); }
    finally { this.update({ busy: false }); }
  }
}

export function directChatOwner(api: DirectChatApi, scope: DirectChatScope) {
  let registry = owners.get(api);
  if (!registry) { registry = new Map(); owners.set(api, registry); }
  let owner = registry.get(key(scope));
  if (!owner) { owner = new DirectChatOwner(api, scope, registry); registry.set(key(scope), owner); }
  return owner;
}
