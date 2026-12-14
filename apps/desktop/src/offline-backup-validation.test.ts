import { describe, expect, it } from "vitest";
import { validateOfflineRequest, validateOfflineStartup, validateOfflineStatus } from "./offline-backup-validation";
import { choice, completed, id, maintenance, pristine, request, running, session, summary } from "./offline-backup-test-fixtures";
describe("offline backup validation", () => {
    it("distinguishes cold choice, maintenance and legacy ready without granting execution", () => {
        expect(validateOfflineStartup(choice()).phase).toBe("choice");
        expect(validateOfflineStartup(maintenance()).maintenanceId).toBe(session);
        expect(validateOfflineStartup({ phase: "ready", attempt: 1, error: null }).phase).toBe("ready");
        expect(() => validateOfflineStartup({ ...maintenance(), maintenanceId: null })).toThrow();
        expect(() => validateOfflineStartup({ ...choice(), maintenanceBusy: true })).toThrow();
    });
    it("keeps native admission initialization separate from workspace readiness", () => {
        const base = { phase: "ready", attempt: 1, error: null };
        const unavailable = { phase: "unavailable", original: id(91), error: "Execution admission remains unavailable." };
        expect(validateOfflineStartup({ ...base, admission: unavailable }).admission).toEqual(unavailable);
        expect(validateOfflineStartup({ ...base, admission: { phase: "ready", original: null, error: null } }).admission?.phase).toBe("ready");
        for (const admission of [ { ...unavailable, error: null }, { ...unavailable, original: "missing" }, { ...unavailable, executionAvailable: true }, { ...unavailable, phase: "ready" } ]) {
            expect(() => validateOfflineStartup({ ...base, admission })).toThrow();
        }
    });
    it.each(["pending", "inspecting", "ready", "unavailable"] as const)("accepts the native provider connection observation %s without granting execution", phase => {
        const providerConnections = { phase, original: phase === "pending" ? null : id(92), detail: phase === "unavailable" ? "Provider input remains blocked." : null };
        for (const startupPhase of ["starting", "ready", "failed"] as const) {
            const value = { phase: startupPhase, attempt: 2, error: startupPhase === "failed" ? "Native workspace recovery failed." : null, providerConnections };
            expect(validateOfflineStartup(value)).toEqual(value);
        }
    });
    it("retains the prior provider detail while a native metadata upgrade is inspecting", () => {
        const providerConnections = { phase: "inspecting", original: id(93), detail: "Current provider connections could not be proven." };
        const value = { phase: "starting", attempt: 1, error: null, providerConnections };
        expect(validateOfflineStartup(value).providerConnections).toEqual(providerConnections);
    });
    it("rejects malformed provider observations and unknown startup authority claims", () => {
        const base = { phase: "ready", attempt: 2, error: null };
        const unavailable = { phase: "unavailable", original: id(92), detail: "Provider input remains blocked." };
        for (const providerConnections of [null, {}, { ...unavailable, phase: "connected" }, { ...unavailable, original: "missing" }, { ...unavailable, original: "00000000-0000-0000-0000-000000000000" }, { ...unavailable, detail: null }, { ...unavailable, phase: "ready" }, { ...unavailable, phase: "pending" }, { ...unavailable, detail: "bad\nmessage" }, { ...unavailable, detail: "x".repeat(4097) }, { ...unavailable, executionAvailable: true }]) {
            expect(() => validateOfflineStartup({ ...base, providerConnections })).toThrow();
        }
        expect(() => validateOfflineStartup({ ...base, providerConnections: unavailable, executionAvailable: true })).toThrow();
    });
    it("accepts pristine, running and typed completed status with exact original request", () => {
        expect(validateOfflineStatus(pristine(), session).revision).toBe(0);
        expect(validateOfflineStatus(running(), session, request()).inFlight).toBe(true);
        expect(validateOfflineStatus(completed(), session, request()).operation?.state).toBe("succeeded");
    });
    it("permits a historical completed request while another native worker is live", () => {
        expect(validateOfflineStatus({ ...completed(), inFlight: true }, session, request()).operation?.state).toBe("succeeded");
    });
    it("permits Stop to race with successful publication", () => {
        const s = completed();
        s.operation!.stopRequested = true;
        expect(validateOfflineStatus(s, session).operation?.stopRequested).toBe(true);
    });
    it("rejects changed original payload, foreign session and null claimed original", () => {
        expect(() => validateOfflineStatus(completed(), session, request("choosePackage"))).toThrow();
        expect(() => validateOfflineStatus(completed(), id(99))).toThrow();
        expect(() => validateOfflineStatus(pristine(), session, request())).toThrow();
    });
    it("rejects inconsistent state, result, error and in-flight combinations", () => {
        for (const s of [{ ...running(), inFlight: false }, { ...completed(), operation: { ...completed().operation!, result: null } }, { ...completed(), operation: { ...completed().operation!, state: "failed", result: null, error: "" } }, { ...pristine(), revision: 1 }])
            expect(() => validateOfflineStatus(s, session)).toThrow();
    });
    it("rejects unsafe revisions, unknown keys, controls and oversized output", () => {
        for (const s of [{ ...completed(), revision: 769 }, { ...completed(), extra: true }, { ...completed(), selections: [{ ...completed().selections[0], displayName: "bad\nname" }] }, { ...completed(), selections: [{ ...completed().selections[0], displayName: "x".repeat(300000) }] }])
            expect(() => validateOfflineStatus(s, session)).toThrow();
    });
    it("rejects duplicate retained identifiers and more than 64 selections", () => {
        const s = completed();
        expect(() => validateOfflineStatus({ ...s, selections: [...s.selections, ...s.selections] }, session)).toThrow();
        expect(() => validateOfflineStatus({ ...s, selections: Array.from({ length: 65 }, (_, n) => ({ ...s.selections[0], selectionId: id(n + 100) })) }, session)).toThrow();
    });
    it("rejects summary authority claims, invalid hashes and resource overflows", () => {
        const req = { ...request(), operation: { kind: "backup" as const, destinationId: id(10) } };
        for (const value of [{ ...summary(req.requestId), executionAvailable: true }, { ...summary(req.requestId), managedWorkspaceContentsIncluded: "unsupported" }, { ...summary(req.requestId), keyRecoveryIncluded: true }, { ...summary(req.requestId), databaseBytes: 2 ** 40 + 1 }, { ...summary(req.requestId), blobCount: 1000001 }, { ...summary(req.requestId), databaseSha256: "A".repeat(64) }]) {
            const s = { ...pristine(), revision: 2, operation: { request: req, state: "succeeded", stopRequested: false, result: { kind: "backup", summary: value, destinationName: "Container" }, error: null } };
            expect(() => validateOfflineStatus(s, session, req)).toThrow();
        }
    });
    it("validates exact v3 root coverage while preserving old-format summaries", () => {
        const req = { ...request(), operation: { kind: "backup" as const, destinationId: id(10) } };
        const roots = ["workspaces", "peer-integrations", "learning-evaluations"].map(kind => ({ kind, included: false, entryCount: 0, plaintextBytes: 0, archiveBytes: 0 }));
        const state = (value: unknown) => ({ ...pristine(), revision: 2, operation: { request: req, state: "succeeded", stopRequested: false, result: { kind: "backup", summary: value, destinationName: "Container" }, error: null } });
        expect(validateOfflineStatus(state({ ...summary(req.requestId), formatVersion: 3, managedRoots: roots }), session, req).operation?.state).toBe("succeeded");
        for (const managedRoots of [roots.slice(0, 2), [...roots.slice(0, 2), roots[0]], roots.map((root, i) => i ? root : { ...root, archiveBytes: 1 })]) {
            expect(() => validateOfflineStatus(state({ ...summary(req.requestId), formatVersion: 3, managedRoots }), session, req)).toThrow();
        }
        expect(validateOfflineStatus(state({ ...summary(req.requestId), formatVersion: 2, managedRoots: [] }), session, req).operation?.state).toBe("succeeded");
    });
    it("binds restore output to its inspection and keeps restore and backup IDs distinct", () => {
        const packageSelection = { ...completed().selections[0], kind: "package" as const }, inspection = { sessionId: session, inspectionId: id(11), packageId: packageSelection.selectionId, summary: summary() };
        const req = { ...request(), operation: { kind: "restore" as const, inspectionId: inspection.inspectionId, destinationId: id(12) } };
        const s = { ...pristine(), revision: 2, selections: [packageSelection], inspections: [inspection], operation: { request: req, state: "succeeded" as const, stopRequested: false, result: { kind: "restored" as const, requestId: req.requestId, backup: inspection.summary, destinationName: "Recovered" }, error: null } };
        expect(validateOfflineStatus(s, session, req).operation?.result?.kind).toBe("restored");
        expect(() => validateOfflineStatus({ ...s, operation: { ...s.operation, result: { ...s.operation.result, backup: summary(id(90)) } } }, session)).toThrow();
    });
    it("requires authenticated attempt consistency and exact lookup request ID", () => {
        const req = { ...request(), operation: { kind: "lookupAttempt" as const, originalRequestId: id(40) } };
        const s = { ...pristine(), revision: 2, operation: { request: req, state: "succeeded", stopRequested: false, result: { kind: "attempt", requestId: id(40), destinationName: "Original", restoration: true, published: false, backup: null }, error: null } };
        expect(validateOfflineStatus(s, session, req).operation?.result?.kind).toBe("attempt");
        expect(() => validateOfflineStatus({ ...s, operation: { ...s.operation, result: { ...s.operation.result, published: true } } }, session)).toThrow();
        expect(() => validateOfflineStatus({ ...s, operation: { ...s.operation, result: { ...s.operation.result, requestId: id(41) } } }, session)).toThrow();
    });
    it("rejects renderer paths, keys, nil identifiers and extra operation fields", () => {
        for (const r of [{ ...request(), path: "/tmp/data" }, { ...request(), requestId: "00000000-0000-0000-0000-000000000000" }, { ...request(), operation: { kind: "backup", destinationId: id(3), key: "secret" } }])
            expect(() => validateOfflineRequest(r)).toThrow();
    });
});
