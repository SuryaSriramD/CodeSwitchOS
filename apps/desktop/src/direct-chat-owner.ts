import type { SkillVersionRef } from "@codeswitchos/shared";
import type { ChatExecutionSettings, ChatProvider, DirectChatApi, DirectChatScope, DirectChatStatus, DirectChatTurn, DirectRequestReply } from "./direct-chat-api";

type PendingMessage = { commandId: string; prompt: string; provider: ChatProvider; parallelEnabled: boolean; settings: ChatExecutionSettings; workingCopyId?:string; selectedSkill?:SkillVersionRef };
type State = { value: DirectChatStatus | null; draft: string; busy: boolean; error: string | null; uncertain: boolean; pending: PendingMessage | null; provider: ChatProvider; parallelEnabled: boolean; selectedSkill:SkillVersionRef|null; settings: ChatExecutionSettings };
const owners = new WeakMap<DirectChatApi, Map<string, DirectChatOwner>>();
const key = (scope: DirectChatScope) => JSON.stringify([scope.projectId, scope.conversationId]);
const defaultSettings = (): ChatExecutionSettings => ({ model: null, effort: null });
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

/** A message receipt and its draft survive navigation; reading status never sends work. */
class DirectChatOwner {
  state: State;
  viewState = { scrollTop: 0, followBottom: true };
  private listeners = new Set<() => void>();
  private reading = false;
  private generation = 0;
  private replies = new Map<string, { commandId: string; response: DirectRequestReply }>();
  constructor(private readonly api: DirectChatApi, private readonly scope: DirectChatScope, private readonly registry: Map<string, DirectChatOwner>) {
    this.state = { value: null, draft: "", busy: false, error: null, uncertain: false, pending: null, provider: "codex", parallelEnabled: false, selectedSkill: null,
      settings: loadSettings(scope, "codex") ?? defaultSettings() };
  }
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  snapshot = () => this.state;
  private update(patch: Partial<State>) { this.state = { ...this.state, ...patch }; this.listeners.forEach(listener => listener()); }
  setDraft = (draft: string) => this.update({ draft });
  setProvider = (provider: ChatProvider) => {
    if (this.state.busy || this.state.pending || this.state.uncertain || this.state.value?.conversation || this.state.provider === provider) return;
    ++this.generation;
    this.update({ provider, value: null, error: null, selectedSkill: null, settings: loadSettings(this.scope, provider) ?? defaultSettings() });
    void this.refresh();
  };
  setSettings = (settings: ChatExecutionSettings) => {
    if (this.state.busy || this.state.pending || this.state.uncertain || this.state.value?.conversation?.turns.some(directChatTurnRunning)) return;
    const frozen = { ...settings };
    saveSettings({ ...this.scope, conversationId: this.state.value?.conversation?.id ?? this.scope.conversationId }, this.state.provider, frozen);
    this.update({ settings: frozen });
  };
  setSkill = (selectedSkill:SkillVersionRef|null) => {if(!this.state.busy&&!this.state.pending&&!this.state.uncertain&&!this.state.value?.conversation?.turns.some(directChatTurnRunning))this.update({selectedSkill});};
  setParallelEnabled = (parallelEnabled: boolean) => {
    if (!this.state.busy && !this.state.pending && !this.state.uncertain && !this.state.value?.conversation?.turns.some(directChatTurnRunning)) this.update({ parallelEnabled });
  };
  private accept(value: DirectChatStatus) {
    const conversation = value.conversation;
    const expected = this.state.value?.conversation?.id ?? this.scope.conversationId;
    if (conversation && (conversation.projectId !== this.scope.projectId || (expected && conversation.id !== expected))) {
      throw new Error("The response belongs to another conversation.");
    }
    const pending = this.state.pending;
    const receipt = pending && conversation?.turns.find(turn => turn.commandId === pending.commandId);
    if (receipt && (receipt.prompt !== pending!.prompt || !sameChatSettings(receipt.requestedSettings, pending!.settings)
      || (conversation?.provider && conversation.provider !== pending!.provider))) {
      throw new Error("The message receipt does not match its original execution settings.");
    }
    const accepted = !!receipt;
    const provider = conversation?.provider ?? value.provider ?? this.state.provider;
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
    if (conversation) {
      this.registry.set(key({ projectId: this.scope.projectId, conversationId: conversation.id }), this);
      if (this.scope.conversationId === null && this.registry.get(key(this.scope)) === this) this.registry.delete(key(this.scope));
    }
    // An unresolved receipt must not erase the already displayed conversation.
    const displayed = !conversation && pending && this.state.value?.conversation
      ? { ...value, conversation: this.state.value.conversation } : value;
    this.update({ value: displayed, provider, settings,
      ...(!this.state.value?.conversation && conversation ? { parallelEnabled: conversation.turns.at(-1)?.parallelEnabled ?? this.state.parallelEnabled } : {}), error: null, ...(accepted ? { pending: null, uncertain: false,
      draft: this.state.draft.trim() === pending!.prompt ? "" : this.state.draft,selectedSkill:null } : {}) });
  }
  adopt = (value:DirectChatStatus) => this.accept(value);
  async refresh() {
    if (this.reading || this.state.busy) return;
    this.reading = true;
    const generation = this.generation;
    try {
      const value = await this.api.status({ projectId: this.scope.projectId,
        provider: this.state.provider,
        conversationId: this.state.value?.conversation?.id ?? this.scope.conversationId,
        ...(this.state.pending ? { commandId: this.state.pending.commandId } : {}) });
      if (generation === this.generation) this.accept(value);
    } catch {
      if (generation === this.generation) this.update({ error: "Could not refresh this conversation. Try refreshing again." });
    } finally {
      this.reading = false;
      // A provider choice can arrive while the old status request is in flight.
      if (generation !== this.generation && !this.state.busy) void this.refresh();
    }
  }
  async send(preferredWorkingCopyId?:string|null) {
    const prompt = this.state.draft.trim();
    if (directChatPromptTooLong(prompt)) { this.update({ error: "This message is too long. Shorten it before sending." }); return; }
    const value = this.state.value;
    if (!prompt || this.state.busy || this.state.uncertain || this.state.pending || !value?.runtimeAvailable || !value.signedIn || value.error
      || value.conversation?.turns.some(directChatTurnRunning)) return;
    const conversationId=value.conversation?.id??this.scope.conversationId;
    // A new explicit peer/worktree choice binds only this first send. Omitting
    // original preserves native automatic peer creation for independent chats.
    const workingCopyId=conversationId?value.conversation?.workingCopy?.workingCopyId:(preferredWorkingCopyId&&preferredWorkingCopyId!=="original"?preferredWorkingCopyId:undefined);
    const pending = { commandId: crypto.randomUUID(), prompt, provider: this.state.provider, parallelEnabled: this.state.parallelEnabled, settings: { ...this.state.settings }, ...(workingCopyId?{workingCopyId}:{}),...(this.state.selectedSkill?{selectedSkill:this.state.selectedSkill}:{}) };
    ++this.generation;
    this.update({ busy: true, error: null, pending });
    try {
      this.accept(await this.api.send({ projectId: this.scope.projectId, conversationId: value.conversation?.id ?? this.scope.conversationId, ...pending }));
      if (this.state.pending) {
        // An explicit native preflight error is a settled refusal. A missing receipt alone is not.
        if (this.state.value?.error) this.update({ pending: null });
        else this.update({ uncertain: true, error: "Waiting to recover your message. Refresh will check its status without sending it again." });
      }
    } catch {
      this.update({ uncertain: true, error: "The send reply was interrupted. Refresh to recover your message; it will not be sent twice." });
    } finally { this.update({ busy: false }); }
  }
  async stop() {
    const conversation = this.state.value?.conversation;
    const turn = conversation?.turns.find(directChatTurnRunning);
    if (!conversation || !turn || this.state.busy || turn.phase === "stopping") return;
    ++this.generation;
    this.update({ busy: true, error: null });
    try { this.accept(await this.api.stop({ projectId: this.scope.projectId, conversationId: conversation.id, turnId: turn.id })); }
    catch { this.update({ error: "The Stop reply was interrupted. Refresh to check whether the provider stopped." }); }
    finally { this.update({ busy: false }); }
  }
  async reply(turnId: string, requestId: string, response: DirectRequestReply) {
    const conversation = this.state.value?.conversation;
    if (!conversation || !this.api.reply || this.state.busy) return;
    const request = conversation.turns.find(t => t.id === turnId)?.requests?.find(r => r.id === requestId);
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
