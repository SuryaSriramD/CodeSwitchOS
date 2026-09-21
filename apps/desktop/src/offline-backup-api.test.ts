import { describe, expect, it, vi } from "vitest";
import { createOfflineBackupApi } from "./offline-backup-api";
import { createDemoApi } from "./demo";
import { request, session } from "./offline-backup-test-fixtures";
describe("offline backup API", () => {
    it("maps all five native commands with their exact request wrappers", async () => {
        const invoke = vi.fn().mockResolvedValue({ marker: "original" }), api = createOfflineBackupApi(invoke);
        const original = request(), query = { sessionId: session, requestId: original.requestId };
        expect(await api.enterOfflineBackup()).toEqual({ marker: "original" });
        await api.leaveOfflineBackup({ sessionId: session });
        await api.startOfflineBackupOperation(original);
        await api.getOfflineBackupStatus(query);
        await api.stopOfflineBackupOperation(query);
        expect(invoke.mock.calls).toEqual([
            ["enter_offline_backup"], ["leave_offline_backup", { request: { sessionId: session } }],
            ["start_offline_backup_operation", { request: original }], ["get_offline_backup_status", { request: query }], ["stop_offline_backup_operation", { request: query }],
        ]);
    });
    it("preserves original native errors without fabricating completion", async () => {
        const api = createOfflineBackupApi(vi.fn().mockRejectedValue("original unavailable"));
        await expect(api.startOfflineBackupOperation(request())).rejects.toEqual("original unavailable");
        await expect(api.getOfflineBackupStatus({ sessionId: session })).rejects.toEqual("original unavailable");
    });
    it("explicitly refuses every offline method in browser preview", async () => {
        const api = createDemoApi();
        for (const promise of [api.enterOfflineBackup!(), api.leaveOfflineBackup!({ sessionId: session }), api.startOfflineBackupOperation!(request()), api.getOfflineBackupStatus!({ sessionId: session }), api.stopOfflineBackupOperation!({ sessionId: session, requestId: request().requestId })])
            await expect(promise).rejects.toThrow(/native application/);
    });
});
