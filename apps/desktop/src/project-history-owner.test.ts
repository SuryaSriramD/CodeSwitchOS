import { describe, expect, it } from "vitest";
import type { HistoryMutationRequest, HistoryReceipt } from "@codeswitchos/shared";
import { historyOwner, mutateHistory, recoverHistory } from "./project-history-owner";
import { apiFixture, container, deferred, id, receipt, scope } from "./project-history-test-fixtures";
const mutation = (): HistoryMutationRequest => ({ kind: "import", request: { ...scope, commandId: id(10), expectedHistoryRevision: 0, previewId: id(3), previewDigest: "a".repeat(64), documentIds: [id(2)] } });
describe("history mutation recovery owner", () => {
    it("recovers an exact receipt while the original IPC never settles without admitting a second importer", async () => {
        const api = apiFixture(), original = deferred<HistoryReceipt>(), m = mutation();
        api.importProjectHistory.mockReturnValue(original.promise);
        void mutateHistory(api, m, "First", container);
        api.getProjectHistoryReceipt.mockResolvedValue(receipt(m));
        expect(await recoverHistory(api)).toBe(true);
        const owner = historyOwner(api);
        expect(owner.pending).toBeNull();
        expect(owner.running).toBe(true);
        expect(owner.last?.receipt).toEqual(receipt(m));
        expect(await mutateHistory(api, mutation(), "First", container)).toBe(false);
        expect(api.importProjectHistory).toHaveBeenCalledOnce();
    });
    it("requires a new absence read after a pending original call rejects", async () => {
        const api = apiFixture(), original = deferred<HistoryReceipt>(), m = mutation();
        api.importProjectHistory.mockReturnValue(original.promise);
        const attempt = mutateHistory(api, m, "First", container);
        await recoverHistory(api);
        expect(historyOwner(api).pending?.absent).toBe(false);
        original.reject("lost");
        await attempt;
        expect(historyOwner(api).pending?.absent).toBe(false);
        await recoverHistory(api);
        expect(historyOwner(api).pending?.absent).toBe(true);
        api.importProjectHistory.mockResolvedValue(receipt(m));
        expect(await mutateHistory(api, m, "First")).toBe(true);
        expect(api.importProjectHistory.mock.calls[1][0]).toBe(m.request);
    });
    it.each([false, undefined, 0])("rejects malformed non-null recovery %s without granting absence", async (raw) => {
        const api = apiFixture(), m = mutation();
        api.importProjectHistory.mockRejectedValue("lost");
        await mutateHistory(api, m, "First", container);
        api.getProjectHistoryReceipt.mockResolvedValue(raw);
        expect(await recoverHistory(api)).toBe(false);
        expect(historyOwner(api).pending?.absent).toBe(false);
        expect(historyOwner(api).error).not.toBeNull();
        expect(await mutateHistory(api, m, "First")).toBe(false);
    });
    it("bounds independent recovery to one outstanding read across repeated actions", async () => {
        const api = apiFixture(), read = deferred<HistoryReceipt | null>(), m = mutation();
        api.importProjectHistory.mockRejectedValue("lost");
        await mutateHistory(api, m, "First", container);
        api.getProjectHistoryReceipt.mockReturnValue(read.promise);
        const recovering = recoverHistory(api);
        expect(await recoverHistory(api)).toBe(false);
        expect(api.getProjectHistoryReceipt).toHaveBeenCalledOnce();
        read.resolve(receipt(m));
        expect(await recovering).toBe(true);
    });
    it.each(["success", "failure"] as const)("keeps recovered evidence intact after late original %s", async (outcome) => {
        const api = apiFixture(), original = deferred<HistoryReceipt>(), m = mutation();
        api.importProjectHistory.mockReturnValue(original.promise);
        const attempt = mutateHistory(api, m, "First", container);
        api.getProjectHistoryReceipt.mockResolvedValue(receipt(m));
        await recoverHistory(api);
        if (outcome === "success")
            original.resolve(receipt(m));
        else
            original.reject("late error");
        expect(await attempt).toBe(false);
        const owner = historyOwner(api);
        expect(owner.last?.receipt).toEqual(receipt(m));
        expect(owner.error).toBeNull();
        expect(owner.running).toBe(false);
    });
    it("rejects a recovered container substitution and keeps the original request", async () => {
        const api = apiFixture(), m = mutation();
        api.importProjectHistory.mockRejectedValue("lost");
        await mutateHistory(api, m, "First", container);
        api.getProjectHistoryReceipt.mockResolvedValue({ ...receipt(m), container: { ...container, sourceHash: "f".repeat(64) } });
        expect(await recoverHistory(api)).toBe(false);
        expect(historyOwner(api).pending?.mutation).toBe(m);
        expect(historyOwner(api).last).toBeNull();
    });
});
