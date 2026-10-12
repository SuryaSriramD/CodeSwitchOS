import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ChatExecutionSettings, DirectChatApi, DirectChatStatus } from "./direct-chat-api";
import { directChatOwner, snapshotDirectQuestionGroup } from "./direct-chat-owner";
import type { DirectQuestionEvidenceGroup } from "./direct-async-question-api";
import { preparedMessageFixture } from "./direct-chat-test-fixtures";

const defaults = { model: null, effort: null };
const selection = { model: "qualified-model", effort: "high" };
const scope = { projectId: "owner-project", conversationId: null };
const ready = (fields: Partial<DirectChatStatus> = {}): DirectChatStatus => ({ runtimeAvailable: true, signedIn: true, runtimeVersion: "test", provider: "codex", error: null, conversations: [], conversation: null, ...fields });
function makeApi() {
  return {
    prepare: vi.fn<DirectChatApi["prepare"]>().mockImplementation(async input => preparedMessageFixture(input)),
    status: vi.fn<DirectChatApi["status"]>().mockResolvedValue(ready()),
    send: vi.fn<DirectChatApi["send"]>().mockImplementation(async request => ready({ conversation: { id: "accepted", projectId: scope.projectId, title: "Task", updatedAt: 1, provider: request.provider, settings: request.settings,
      turns: [{ id: "turn", commandId: request.commandId, prompt: request.prompt, phase: "completed", events: [], usage: null, error: null, requestedSettings: request.settings, workingCopyId: request.workingCopyId, selectedSkill: request.selectedSkill, parallelEnabled: request.parallelEnabled }] } })),
    stop: vi.fn<DirectChatApi["stop"]>().mockResolvedValue(ready()),
  };
}
beforeEach(() => localStorage.clear());

describe("coalesced connection refresh", () => {
  it("fences a pre-login read and coalesces notifications into one fresh observation", async () => {
    const api = makeApi(), old = deferred<DirectChatStatus>(), fresh = deferred<DirectChatStatus>();
    api.status.mockReturnValueOnce(old.promise).mockReturnValueOnce(fresh.promise);
    const owner = directChatOwner(api, scope); const seen: (boolean | undefined)[] = [];
    owner.subscribe(() => seen.push(owner.snapshot().value?.signedIn));
    const first = owner.refresh();
    const requested = owner.refreshConnection();
    expect(owner.refreshConnection()).toBe(requested); expect(owner.refreshConnection()).toBe(requested);
    let settled = false; void requested.then(() => { settled = true; });
    expect(api.status).toHaveBeenCalledTimes(1);
    old.resolve(ready({ signedIn: false })); await first;
    expect(api.status).toHaveBeenCalledTimes(2); expect(settled).toBe(false);
    expect(owner.snapshot().value).toBeNull(); expect(seen).not.toContain(false);
    fresh.resolve(ready()); await requested;
    expect(owner.snapshot().value?.signedIn).toBe(true); expect(settled).toBe(true);
    expect(api.status.mock.calls.map(([request]) => request)).toEqual([
      { ...scope, provider: "codex" }, { ...scope, provider: "codex" },
    ]);
    expect(api.send).not.toHaveBeenCalled(); expect(api.stop).not.toHaveBeenCalled();
  });

  it("admits one more read for notifications during the replacement read without a retry loop", async () => {
    const api = makeApi(), first = deferred<DirectChatStatus>(), latest = deferred<DirectChatStatus>();
    api.status.mockReturnValueOnce(first.promise).mockReturnValueOnce(latest.promise);
    const owner = directChatOwner(api, scope); const requested = owner.refreshConnection();
    expect(owner.refreshConnection()).toBe(requested); expect(owner.refreshConnection()).toBe(requested);
    first.resolve(ready({ signedIn: false })); await first.promise; await Promise.resolve();
    expect(api.status).toHaveBeenCalledTimes(2); expect(owner.snapshot().value).toBeNull();
    latest.resolve(ready()); await requested; await Promise.resolve();
    expect(owner.snapshot().value?.signedIn).toBe(true); expect(api.status).toHaveBeenCalledTimes(2);
  });

  it("ignores the stale read's failure, then consumes a failed fresh read without automatic retry", async () => {
    const api = makeApi(), old = deferred<DirectChatStatus>();
    api.status.mockReturnValueOnce(old.promise).mockRejectedValueOnce(new Error("fresh read failed"));
    const owner = directChatOwner(api, scope); const prior = owner.refresh(); const requested = owner.refreshConnection();
    old.reject(new Error("old signed-out read failed")); await prior; await requested; await Promise.resolve();
    expect(api.status).toHaveBeenCalledTimes(2);
    expect(owner.snapshot().error).toBe("Could not refresh this conversation. Try refreshing again.");
    api.status.mockResolvedValueOnce(ready()); await owner.refreshConnection();
    expect(owner.snapshot().error).toBeNull(); expect(owner.snapshot().value?.signedIn).toBe(true);
    expect(api.status).toHaveBeenCalledTimes(3);
  });

  it("reads the currently selected provider after the prior provider's in-flight read settles", async () => {
    const api = makeApi(), old = deferred<DirectChatStatus>();
    api.status.mockReturnValueOnce(old.promise).mockResolvedValueOnce(ready({ provider: "claude" }));
    const owner = directChatOwner(api, scope); owner.setDraft("Keep the draft"); const prior = owner.refresh();
    const requested = owner.refreshConnection(); owner.setProvider("claude"); owner.setSettings(selection);
    old.resolve(ready({ provider: "codex", signedIn: false })); await prior; await requested;
    expect(api.status).toHaveBeenLastCalledWith({ ...scope, provider: "claude" });
    expect(owner.snapshot()).toMatchObject({ provider: "claude", draft: "Keep the draft", settings: selection });
    expect(api.send).not.toHaveBeenCalled();
  });

  it("waits for an unresolved send and retains its exact request, draft, settings, Skill, copy and failure", async () => {
    const api = makeApi(), send = deferred<DirectChatStatus>(), read = deferred<DirectChatStatus>();
    api.send.mockReturnValueOnce(send.promise); api.status.mockReturnValueOnce(read.promise);
    const owner = directChatOwner(api, scope); owner.adopt(ready()); owner.setSettings(selection);
    const skill = { namespace: "project", name: "Instructions", version: "1", bundleHash: "a".repeat(64) };
    owner.setSkill(skill); owner.setParallelEnabled(true); owner.setDraft("Original request");
    const sending = owner.send("copy-a"); await Promise.resolve(); const original = owner.snapshot().pending;
    const requested = owner.refreshConnection(); expect(owner.refreshConnection()).toBe(requested);
    let settled = false; void requested.then(() => { settled = true; }); await Promise.resolve();
    expect(api.status).not.toHaveBeenCalled(); expect(owner.snapshot().busy).toBe(true); expect(settled).toBe(false);
    send.reject(new Error("lost original reply")); await sending;
    expect(api.status).toHaveBeenCalledExactlyOnceWith({ ...scope, provider: "codex", commandId: original!.commandId });
    const error = owner.snapshot().error;
    read.resolve(ready()); await requested;
    expect(owner.snapshot()).toMatchObject({ busy: false, uncertain: true, pending: original, draft: "Original request", settings: selection,
      selectedSkill: skill, parallelEnabled: true, error });
    expect(owner.snapshot().pending).toBe(original); expect(original?.workingCopyId).toBe("copy-a");
    expect(error).toMatch(/send reply was interrupted/);
    expect(api.send).toHaveBeenCalledTimes(1); expect(api.stop).not.toHaveBeenCalled();
  });

  it("can settle the exact pending receipt without clearing a newer unsent draft", async () => {
    const api = makeApi(); api.send.mockRejectedValueOnce(new Error("lost reply"));
    const owner = directChatOwner(api, scope); owner.adopt(ready()); owner.setSettings(selection); owner.setDraft("Original task");
    await owner.send("copy-a"); const original = api.send.mock.calls[0][0]; owner.setDraft("New unsent draft");
    api.status.mockResolvedValueOnce(ready({ conversation: { id: "accepted", projectId: scope.projectId, title: "Accepted", updatedAt: 1,
      provider: "codex", settings: selection, workingCopy: { projectId: scope.projectId, workingCopyId: "copy-a", rootGeneration: "root-1" },
      turns: [{ id: "turn", commandId: original.commandId, prompt: original.prompt, phase: "completed", events: [], usage: null,
        error: null, requestedSettings: selection, workingCopyId: "copy-a" }] } }));
    await owner.refreshConnection();
    expect(api.status).toHaveBeenCalledExactlyOnceWith({ ...scope, provider: "codex", commandId: original.commandId });
    expect(owner.snapshot()).toMatchObject({ pending: null, uncertain: false, draft: "New unsent draft", settings: selection, error: null });
    expect(owner.snapshot().value?.conversation?.workingCopy?.workingCopyId).toBe("copy-a");
    expect(api.send).toHaveBeenCalledOnce(); expect(api.stop).not.toHaveBeenCalled();
  });

  it.each(["stop", "reply"] as const)("waits behind the original %s without dispatching another action", async action => {
    const f = questionFixture(), pending = deferred<DirectChatStatus>();
    f.status.conversation!.turns[0].phase = "running";
    f.status.conversation!.turns[0].requests = [{ id: "permission", kind: "command", text: "Run check", questions: [], state: "awaiting", response: null, commandId: null }];
    f.owner.adopt(clone(f.status)); f.api[action].mockReturnValueOnce(pending.promise);
    const mutation = action === "stop" ? f.owner.stop() : f.owner.reply(f.group.turnId, "permission", { kind: "approval", decision: "decline" });
    const requested = f.owner.refreshConnection(); await Promise.resolve();
    expect(f.api.status).not.toHaveBeenCalled();
    expect(f.owner.snapshot()).toMatchObject({ busy: action === "reply", stopPending: action === "stop" });
    const settled = clone(f.status); settled.conversation!.turns[0].phase = "stopped";
    settled.conversation!.turns[0].requests![0].state = "resolved";
    f.api.status.mockResolvedValueOnce(settled); pending.resolve(settled); await mutation; await requested;
    expect(f.api.status).toHaveBeenCalledExactlyOnceWith({ ...f.ownerScope, provider: "codex" });
    expect(f.api[action]).toHaveBeenCalledTimes(1); expect(f.api.send).not.toHaveBeenCalled();
    expect(f.owner.snapshot().draft).toBe("Keep my existing draft.  ");
    expect(f.owner.snapshot().value?.conversation?.workingCopy).toEqual(f.group.workingCopy);
  });

  it("does not let a connection read overwrite a mutation that starts while that read is pending", async () => {
    const api = makeApi(), read = deferred<DirectChatStatus>(), send = deferred<DirectChatStatus>();
    api.status.mockReturnValueOnce(read.promise); api.send.mockReturnValueOnce(send.promise);
    const owner = directChatOwner(api, scope); owner.adopt(ready()); owner.setDraft("New task");
    const requested = owner.refreshConnection(); const sending = owner.send("copy-a"); await Promise.resolve();
    const original = api.send.mock.calls[0][0]; read.resolve(ready({ signedIn: false })); await read.promise; await Promise.resolve();
    expect(owner.snapshot()).toMatchObject({ busy: true, pending: { commandId: original.commandId } });
    expect(owner.snapshot().value?.signedIn).toBe(true); expect(api.status).toHaveBeenCalledTimes(1);
    const accepted = ready({ conversation: { id: "accepted", projectId: scope.projectId, title: "Accepted", updatedAt: 1,
      provider: "codex", turns: [{ id: "turn", commandId: original.commandId, prompt: original.prompt, phase: "completed",
        events: [], error: null, usage: null, requestedSettings: original.settings, workingCopyId: "copy-a" }] } });
    api.status.mockResolvedValueOnce(accepted); send.resolve(accepted); await sending; await requested;
    expect(api.status).toHaveBeenLastCalledWith({ ...scope, conversationId: "accepted", provider: "codex" });
    expect(api.send).toHaveBeenCalledOnce(); expect(owner.snapshot().value?.conversation?.id).toBe("accepted");
  });

  it("rejects foreign fresh evidence without erasing the selected conversation or retrying", async () => {
    const f = questionFixture(); const before = f.owner.snapshot();
    const foreign = clone(f.status); foreign.conversation!.projectId = "foreign-project";
    f.api.status.mockResolvedValueOnce(foreign); await f.owner.refreshConnection(); await Promise.resolve();
    expect(f.owner.snapshot().value).toEqual(before.value); expect(f.owner.snapshot().draft).toBe(before.draft);
    expect(f.api.status).toHaveBeenCalledOnce(); expect(f.api.send).not.toHaveBeenCalled(); expect(f.api.reply).not.toHaveBeenCalled();
    expect(f.owner.snapshot().error).toBe("Could not refresh this conversation. Try refreshing again.");
  });

  it.each(["status", "conversation"] as const)("rejects a conflicting %s provider without changing the selected model, Skill or copy", async field => {
    const f = questionFixture(); f.owner.setSettings(selection);
    const skill = { namespace: "project", name: "Keep instructions", version: "1", bundleHash: "b".repeat(64) };
    f.owner.setSkill(skill); const before = f.owner.snapshot(); const foreign = clone(f.status);
    if (field === "status") foreign.provider = "claude";
    else foreign.conversation!.provider = "claude";
    f.api.status.mockResolvedValueOnce(foreign); await f.owner.refreshConnection();
    expect(f.owner.snapshot()).toMatchObject({ provider: "codex", settings: selection, selectedSkill: skill, draft: before.draft, value: before.value });
    expect(f.api.status).toHaveBeenCalledExactlyOnceWith({ ...f.ownerScope, provider: "codex" });
    expect(f.api.send).not.toHaveBeenCalled(); expect(f.api.reply).not.toHaveBeenCalled(); expect(f.api.stop).not.toHaveBeenCalled();
  });
});

describe("retained chat execution settings", () => {
  it("uses provider defaults for migrated conversations and native saved settings when present", async () => {
    const api = makeApi();
    api.status.mockResolvedValue(ready({ conversation: { id: "old", projectId: scope.projectId, title: "Old conversation", updatedAt: 1, turns: [] } }));
    const old = directChatOwner(api, { ...scope, conversationId: "old" }); await old.refresh();
    expect(old.snapshot().settings).toEqual(defaults);
    api.status.mockResolvedValue(ready({ conversation: { id: "saved", projectId: scope.projectId, title: "Saved", updatedAt: 2, turns: [], settings: selection } }));
    const saved = directChatOwner(api, { ...scope, conversationId: "saved" }); await saved.refresh();
    expect(saved.snapshot().settings).toEqual(selection);
  });
  it("persists draft choices across owners but scopes them by project, conversation and provider", async () => {
    const first = directChatOwner(makeApi(), scope); await first.refresh(); first.setSettings(selection);
    const reopened = directChatOwner(makeApi(), scope); expect(reopened.snapshot().settings).toEqual(selection);
    expect(directChatOwner(makeApi(), { ...scope, projectId: "another" }).snapshot().settings).toEqual(defaults);
    expect(directChatOwner(makeApi(), { ...scope, conversationId: "another" }).snapshot().settings).toEqual(defaults);
    reopened.setProvider("claude"); expect(reopened.snapshot().settings).toEqual(defaults);
    reopened.setSettings({ model: "claude-qualified", effort: "medium" });
    reopened.setProvider("codex"); expect(reopened.snapshot().settings).toEqual(selection);
  });
  it("freezes settings in an uncertain receipt and recovers without resending", async () => {
    const api = makeApi(); api.send.mockRejectedValueOnce(new Error("lost reply"));
    const owner = directChatOwner(api, scope); await owner.refresh(); owner.setSettings(selection); owner.setDraft("Original request"); await owner.send();
    const request = api.send.mock.calls[0][0];
    owner.setSettings(defaults); owner.setProvider("claude"); owner.setParallelEnabled(true);
    expect(owner.snapshot()).toMatchObject({ settings: selection, provider: "codex", parallelEnabled: false, uncertain: true, pending: { settings: selection } });
    api.status.mockResolvedValue(ready({ conversation: { id: "accepted", projectId: scope.projectId, title: "Task", updatedAt: 1, settings: selection,
      turns: [{ id: "turn", commandId: request.commandId, prompt: request.prompt, phase: "running", events: [], usage: null, error: null, requestedSettings: selection }] } }));
    await owner.refresh();
    expect(owner.snapshot()).toMatchObject({ settings: selection, pending: null, uncertain: false, draft: "" });
    owner.setSettings(defaults); expect(owner.snapshot().settings).toEqual(selection);
    expect(api.send).toHaveBeenCalledTimes(1);
  });
  it("cannot accept another settings selection under the original command identity", async () => {
    const api = makeApi(); api.send.mockImplementation(async request => ready({ conversation: { id: "accepted", projectId: scope.projectId, title: "Task", updatedAt: 1,
      turns: [{ id: "turn", commandId: request.commandId, prompt: request.prompt, phase: "completed", events: [], usage: null, error: null, requestedSettings: defaults }] } }));
    const owner = directChatOwner(api, scope); await owner.refresh(); owner.setSettings(selection); owner.setDraft("Keep this request"); await owner.send();
    expect(owner.snapshot()).toMatchObject({ settings: selection, uncertain: true, draft: "Keep this request", pending: { settings: selection } });
    expect(api.send).toHaveBeenCalledTimes(1);
  });
  it("moves new-chat settings to the accepted conversation and sends follow-ups independently", async () => {
    const api = makeApi(); const owner = directChatOwner(api, scope); await owner.refresh(); owner.setSettings(selection); owner.setDraft("First task"); await owner.send();
    expect(directChatOwner(api, { ...scope, conversationId: "accepted" })).toBe(owner);
    expect(directChatOwner(makeApi(), { ...scope, conversationId: "accepted" }).snapshot().settings).toEqual(selection);
    expect(directChatOwner(makeApi(), scope).snapshot().settings).toEqual(defaults);
    const followUp: ChatExecutionSettings = { model: "other-model", effort: null };
    owner.setSettings(followUp); owner.setDraft("Follow-up"); await owner.send();
    expect(api.send.mock.calls.map(([request]) => request.settings)).toEqual([selection, followUp]);
    expect(api.send.mock.calls[1][0].conversationId).toBe("accepted");
  });
});


const clone = <T,>(value: T): T => JSON.parse(JSON.stringify(value));
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
function questionFixture() {
  const group: DirectQuestionEvidenceGroup = { identity: "a".repeat(64), projectId: scope.projectId, conversationId: "questions", turnId: "question-turn",
    originatingRequestId: "original-request", runId: "original-run", nativeThreadId: "native-thread", nativeTurnId: "native-turn", itemId: "native-item",
    messageSequence: 1, recordedAt: "2026-10-05T01:00:00Z", workingCopy: { projectId: scope.projectId, workingCopyId: "original", rootGeneration: "original-root" }, lifecycleGeneration: 0,
    rawEvidence: { projectId: scope.projectId, conversationId: "questions", commandId: "raw-command", eventId: "raw-event" },
    assistantEvidence: { projectId: scope.projectId, conversationId: "questions", commandId: "assistant-command", eventId: "assistant-event" },
    questions: [{ title: "Which mode?", options: ["Fast", "Thorough"] }], executionAvailable: false };
  const status = ready({ conversation: { id: group.conversationId, projectId: group.projectId, title: "Questions", updatedAt: 1, provider: "codex", workingCopy: clone(group.workingCopy),
    turns: [{ id: group.turnId, commandId: group.originatingRequestId, prompt: "Ask a question", phase: "completed", events: [{ sequence: 1, kind: "message", text: "Exact saved question message" }], usage: null, error: null }] } });
  const api = { ...makeApi(), readAsyncQuestion: vi.fn<NonNullable<DirectChatApi["readAsyncQuestion"]>>().mockResolvedValue(clone(group)), reply: vi.fn<NonNullable<DirectChatApi["reply"]>>() };
  const ownerScope = { projectId: scope.projectId, conversationId: group.conversationId };
  const owner = directChatOwner(api, ownerScope);
  owner.adopt(clone(status)); owner.setDraft("Keep my existing draft.  ");
  return { group, status, api, owner, ownerScope };
}

describe("exact historical question draft staging", () => {
  it("validates exact original evidence, preserves the draft verbatim and requires a separate Send", async () => {
    const f = questionFixture();
    expect(await f.owner.stageQuestionAnswer(f.group, ["  Use thorough mode.  "], () => true)).toBe(true);
    expect(f.api.readAsyncQuestion).toHaveBeenCalledExactlyOnceWith({ projectId: f.group.projectId, conversationId: f.group.conversationId, turnId: f.group.turnId,
      rawEvidence: f.group.rawEvidence, assistantEvidence: f.group.assistantEvidence, expectedIdentity: f.group.identity });
    expect(f.owner.snapshot().draft).toBe("Keep my existing draft.  \n\nWhich mode?\n  Use thorough mode.  ");
    expect(f.api.send).not.toHaveBeenCalled(); expect(f.api.reply).not.toHaveBeenCalled(); expect(f.api.stop).not.toHaveBeenCalled();
    f.api.send.mockImplementation(async request => ready({ conversation: { ...f.status.conversation!, turns: [...f.status.conversation!.turns,
      { id: "follow-up", commandId: request.commandId, prompt: request.prompt, phase: "completed", events: [], usage: null, error: null, requestedSettings: request.settings, workingCopyId: request.workingCopyId }] } }));
    await f.owner.send();
    expect(f.api.send).toHaveBeenCalledTimes(1);
    expect(f.api.send.mock.calls[0][0].prompt).toContain("Which mode?\n  Use thorough mode.");
    expect(f.owner.snapshot().draft).toBe("");
  });

  it("allows one in-flight staging read and dedupes original refs across remounts and changed digests", async () => {
    const f = questionFixture(), read = deferred<DirectQuestionEvidenceGroup>();
    f.api.readAsyncQuestion.mockReturnValueOnce(read.promise);
    const first = f.owner.stageQuestionAnswer(f.group, ["Fast"], () => true);
    expect(await f.owner.stageQuestionAnswer(f.group, ["Thorough"], () => true)).toBe(false);
    const other = clone(f.group); other.rawEvidence.eventId = "another-raw";
    expect(await f.owner.stageQuestionAnswer(other, ["Thorough"], () => true)).toBe(false);
    read.resolve(clone(f.group)); expect(await first).toBe(true);
    const remounted = directChatOwner(f.api, f.ownerScope); expect(remounted).toBe(f.owner);
    const refreshed = clone(f.group); refreshed.identity = "b".repeat(64);
    expect(await remounted.stageQuestionAnswer(refreshed, ["Thorough"], () => true)).toBe(false);
    expect(f.api.readAsyncQuestion).toHaveBeenCalledTimes(1);
    expect(f.owner.snapshot().draft.match(/Which mode\?/g)).toHaveLength(1);
  });

  it.each(["changed", "same", "aba"])("rejects a late reply after a %s draft update", async mode => {
    const f = questionFixture(), read = deferred<DirectQuestionEvidenceGroup>();
    f.api.readAsyncQuestion.mockReturnValueOnce(read.promise);
    const draft = f.owner.snapshot().draft;
    const stage = f.owner.stageQuestionAnswer(f.group, ["Fast"], () => true);
    f.owner.setDraft(mode === "same" ? draft : "New user draft");
    if (mode === "aba") f.owner.setDraft(draft);
    const expected = f.owner.snapshot().draft;
    read.resolve(clone(f.group)); expect(await stage).toBe(false);
    expect(f.owner.snapshot().draft).toBe(expected);
    expect(f.api.send).not.toHaveBeenCalled(); expect(f.api.reply).not.toHaveBeenCalled();
  });

  it.each(["view", "writer-block", "copy", "copy-aba", "message", "active"])("rejects a late reply after %s changes", async change => {
    const f = questionFixture(), read = deferred<DirectQuestionEvidenceGroup>();
    f.api.readAsyncQuestion.mockReturnValueOnce(read.promise);
    let viewEpoch = 0, writerBlocked = false;
    const selectedEpoch = viewEpoch, draft = f.owner.snapshot().draft;
    const stage = f.owner.stageQuestionAnswer(f.group, ["Fast"], () => viewEpoch === selectedEpoch && !writerBlocked);
    const changed = clone(f.status);
    if (change === "view") { ++viewEpoch; ++viewEpoch; } // A → B → A remains a different selection epoch.
    else if (change === "writer-block") writerBlocked = true;
    else {
      if (change.startsWith("copy")) changed.conversation!.workingCopy!.rootGeneration = "replacement";
      if (change === "message") changed.conversation!.turns[0].events[0].text = "A different message";
      if (change === "active") changed.conversation!.turns[0].phase = "running";
      f.owner.adopt(changed);
      if (change === "copy-aba") f.owner.adopt(clone(f.status));
    }
    read.resolve(clone(f.group)); expect(await stage).toBe(false);
    expect(f.owner.snapshot().draft).toBe(draft);
  });

  it.each(["failed", "interrupted", "awaiting", "running", "error", "signed-out", "no-runtime", "writer-block"])("refuses %s before reading evidence", async reason => {
    const f = questionFixture(), status = clone(f.status), turn = status.conversation!.turns[0];
    if (reason === "failed" || reason === "interrupted" || reason === "running") turn.phase = reason;
    if (reason === "awaiting") turn.requests = [{ id: "pending", kind: "questions", text: "Pending", questions: [], state: "awaiting", response: null, commandId: null }];
    if (reason === "error") status.error = "Writer ownership needs recovery";
    if (reason === "signed-out") status.signedIn = false;
    if (reason === "no-runtime") status.runtimeAvailable = false;
    f.owner.adopt(status);
    expect(await f.owner.stageQuestionAnswer(f.group, ["Fast"], () => reason !== "writer-block")).toBe(false);
    expect(f.api.readAsyncQuestion).not.toHaveBeenCalled();
    expect(f.owner.snapshot().draft).toBe("Keep my existing draft.  ");
  });

  it("rejects busy and uncertain original sends without dispatching an answer", async () => {
    const f = questionFixture(), send = deferred<DirectChatStatus>();
    f.api.send.mockReturnValueOnce(send.promise);
    const originalSend = f.owner.send();
    expect(await f.owner.stageQuestionAnswer(f.group, ["Fast"], () => true)).toBe(false);
    send.reject(Error("Lost original send reply")); await originalSend;
    expect(f.owner.snapshot().uncertain).toBe(true);
    expect(await f.owner.stageQuestionAnswer(f.group, ["Fast"], () => true)).toBe(false);
    expect(f.api.readAsyncQuestion).not.toHaveBeenCalled(); expect(f.api.send).toHaveBeenCalledTimes(1); expect(f.api.reply).not.toHaveBeenCalled();
  });

  it.each(["project", "conversation", "turn", "request", "copy", "message"])("refuses a foreign or unavailable %s owner before reading", async field => {
    const f = questionFixture(), group = clone(f.group);
    if (field === "project") group.projectId = "foreign-project";
    if (field === "conversation") group.conversationId = "foreign-conversation";
    if (field === "turn") group.turnId = "foreign-turn";
    if (field === "request") group.originatingRequestId = "foreign-request";
    if (field === "copy") group.workingCopy.workingCopyId = "foreign-copy";
    if (field === "message") group.messageSequence = 20;
    expect(await f.owner.stageQuestionAnswer(group, ["Fast"], () => true)).toBe(false);
    expect(f.api.readAsyncQuestion).not.toHaveBeenCalled();
  });

  it.each(["identity", "nativeThread", "nativeTurn", "item", "run", "reference", "copy", "lifecycle", "question", "execution"])("rejects a mismatched native %s reply", async field => {
    const f = questionFixture(), returned = clone(f.group);
    if (field === "identity") returned.identity = "b".repeat(64);
    if (field === "nativeThread") returned.nativeThreadId = "another-thread";
    if (field === "nativeTurn") returned.nativeTurnId = "another-turn";
    if (field === "item") returned.itemId = "another-item";
    if (field === "run") returned.runId = "another-run";
    if (field === "reference") returned.rawEvidence.eventId = "another-event";
    if (field === "copy") returned.workingCopy.rootGeneration = "replacement";
    if (field === "lifecycle") returned.lifecycleGeneration = 2;
    if (field === "question") returned.questions[0].title = "Changed question";
    if (field === "execution") (returned as { executionAvailable: boolean }).executionAvailable = true;
    f.api.readAsyncQuestion.mockResolvedValueOnce(returned);
    expect(await f.owner.stageQuestionAnswer(f.group, ["Fast"], () => true)).toBe(false);
    expect(f.owner.snapshot().draft).toBe("Keep my existing draft.  ");
    expect(f.api.send).not.toHaveBeenCalled(); expect(f.api.reply).not.toHaveBeenCalled();
  });

  it("permits explicit retry after a read-only validation failure, with no automatic retry", async () => {
    const f = questionFixture(); f.api.readAsyncQuestion.mockRejectedValueOnce(Error("Evidence unavailable"));
    expect(await f.owner.stageQuestionAnswer(f.group, ["Fast"], () => true)).toBe(false);
    expect(f.api.readAsyncQuestion).toHaveBeenCalledTimes(1);
    expect(f.owner.snapshot().draft).toBe("Keep my existing draft.  ");
    expect(await f.owner.stageQuestionAnswer(f.group, ["Fast"], () => true)).toBe(true);
    expect(f.api.readAsyncQuestion).toHaveBeenCalledTimes(2);
  });

  it("freezes original labels/answers and accepts semantically equal reordered native fields", async () => {
    const f = questionFixture(), read = deferred<DirectQuestionEvidenceGroup>(), original = clone(f.group), answers = ["Fast"];
    f.api.readAsyncQuestion.mockReturnValueOnce(read.promise);
    const stage = f.owner.stageQuestionAnswer(f.group, answers, () => true);
    f.group.questions[0].title = "Mutated caller label"; answers[0] = "Mutated caller answer";
    read.resolve(Object.fromEntries(Object.entries(original).reverse()) as unknown as DirectQuestionEvidenceGroup);
    expect(await stage).toBe(true);
    expect(f.owner.snapshot().draft).toBe("Keep my existing draft.  \n\nWhich mode?\nFast");
  });

  it("enforces the exact combined UTF-8 draft bound without trimming or overwriting user text", async () => {
    const f = questionFixture();
    const addition = "\n\nWhich mode?\nFast";
    const remaining = 32 * 1024 - new TextEncoder().encode(addition).length;
    const draft = "é".repeat(Math.floor(remaining / 2)) + (remaining % 2 ? "x" : "");
    f.owner.setDraft(draft + "x");
    expect(await f.owner.stageQuestionAnswer(f.group, ["Fast"], () => true)).toBe(false);
    expect(f.owner.snapshot().draft).toBe(draft + "x"); expect(f.api.readAsyncQuestion).not.toHaveBeenCalled();
    f.owner.setDraft(draft);
    expect(await f.owner.stageQuestionAnswer(f.group, ["Fast"], () => true)).toBe(true);
    expect(f.owner.snapshot().draft).toBe(draft + addition);
    expect(new TextEncoder().encode(f.owner.snapshot().draft)).toHaveLength(32 * 1024);
  });

  it.each([[], [""], ["  "], ["a".repeat(4001)], ["Fast", "Extra"], ["bad\u0000answer"], ["bad\u0085answer"]].map(answers => ({ answers })))("rejects invalid or oversized answers $answers", async ({ answers }) => {
    const f = questionFixture();
    expect(await f.owner.stageQuestionAnswer(f.group, answers, () => true)).toBe(false);
    expect(f.api.readAsyncQuestion).not.toHaveBeenCalled();
  });

  it("rejects sparse answers and options without reading evidence or appending undefined", async () => {
    const f = questionFixture(), draft = f.owner.snapshot().draft;
    expect(await f.owner.stageQuestionAnswer(f.group, new Array<string>(1), () => true)).toBe(false);
    const sparseOptions = clone(f.group); sparseOptions.questions[0].options = new Array<string>(2);
    sparseOptions.questions[0].options[1] = "Thorough";
    expect(snapshotDirectQuestionGroup(sparseOptions)).toBeNull();
    expect(await f.owner.stageQuestionAnswer(sparseOptions, ["Fast"], () => true)).toBe(false);
    expect(f.api.readAsyncQuestion).not.toHaveBeenCalled();
    expect(f.owner.snapshot().draft).toBe(draft);
  });

  it("does not return a false no-mutation result or permit replay if a subscriber throws after the draft update", async () => {
    const f = questionFixture();
    const unsubscribe = f.owner.subscribe(() => { throw Error("Subscriber failed after mutation"); });
    await expect(f.owner.stageQuestionAnswer(f.group, ["Fast"], () => true)).rejects.toThrow("Subscriber failed after mutation");
    unsubscribe();
    expect(f.owner.snapshot().draft).toContain("Which mode?\nFast");
    expect(await f.owner.stageQuestionAnswer(f.group, ["Fast"], () => true)).toBe(false);
    expect(f.api.readAsyncQuestion).toHaveBeenCalledTimes(1);
  });

  it("validates bounded group shapes and returns a fresh canonical projection", () => {
    const f = questionFixture();
    for (const value of [null, [], "text", {}, { ...f.group, identity: 123 }, { ...f.group, messageSequence: Number.MAX_SAFE_INTEGER + 1 },
      { ...f.group, questions: [{ title: "Too long", options: ["x".repeat(1001)] }] }, { ...f.group, lifecycleGeneration: -1 },
      { ...f.group, questions: Array(4).fill(f.group.questions[0]) }, { ...f.group, rawEvidence: { ...f.group.rawEvidence, conversationId: "foreign" } }]) {
      expect(snapshotDirectQuestionGroup(value)).toBeNull();
    }
    const copied = snapshotDirectQuestionGroup(f.group)!;
    expect(copied.lifecycleGeneration).toBe(0);
    expect(copied).toEqual(f.group); expect(copied).not.toBe(f.group); expect(copied.questions).not.toBe(f.group.questions);
  });
});

describe("native preparation and original submission", () => {
  it("prepares once, freezes the clicked draft, and retains a newer unsent draft", async () => {
    const api = makeApi(), preparation = deferred<Awaited<ReturnType<DirectChatApi["prepare"]>>>();
    api.prepare.mockReturnValueOnce(preparation.promise);
    const owner = directChatOwner(api, scope); owner.adopt(ready()); owner.setDraft("Clicked draft");
    const sending = owner.send("copy-a"); await owner.send();
    expect(api.prepare).toHaveBeenCalledOnce(); expect(api.send).not.toHaveBeenCalled();
    expect(owner.snapshot()).toMatchObject({ busy: true, pending: null });
    const input = api.prepare.mock.calls[0][0];
    expect(input).not.toHaveProperty("commandId");
    owner.setDraft("A newer draft");
    const prepared = preparedMessageFixture(input); preparation.resolve(prepared); await sending;
    expect(api.send).toHaveBeenCalledExactlyOnceWith({ ...input, commandId: prepared.input.commandId, intentId: prepared.intentId });
    expect(owner.snapshot()).toMatchObject({ busy: false, pending: null, uncertain: false, draft: "A newer draft" });
  });

  it("a lost preparation reply permits explicit new preparation without sending the lost handle", async () => {
    const api = makeApi(); api.prepare.mockRejectedValueOnce(Error("Lost preparation reply"));
    const owner = directChatOwner(api, scope); owner.adopt(ready()); owner.setDraft("Unsubmitted message");
    await owner.send();
    expect(api.send).not.toHaveBeenCalled();
    expect(owner.snapshot()).toMatchObject({ pending: null, uncertain: false, draft: "Unsubmitted message" });
    await owner.send();
    expect(api.prepare).toHaveBeenCalledTimes(2); expect(api.send).toHaveBeenCalledOnce();
  });

  it.each(["project", "prompt", "copy", "settings", "skill", "parallel", "command", "intent"])("refuses mismatched prepared %s before submission", async field => {
    const api = makeApi();
    api.prepare.mockImplementationOnce(async input => {
      const prepared = preparedMessageFixture(input);
      if (field === "project") prepared.input.projectId = "wrong-project";
      if (field === "prompt") prepared.input.prompt += " modified";
      if (field === "copy") prepared.input.workingCopyId = "wrong-copy";
      if (field === "settings") prepared.input.settings = selection;
      if (field === "parallel") prepared.input.parallelEnabled = !input.parallelEnabled;
      if (field === "skill") prepared.input.selectedSkill = { namespace: "project", name: "Changed", version: "1", bundleHash: "b".repeat(64) };
      if (field === "command") prepared.input.commandId = "old-renderer-id";
      if (field === "intent") prepared.intentId = "restored-handle";
      return prepared;
    });
    const owner = directChatOwner(api, scope); owner.adopt(ready()); owner.setDraft("Keep draft"); await owner.send();
    expect(api.send).not.toHaveBeenCalled();
    expect(owner.snapshot()).toMatchObject({ pending: null, uncertain: false, draft: "Keep draft" });
  });

  it.each(["generic", "wrong-project", "wrong-command", "wrong-intent"])("retains original request after %s error and only reads status", async mode => {
    const api = makeApi();
    api.send.mockImplementationOnce(async input => ready({ error: "Provider error", ...(mode === "generic" ? {} : { submissionRefusal: {
      projectId: mode === "wrong-project" ? "foreign" : input.projectId,
      commandId: mode === "wrong-command" ? crypto.randomUUID() : input.commandId,
      intentId: mode === "wrong-intent" ? crypto.randomUUID() : input.intentId,
    } }) }));
    const owner = directChatOwner(api, scope); owner.adopt(ready()); owner.setDraft("Original"); await owner.send();
    const original = api.send.mock.calls[0][0];
    expect(owner.snapshot()).toMatchObject({ uncertain: true, pending: { commandId: original.commandId, intentId: original.intentId } });
    await owner.refresh(); await owner.send();
    expect(api.status).toHaveBeenCalledExactlyOnceWith({ ...scope, provider: "codex", commandId: original.commandId });
    expect(api.prepare).toHaveBeenCalledOnce(); expect(api.send).toHaveBeenCalledOnce();
  });

  it("clears only an exact live refusal, retaining the unsent draft", async () => {
    const api = makeApi();
    api.send.mockImplementationOnce(async input => ready({ error: "Disconnected", submissionRefusal: { projectId: input.projectId, commandId: input.commandId, intentId: input.intentId } }));
    const owner = directChatOwner(api, scope); owner.adopt(ready()); owner.setDraft("Keep this"); await owner.send();
    expect(owner.snapshot()).toMatchObject({ pending: null, uncertain: false, draft: "Keep this" });
    expect(api.send).toHaveBeenCalledOnce();
  });

  it.each(["parallel", "copy", "skill"])("a recovered receipt with changed %s cannot clear the original pending message", async field => {
    const api = makeApi(); api.send.mockRejectedValueOnce(Error("lost reply"));
    const owner = directChatOwner(api, scope); owner.adopt(ready()); owner.setDraft("Exact original"); await owner.send("copy-a");
    const request = api.send.mock.calls[0][0];
    const turn = { id: "turn", commandId: request.commandId, prompt: request.prompt, phase: "completed" as const, events: [], usage: null, error: null,
      requestedSettings: request.settings, workingCopyId: request.workingCopyId, parallelEnabled: field === "parallel", selectedSkill: field === "skill" ? { namespace: "project", name: "Other", version: "1", bundleHash: "b".repeat(64) } : null };
    if (field === "copy") turn.workingCopyId = "other";
    api.status.mockResolvedValueOnce(ready({ conversation: { id: "accepted", projectId: scope.projectId, title: "Original", updatedAt: 1, provider: "codex", turns: [turn] } }));
    await owner.refresh();
    expect(owner.snapshot()).toMatchObject({ uncertain: true, pending: { commandId: request.commandId }, draft: "Exact original" });
    expect(api.send).toHaveBeenCalledOnce();
  });
});

describe("operation observations independent of visible history", () => {
  const projected = (fields: Partial<Extract<NonNullable<DirectChatStatus["viewState"]>, { version: 1 }>> = {}): DirectChatStatus => ready({
    provider: "codex", conversation: { id: "accepted", projectId: scope.projectId, title: "History page", updatedAt: 1, provider: "codex", turns: [] },
    viewState: { version: 1, projectId: scope.projectId, conversationId: "accepted", provider: "codex", activeTurn: null, latestTurn: null, requestedTurn: null, ...fields },
  });
  const active = () => ({ id: "active-turn", commandId: "active-request", prompt: "Current task", phase: "running" as const, events: [], usage: null, error: null,
    requests: [{ id: "permission", kind: "command" as const, text: "Run check?", questions: [], state: "awaiting" as const, response: null, commandId: null }] });

  it("keeps Stop, reply and settings fences when the transcript page omits the current turn", async () => {
    const api = { ...makeApi(), reply: vi.fn<NonNullable<DirectChatApi["reply"]>>() };
    const turn = active(), value = projected({ activeTurn: turn, latestTurn: turn });
    api.stop.mockResolvedValue(value); api.reply.mockResolvedValue(value);
    const owner = directChatOwner(api, scope); owner.adopt(value); owner.setDraft("Do not dispatch");
    owner.setSettings(selection); owner.setParallelEnabled(true);
    await owner.send();
    expect(owner.snapshot().settings).toEqual(defaults); expect(owner.snapshot().parallelEnabled).toBe(false);
    expect(api.prepare).not.toHaveBeenCalled(); expect(api.send).not.toHaveBeenCalled();
    await owner.reply(turn.id, "permission", { kind: "approval", decision: "decline" });
    expect(api.reply).toHaveBeenCalledExactlyOnceWith({ projectId: scope.projectId, conversationId: "accepted", turnId: turn.id,
      requestId: "permission", commandId: expect.any(String), response: { kind: "approval", decision: "decline" } });
    await owner.stop();
    expect(api.stop).toHaveBeenCalledExactlyOnceWith({ projectId: scope.projectId, conversationId: "accepted", turnId: turn.id });
  });

  it("recovers the exact original receipt outside the page without redispatch or clearing a newer draft", async () => {
    const api = makeApi(); api.send.mockRejectedValueOnce(new Error("lost reply"));
    const owner = directChatOwner(api, scope); owner.adopt(ready()); owner.setDraft("Original task");
    await owner.send(); const original = api.send.mock.calls[0][0]; owner.setDraft("Later unsent work");
    const receipt = { ...active(), commandId: original.commandId, prompt: original.prompt, phase: "completed" as const,
      requests: [], requestedSettings: defaults, parallelEnabled: false };
    api.status.mockResolvedValueOnce(projected({ latestTurn: receipt, requestedTurn: receipt }));
    await owner.refresh();
    expect(owner.snapshot()).toMatchObject({ pending: null, uncertain: false, draft: "Later unsent work" });
    expect(owner.snapshot().value?.conversation?.turns).toEqual([]);
    expect(api.send).toHaveBeenCalledOnce(); expect(api.prepare).toHaveBeenCalledOnce();
  });

  it("does not recover a pending request from a visible turn when the native exact receipt is absent", async () => {
    const api = makeApi(); api.send.mockRejectedValueOnce(new Error("lost reply"));
    const owner = directChatOwner(api, scope); owner.adopt(ready()); owner.setDraft("Original task");
    await owner.send(); const original = api.send.mock.calls[0][0];
    const value = projected(); value.conversation!.turns = [{ ...active(), commandId: original.commandId, prompt: original.prompt, requestedSettings: defaults }];
    api.status.mockResolvedValueOnce(value); await owner.refresh();
    expect(owner.snapshot().pending?.commandId).toBe(original.commandId); expect(owner.snapshot().uncertain).toBe(true);
    expect(api.send).toHaveBeenCalledOnce();
  });

  it.each(["project", "conversation", "version", "missing-active"])("rejects a %s operation binding without discarding the prior observation", kind => {
    const owner = directChatOwner(makeApi(), scope), value = projected(); owner.adopt(value);
    const malformed = projected();
    if (kind === "project") malformed.viewState!.projectId = "foreign";
    if (kind === "conversation") malformed.viewState!.conversationId = "foreign";
    if (kind === "version") (malformed.viewState as unknown as { version: number }).version = 2;
    if (kind === "missing-active") delete (malformed.viewState as unknown as { activeTurn?: unknown }).activeTurn;
    expect(() => owner.adopt(malformed)).toThrow(/operation observation/);
    expect(owner.snapshot().value).toBe(value);
  });
});

describe("original recall selection", () => {
  const recall = { maxBytes: 8192, items: [{ source: { kind: "nativeObservation" as const, pin: { kind: "ordinaryChat" as const, conversationId: "evidence-conversation", commandId: "evidence-command", eventId: "evidence-event" } }, pinned: true, excluded: false }] };
  it("freezes selection and retains it after a lost reply without redispatch", async () => {
    const api = makeApi(), owner = directChatOwner(api, scope); await owner.refresh(); owner.setDraft("Use selected evidence"); owner.setRecall(recall);
    api.send.mockRejectedValueOnce(new Error("lost reply")); await owner.send();
    expect(api.send).toHaveBeenCalledTimes(1); expect(api.send.mock.calls[0][0]).toMatchObject({ recall });
    expect(owner.snapshot()).toMatchObject({ uncertain: true, pending: { recall } });
    owner.setRecall(null); expect(owner.snapshot().recall).toEqual(recall);
    await owner.refresh(); expect(api.send).toHaveBeenCalledTimes(1); expect(owner.snapshot().pending?.recall).toEqual(recall);
  });
  it("rejects a preparation that changes a pin or exclusion before any submit", async () => {
    const api = makeApi(), owner = directChatOwner(api, scope); await owner.refresh(); owner.setDraft("Use selected evidence"); owner.setRecall(recall);
    api.prepare.mockImplementationOnce(async input => { const prepared = preparedMessageFixture(input); prepared.input.recall = structuredClone(recall); prepared.input.recall.items[0].excluded = true; return prepared; });
    await owner.send(); expect(api.send).not.toHaveBeenCalled(); expect(owner.snapshot().recall).toEqual(recall); expect(owner.snapshot().draft).toBe("Use selected evidence");
  });
  it("clears only after an exact accepted receipt and rejects a mismatched recall receipt", async () => {
    const api = makeApi(), owner = directChatOwner(api, scope); await owner.refresh(); owner.setDraft("Use selected evidence"); owner.setRecall(recall);
    await owner.send(); expect(owner.snapshot().uncertain).toBe(true); expect(owner.snapshot().pending?.recall).toEqual(recall);
    const input = api.send.mock.calls[0][0]; api.status.mockResolvedValueOnce(ready({ conversation: { id: "accepted", projectId: scope.projectId, title: "Task", updatedAt: 1, provider: input.provider, turns: [{ id: "turn", commandId: input.commandId, prompt: input.prompt, phase: "completed", events: [], usage: null, error: null, requestedSettings: input.settings, parallelEnabled: input.parallelEnabled, recall: structuredClone(recall) }] } }));
    await owner.refresh(); expect(owner.snapshot()).toMatchObject({ pending: null, uncertain: false, recall: null, draft: "" }); expect(api.send).toHaveBeenCalledTimes(1);
  });
});
