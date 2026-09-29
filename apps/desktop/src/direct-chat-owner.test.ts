import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ChatExecutionSettings, DirectChatApi, DirectChatStatus } from "./direct-chat-api";
import { directChatOwner } from "./direct-chat-owner";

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
