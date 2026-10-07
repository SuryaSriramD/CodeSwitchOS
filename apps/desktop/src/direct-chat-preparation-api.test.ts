import { beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { createDirectChatApi } from "./direct-chat-api";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
beforeEach(() => vi.clearAllMocks());

it("prepares through a distinct native command without supplying the execution UUID", async () => {
  const api = createDirectChatApi(true);
  const input = { projectId: "project", conversationId: null, prompt: "Implement", provider: "codex" as const };
  const prepared = { intentId: "native-intent", input: { ...input, commandId: "native-command" } };
  vi.mocked(invoke).mockResolvedValueOnce(prepared);
  expect(await api.prepare(input)).toEqual(prepared);
  expect(invoke).toHaveBeenCalledExactlyOnceWith("prepare_direct_chat_message", { request: input });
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
