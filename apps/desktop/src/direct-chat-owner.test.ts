import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ChatExecutionSettings, DirectChatApi, DirectChatStatus } from "./direct-chat-api";
import { directChatOwner, snapshotDirectQuestionGroup } from "./direct-chat-owner";
import type { DirectQuestionEvidenceGroup } from "./direct-async-question-api";

const defaults = { model: null, effort: null };
const selection = { model: "qualified-model", effort: "high" };
const scope = { projectId: "owner-project", conversationId: null };
const ready = (fields: Partial<DirectChatStatus> = {}): DirectChatStatus => ({ runtimeAvailable: true, signedIn: true, runtimeVersion: "test", provider: "codex", error: null, conversations: [], conversation: null, ...fields });
function makeApi() {
  return {
    status: vi.fn<DirectChatApi["status"]>().mockResolvedValue(ready()),
    send: vi.fn<DirectChatApi["send"]>().mockImplementation(async request => ready({ conversation: { id: "accepted", projectId: scope.projectId, title: "Task", updatedAt: 1, provider: request.provider, settings: request.settings,
      turns: [{ id: "turn", commandId: request.commandId, prompt: request.prompt, phase: "completed", events: [], usage: null, error: null, requestedSettings: request.settings }] } })),
    stop: vi.fn<DirectChatApi["stop"]>().mockResolvedValue(ready()),
  };
}
beforeEach(() => localStorage.clear());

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
      { id: "follow-up", commandId: request.commandId, prompt: request.prompt, phase: "completed", events: [], usage: null, error: null, requestedSettings: request.settings }] } }));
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
