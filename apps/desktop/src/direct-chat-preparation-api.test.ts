import { beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { createDirectChatApi } from "./direct-chat-api";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
beforeEach(() => vi.clearAllMocks());

it("uses caller-retained preparation identity for all native controls", async () => {
  const api = createDirectChatApi(true);
  const identity = { sessionId: "session", requestId: "original" };
  const request = { ...identity, request: { projectId: "project", conversationId: null, prompt: "Implement", provider: "codex" as const } };
  await api.preparation!.session(); await api.preparation!.submit(request); await api.preparation!.status(identity);
  await api.preparation!.list(); await api.preparation!.stop(identity); await api.preparation!.acknowledge({ ...identity, publication: "publication" });
  expect(vi.mocked(invoke).mock.calls).toEqual([
    ["get_direct_chat_preparation_session"], ["submit_direct_chat_preparation", { request }],
    ["get_direct_chat_preparation", { request: identity }], ["list_direct_chat_preparations"],
    ["stop_direct_chat_preparation", { request: identity }], ["acknowledge_direct_chat_preparation", { request: { ...identity, publication: "publication" } }],
  ]);
});
it("cannot fall back to the old native preparation route", async () => {
  await expect(createDirectChatApi(true).prepare({ projectId: "project", conversationId: null, prompt: "Implement" })).rejects.toThrow(/original native/);
  expect(invoke).not.toHaveBeenCalled();
});

it("submits the retained native handle separately from frozen input exactly once", async () => {
  const api = createDirectChatApi(true);
  const input = { projectId: "project", conversationId: null, prompt: "Implement", provider: "claude" as const, commandId: "native-command" };
  await api.send({ ...input, intentId: "native-intent" });
  expect(invoke).toHaveBeenCalledExactlyOnceWith("send_direct_chat_message", { request: { input, intentId: "native-intent" } });
});

it("browser-only preparation creates no native execution handle", async () => {
  await expect(createDirectChatApi(false).prepare({ projectId: "project", conversationId: null, prompt: "Implement" })).rejects.toThrow(/desktop app/);
  expect(invoke).not.toHaveBeenCalled();
});
