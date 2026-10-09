import { describe, expect, it, vi } from "vitest";
import { createChatArchiveApi } from "./chat-archive-api";
describe("checkpoint search native adapter", () => {
  it("passes the explicit title query and exact reference to distinct read-only native routes", async () => {
    const invoke = vi.fn().mockResolvedValue({ state: "unavailable", reason: "Fixture" });
    const api = createChatArchiveApi(invoke);
    const request = { projectId: "p", query: "title", provider: null, conversationId: null, cursor: null, limit: 8 };
    await api.searchCheckpointEvidence(request);
    expect(invoke).toHaveBeenLastCalledWith("search_direct_chat_checkpoints", { request });
    const reference = { projectId: "p", conversationId: "c", checkpointCommandId: "r", expectedDigest: "d", headerSource: { epoch: "e", revision: "1", lifecycleRevision: "0", canonicalBodySha256: "h", canonicalBodyBytes: "1" }, handoffSource: null };
    await api.readSearchedCheckpointEvidence({ reference });
    expect(invoke).toHaveBeenLastCalledWith("read_searched_direct_chat_checkpoint", { request: { reference } });
  });
  it("does not fabricate demo discoveries or invoke any route at construction", async () => {
    const invoke = vi.fn(); createChatArchiveApi(invoke); expect(invoke).not.toHaveBeenCalled();
    await expect(createChatArchiveApi(null).searchCheckpointEvidence({ projectId: "p", query: "title", provider: null, conversationId: null, cursor: null, limit: 8 })).rejects.toThrow("native desktop");
  });
});
