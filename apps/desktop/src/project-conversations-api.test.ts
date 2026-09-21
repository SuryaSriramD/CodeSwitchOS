import { describe, expect, it, vi } from "vitest";
import { createProjectConversationsApi } from "./project-conversations-api";
import { request, scope } from "./project-conversations-test-fixtures";

describe("conversation IPC adapter", () => {
  it("wraps all three exact native commands with only request", async () => {
    const invoke = vi.fn().mockResolvedValue(null);
    const api = createProjectConversationsApi(invoke);
    const original = request();
    await api.getConversationCatalog(scope);
    await api.changeConversation(original);
    await api.getConversationReceipt(original);
    expect(invoke.mock.calls).toEqual([
      ["get_conversation_catalog", { request: scope }],
      ["change_conversation", { request: original }],
      ["get_conversation_receipt", { request: original }],
    ]);
    expect(invoke.mock.calls[1][1].request).toBe(original);
    expect(invoke.mock.calls[2][1].request).toBe(original);
  });
  it("propagates native rejection without a demo fallback", async () => {
    const error = new Error("locked");
    const api = createProjectConversationsApi(vi.fn().mockRejectedValue(error));
    await expect(api.changeConversation(request())).rejects.toBe(error);
  });
  it("reports all browser capabilities as unavailable", async () => {
    const api = createProjectConversationsApi(null);
    await expect(api.getConversationCatalog(scope)).rejects.toThrow("desktop app");
    await expect(api.changeConversation(request())).rejects.toThrow("desktop app");
    await expect(api.getConversationReceipt(request())).rejects.toThrow("desktop app");
  });
});
