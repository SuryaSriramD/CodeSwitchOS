import { describe, expect, it } from "vitest";
import wire from "./fixtures/offline-backup-native-wire.json";
import { validateOfflineStatus } from "./offline-backup-validation";
const expectedNames = ["pristine", "selected", "backup", "inspected", "restored", "attempt", "restoreAttempt", "running", "historicalWhileRunning", "stopped", "failed", "cancelled", "rejected"];
function actual(name: string) {
    const row = wire.cases.find(entry => entry.name === name);
    if (!row)
        throw new Error(`Missing actual native case ${name}`);
    return validateOfflineStatus(row.status, row.status.sessionId);
}
describe("actual offline backup native wire", () => {
    it("decodes every original encrypted native case with explicit synthetic provenance", () => {
        expect(wire.schemaVersion).toBe(1);
        expect(wire.sourceTest).toBe("offline_backup::tests::encrypted_backup_inspect_restore_and_original_lookup_export_actual_wire");
        expect(wire.provenance).toEqual({ kind: "synthetic-encrypted-offline-maintenance", productionQualified: false, keychainAccessed: false, guiInvoked: false });
        expect(wire.cases.map(row => row.name)).toEqual(expectedNames);
        for (const name of expectedNames)
            expect(actual(name).sessionId).toBeTruthy();
    });
    it("binds backup inspection restored data and both original attempts to their real receipts", () => {
        const backup = actual("backup").operation!, inspected = actual("inspected").operation!, restored = actual("restored").operation!;
        expect(backup.result?.kind).toBe("backup");
        expect(inspected.result?.kind).toBe("inspection");
        expect(restored.result?.kind).toBe("restored");
        if (backup.result?.kind !== "backup" || inspected.result?.kind !== "inspection" || restored.result?.kind !== "restored")
            throw new Error("Wrong original result");
        expect(inspected.result.inspection.summary).toEqual(backup.result.summary);
        expect(restored.result.backup).toEqual(backup.result.summary);
        expect(restored.result.requestId).toBe(restored.request.requestId);
        expect(restored.result.requestId).not.toBe(restored.result.backup.requestId);
        for (const [name, original, restoration] of [["attempt", backup, false], ["restoreAttempt", restored, true]] as const) {
            const attempt = actual(name).operation!.result;
            expect(attempt).toMatchObject({ kind: "attempt", requestId: original.request.requestId, restoration, published: true, backup: backup.result.summary });
        }
        expect(backup.result.summary).toMatchObject({ managedWorkspaceContentsIncluded: false, keyRecoveryIncluded: false, executionAvailable: false });
    });
    it("keeps held-worker Stop and historical completion separate from physical termination", () => {
        const historical = actual("historicalWhileRunning"), stopped = actual("stopped"), failed = actual("failed");
        expect(historical.inFlight).toBe(true);
        expect(historical.operation?.state).toBe("succeeded");
        expect(historical.operation?.request).toEqual(actual("backup").operation?.request);
        expect(stopped.inFlight).toBe(true);
        expect(stopped.operation).toMatchObject({ state: "running", stopRequested: true, result: null, error: null });
        expect(failed.inFlight).toBe(false);
        expect(failed.operation).toMatchObject({ state: "failed", result: null });
        expect(failed.operation?.request).toEqual(stopped.operation?.request);
        expect(actual("cancelled").operation?.result).toEqual({ kind: "cancelled" });
        const rejected = actual("rejected"), original = rejected.operation!.request;
        expect(rejected.inFlight).toBe(false);
        expect(rejected.operation).toMatchObject({ state: "failed", result: null, stopRequested: false });
        expect(rejected.operation?.error).toEqual(expect.any(String));
        expect(original.operation.kind).toBe("inspect");
        if (original.operation.kind !== "inspect")
            throw new Error("Wrong rejected original request");
        const invalidPackageId = original.operation.packageId;
        expect(rejected.selections.find(selection => selection.selectionId === invalidPackageId)?.kind).toBe("destination");
        const raw = wire.cases.find(row => row.name === "rejected")!.status;
        expect(validateOfflineStatus(raw, rejected.sessionId, original).operation?.request).toEqual(original);
        expect(() => validateOfflineStatus(raw, rejected.sessionId, { ...original, operation: { kind: "choosePackage" } })).toThrow();
    });
});
