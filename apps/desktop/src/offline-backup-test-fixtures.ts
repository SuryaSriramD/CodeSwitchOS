// Synthetic behavior fixtures only. The separate Rust wire fixture is root-produced.
import { vi } from "vitest";
import type { CoordinatorApi, OfflineBackupApi, OfflineRequest, OfflineSelection, OfflineStatus, OfflineSummary, StartupStatus } from "@codeswitchos/shared";
import { createDemoApi } from "./demo";
export const id = (n: number) => `10000000-0000-4000-8000-${n.toString(16).padStart(12, "0")}`;
export const session = id(1);
export const choice = (): StartupStatus => ({ phase: "choice", attempt: 0, error: null, maintenanceId: null, maintenanceBusy: false });
export const maintenance = (): StartupStatus => ({ phase: "maintenance", attempt: 0, error: null, maintenanceId: session, maintenanceBusy: false });
export const summary = (requestId = id(20)): OfflineSummary => ({ requestId, databaseBytes: 4096, databaseSha256: "a".repeat(64), schemaVersion: 1, blobCount: 2, ciphertextBytes: 128, managedWorkspaceContentsIncluded: false, keyRecoveryIncluded: false, executionAvailable: false });
export const selected = (kind: OfflineSelection["kind"], n = 10): OfflineSelection => ({ sessionId: session, selectionId: id(n), kind, displayName: `Synthetic ${kind} ${n}` });
export const pristine = (): OfflineStatus => ({ sessionId: session, revision: 0, inFlight: false, operation: null, selections: [], inspections: [] });
export function request(kind: "choosePackage" | "chooseDestination" | "chooseAttempt" = "chooseDestination", n = 2): OfflineRequest { return { sessionId: session, requestId: id(n), operation: { kind } }; }
export function running(req = request(), revision = 1): OfflineStatus { return { ...pristine(), revision, inFlight: true, operation: { request: req, state: "running", stopRequested: false, result: null, error: null } }; }
export function completed(req = request(), revision = 2): OfflineStatus {
    const value = selected(req.operation.kind === "choosePackage" ? "package" : req.operation.kind === "chooseAttempt" ? "attempt" : "destination");
    return { ...pristine(), revision, selections: [value], operation: { request: req, state: "succeeded", stopRequested: false, result: { kind: "selection", selection: value }, error: null } };
}
export function deferred<T>() { let resolve!: (value: T) => void, reject!: (error: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
export function fixture() {
    let state = pristine(), startup = maintenance(), next = 30;
    const retained = new Map<string, NonNullable<OfflineStatus["operation"]>>();
    const api: CoordinatorApi & OfflineBackupApi = {
        ...createDemoApi(), transport: "native",
        startOfflineRecoveryOperation: vi.fn(async request => ({ requestId: request.requestId, operation: request.operation, phase: "succeeded" as const, message: "Synthetic recovery complete" })),
        getOfflineRecoveryStatus: vi.fn(async request => ({ requestId: request.requestId, operation: request.operation, phase: "succeeded" as const, message: "Synthetic recovery complete" })),
        getStartupStatus: vi.fn(async () => structuredClone(startup)),
        retryStartup: vi.fn(async () => ({ phase: "ready" as const, attempt: 1, error: null, maintenanceId: null, maintenanceBusy: false })),
        enterOfflineBackup: vi.fn(async () => { startup = maintenance(); return startup; }),
        leaveOfflineBackup: vi.fn(async () => { startup = choice(); return startup; }),
        getOfflineBackupStatus: vi.fn(async (query) => {
            const saved = query.requestId ? retained.get(query.requestId) : state.operation;
            if (query.requestId && !saved)
                throw new Error("Original status unavailable");
            return structuredClone({ ...state, operation: saved ?? null });
        }),
        stopOfflineBackupOperation: vi.fn(async (query) => {
            const saved = retained.get(query.requestId);
            if (!saved)
                throw new Error("No original operation");
            saved.stopRequested = true;
            state = { ...state, revision: state.revision + 1, operation: saved };
            return structuredClone(state);
        }),
        startOfflineBackupOperation: vi.fn(async (req) => {
            const op = req.operation;
            let result: NonNullable<OfflineStatus["operation"]>["result"];
            if (op.kind === "choosePackage" || op.kind === "chooseDestination" || op.kind === "chooseAttempt") {
                const value = selected(op.kind === "choosePackage" ? "package" : op.kind === "chooseDestination" ? "destination" : "attempt", next++);
                state.selections = [...state.selections, value];
                result = { kind: "selection", selection: value };
            }
            else if (op.kind === "backup")
                result = { kind: "backup", summary: summary(req.requestId), destinationName: "Synthetic backup container" };
            else if (op.kind === "inspect") {
                const value = { sessionId: session, inspectionId: id(next++), packageId: op.packageId, summary: summary() };
                state.inspections = [...state.inspections, value];
                result = { kind: "inspection", inspection: value };
            }
            else if (op.kind === "restore")
                result = { kind: "restored", requestId: req.requestId, backup: state.inspections.find(i => i.inspectionId === op.inspectionId)!.summary, destinationName: "Synthetic restore container" };
            else
                result = { kind: "attempt", requestId: op.kind === "lookupAttempt" ? op.originalRequestId : id(70), destinationName: "Synthetic original container", restoration: true, published: false, backup: null };
            const operation = { request: structuredClone(req), state: "succeeded" as const, stopRequested: false, result, error: null };
            retained.set(req.requestId, operation);
            state = { ...state, revision: state.revision + 2, inFlight: false, operation };
            return structuredClone(state);
        }),
    };
    return { api, get state() { return state; }, setState(value: OfflineStatus) {
            state = value;
            if (value.operation)
                retained.set(value.operation.request.requestId, value.operation);
        }, setStartup(value: StartupStatus) { startup = value; } };
}
