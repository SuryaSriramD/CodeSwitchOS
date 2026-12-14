import type { OfflineInspection, OfflineOperation, OfflineRequest, OfflineResult, OfflineSelection, OfflineStatus, OfflineSummary, StartupStatus, } from "@codeswitchos/shared";
const bad = (): never => { throw new Error("Offline backup response could not be verified."); };
const bytes = (s: string) => new TextEncoder().encode(s).length;
function object(value: unknown, required: string[], optional: string[] = []): Record<string, unknown> {
    if (!value || typeof value !== "object" || Array.isArray(value))
        return bad();
    const row = value as Record<string, unknown>;
    if (required.some(key => !Object.hasOwn(row, key)) || Object.keys(row).some(key => ![...required, ...optional].includes(key)))
        return bad();
    return row;
}
function uuid(value: unknown): string {
    if (typeof value !== "string" || !/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value) || value === "00000000-0000-0000-0000-000000000000")
        return bad();
    return value;
}
function integer(value: unknown, max = Number.MAX_SAFE_INTEGER, min = 0): number {
    if (typeof value !== "number" || !Number.isSafeInteger(value) || value < min || value > max)
        return bad();
    return value;
}
function text(value: unknown, max: number): string {
    if (typeof value !== "string" || !value.trim() || bytes(value) > max || /[\u0000-\u001f\u007f-\u009f]/.test(value))
        return bad();
    return value;
}
function bool(value: unknown): boolean {
    if (typeof value !== "boolean")
        return bad();
    return value;
}
function equal(a: unknown, b: unknown): boolean {
    if (a === b)
        return true;
    if (!a || !b || typeof a !== "object" || typeof b !== "object")
        return false;
    const x = a as Record<string, unknown>, y = b as Record<string, unknown>;
    return Object.keys(x).length === Object.keys(y).length && Object.keys(x).every(key => Object.hasOwn(y, key) && equal(x[key], y[key]));
}
export const sameOfflineValue = equal;
export function validateOfflineStartup(value: unknown): StartupStatus {
    const r = object(value, ["phase", "attempt", "error"], ["maintenanceId", "maintenanceBusy", "progress", "admission", "providerConnections"]);
    if (!["choice", "maintenance", "starting", "ready", "failed"].includes(r.phase as string))
        return bad();
    integer(r.attempt);
    if (r.error !== null)
        text(r.error, 4096);
    if (r.phase === "choice" || r.phase === "maintenance") {
        if (!Object.hasOwn(r, "maintenanceId") || !Object.hasOwn(r, "maintenanceBusy") || r.attempt !== 0 || r.error !== null)
            return bad();
    }
    if (r.phase === "maintenance")
        uuid(r.maintenanceId);
    else if (r.maintenanceId !== undefined && r.maintenanceId !== null)
        return bad();
    if (r.maintenanceBusy !== undefined)
        bool(r.maintenanceBusy);
    if (r.phase !== "maintenance" && r.maintenanceBusy === true)
        return bad();
    if (r.admission !== undefined) {
        const a = object(r.admission, ["phase", "original", "error"]);
        if (!["pending", "inspecting", "ready", "unavailable"].includes(a.phase as string)) return bad();
        if (a.original !== null) uuid(a.original);
        if (a.error !== null) text(a.error, 4096);
        if ((a.phase === "unavailable") !== (a.error !== null)) return bad();
    }
    if (r.providerConnections !== undefined) {
        const p = object(r.providerConnections, ["phase", "original", "detail"]);
        if (!["pending", "inspecting", "ready", "unavailable"].includes(p.phase as string)) return bad();
        if (p.original !== null) uuid(p.original);
        if (p.detail !== null) text(p.detail, 4096);
        // An existing-profile upgrade keeps its prior detail while inspecting.
        if (p.phase === "unavailable" && p.detail === null) return bad();
        if ((p.phase === "pending" || p.phase === "ready") && p.detail !== null) return bad();
    }
    if (r.progress !== undefined && r.progress !== null) {
        if (r.phase === "choice" || r.phase === "maintenance") return bad();
        const p = object(r.progress, ["attemptId", "stage", "canCancel", "cancellationRequested", "recoveryPackage"]);
        uuid(p.attemptId);
        if (!["unlocking", "inspecting", "backingUp", "verifyingBackup", "openingStore", "migrating", "recovering"].includes(p.stage as string)) return bad();
        bool(p.canCancel); bool(p.cancellationRequested);
        if (["openingStore", "migrating", "recovering"].includes(p.stage as string) && (p.canCancel || p.cancellationRequested)) return bad();
        if (p.recoveryPackage !== null) text(p.recoveryPackage, 4096);
    }
    return structuredClone(value) as StartupStatus;
}
export function validateOfflineRequest(value: unknown): OfflineRequest {
    const r = object(value, ["sessionId", "requestId", "operation"]);
    uuid(r.sessionId);
    uuid(r.requestId);
    const kind = (r.operation as {
        kind?: unknown;
    } | null)?.kind;
    const fields: Record<string, string[]> = {
        choosePackage: [], chooseDestination: [], chooseAttempt: [], backup: ["destinationId"],
        inspect: ["packageId"], restore: ["inspectionId", "destinationId"], inspectAttempt: ["attemptId"], lookupAttempt: ["originalRequestId"],
    };
    if (typeof kind !== "string" || !Object.hasOwn(fields, kind))
        return bad();
    const op = object(r.operation, ["kind", ...fields[kind]]);
    fields[kind].forEach(key => uuid(op[key]));
    return structuredClone(value) as OfflineRequest;
}
function summary(value: unknown): OfflineSummary {
    const r = object(value, ["requestId", "databaseBytes", "databaseSha256", "schemaVersion", "blobCount", "ciphertextBytes", "managedWorkspaceContentsIncluded", "keyRecoveryIncluded", "executionAvailable"], ["formatVersion", "managedRoots"]);
    uuid(r.requestId);
    integer(r.databaseBytes, 2 ** 40, 1);
    integer(r.schemaVersion);
    integer(r.blobCount, 1000000);
    integer(r.ciphertextBytes, 2 ** 46);
    if (typeof r.databaseSha256 !== "string" || !/^[0-9a-f]{64}$/.test(r.databaseSha256) || typeof r.managedWorkspaceContentsIncluded !== "boolean" || r.keyRecoveryIncluded !== false || r.executionAvailable !== false)
        return bad();
    if (r.formatVersion !== undefined || r.managedRoots !== undefined) {
        const version = integer(r.formatVersion, 3, 1);
        if (!Array.isArray(r.managedRoots) || r.managedRoots.length > 3) return bad();
        const seen = new Set<string>();
        for (const item of r.managedRoots) {
            const root = object(item, ["kind", "included", "entryCount", "plaintextBytes", "archiveBytes"]);
            if (!["workspaces", "peer-integrations", "learning-evaluations"].includes(root.kind as string) || seen.has(root.kind as string)) return bad();
            seen.add(root.kind as string); bool(root.included); integer(root.entryCount); integer(root.plaintextBytes); integer(root.archiveBytes);
            if (!root.included && (root.entryCount !== 0 || root.plaintextBytes !== 0 || root.archiveBytes !== 0)) return bad();
        }
        if (version === 3 && seen.size !== 3) return bad();
    }
    return value as OfflineSummary;
}
function selection(value: unknown, session: string): OfflineSelection {
    const r = object(value, ["sessionId", "selectionId", "kind", "displayName"]);
    if (uuid(r.sessionId) !== session || !["package", "destination", "attempt"].includes(r.kind as string))
        return bad();
    uuid(r.selectionId);
    text(r.displayName, 256);
    return value as OfflineSelection;
}
function inspection(value: unknown, session: string): OfflineInspection {
    const r = object(value, ["sessionId", "inspectionId", "packageId", "summary"]);
    if (uuid(r.sessionId) !== session)
        return bad();
    uuid(r.inspectionId);
    uuid(r.packageId);
    summary(r.summary);
    return value as OfflineInspection;
}
function result(value: unknown, request: OfflineRequest): OfflineResult {
    const k = (value as {
        kind?: unknown;
    } | null)?.kind;
    const op = request.operation;
    const chooseKind: Partial<Record<OfflineOperation["kind"], OfflineSelection["kind"]>> = { choosePackage: "package", chooseDestination: "destination", chooseAttempt: "attempt" };
    switch (k) {
        case "selection": {
            const r = object(value, ["kind", "selection"]), selected = selection(r.selection, request.sessionId);
            if (selected.kind !== chooseKind[op.kind])
                return bad();
            break;
        }
        case "cancelled":
            object(value, ["kind"]);
            if (!chooseKind[op.kind])
                return bad();
            break;
        case "backup": {
            const r = object(value, ["kind", "summary", "destinationName"]);
            if (op.kind !== "backup" || summary(r.summary).requestId !== request.requestId)
                return bad();
            text(r.destinationName, 256);
            break;
        }
        case "inspection": {
            const r = object(value, ["kind", "inspection"]);
            if (op.kind !== "inspect" || inspection(r.inspection, request.sessionId).packageId !== op.packageId)
                return bad();
            break;
        }
        case "restored": {
            const r = object(value, ["kind", "requestId", "backup", "destinationName"]);
            if (op.kind !== "restore" || uuid(r.requestId) !== request.requestId)
                return bad();
            summary(r.backup);
            text(r.destinationName, 256);
            break;
        }
        case "attempt": {
            const r = object(value, ["kind", "requestId", "destinationName", "restoration", "published", "backup"]);
            uuid(r.requestId);
            text(r.destinationName, 256);
            bool(r.restoration);
            bool(r.published);
            if (op.kind !== "inspectAttempt" && op.kind !== "lookupAttempt")
                return bad();
            if (op.kind === "lookupAttempt" && r.requestId !== op.originalRequestId)
                return bad();
            if (r.published !== (r.backup !== null))
                return bad();
            if (r.backup !== null) {
                const saved = summary(r.backup);
                if (!r.restoration && saved.requestId !== r.requestId)
                    return bad();
            }
            break;
        }
        default: return bad();
    }
    return value as OfflineResult;
}
export function validateOfflineStatus(value: unknown, sessionId: string, expected?: OfflineRequest): OfflineStatus {
    if (bytes(JSON.stringify(value) ?? "") > 256 * 1024)
        return bad();
    const r = object(value, ["sessionId", "revision", "inFlight", "operation", "selections", "inspections"]);
    if (uuid(r.sessionId) !== uuid(sessionId))
        return bad();
    integer(r.revision, 768);
    bool(r.inFlight);
    if (!Array.isArray(r.selections) || r.selections.length > 64 || !Array.isArray(r.inspections) || r.inspections.length > 64)
        return bad();
    const selections = r.selections.map(v => selection(v, sessionId)), inspections = r.inspections.map(v => inspection(v, sessionId));
    if (new Set(selections.map(v => v.selectionId)).size !== selections.length || new Set(inspections.map(v => v.inspectionId)).size !== inspections.length)
        return bad();
    for (const i of inspections)
        if (!selections.some(s => s.selectionId === i.packageId && s.kind === "package"))
            return bad();
    if (r.operation === null) {
        if (expected || r.revision !== 0 || r.inFlight || selections.length || inspections.length)
            return bad();
    }
    else {
        const o = object(r.operation, ["request", "state", "stopRequested", "result", "error"]);
        const request = validateOfflineRequest(o.request);
        if (request.sessionId !== sessionId || (expected && !equal(request, expected)) || r.revision === 0)
            return bad();
        bool(o.stopRequested);
        if (o.state === "running") {
            if (r.inFlight !== true || o.result !== null || o.error !== null)
                return bad();
        }
        else if (o.state === "succeeded") {
            if (o.error !== null)
                return bad();
            const data = result(o.result, request);
            if (data.kind === "selection" && !selections.some(s => equal(s, data.selection)))
                return bad();
            if (data.kind === "inspection" && !inspections.some(i => equal(i, data.inspection)))
                return bad();
            if (data.kind === "restored" && request.operation.kind === "restore") {
                const id = request.operation.inspectionId, original = inspections.find(i => i.inspectionId === id);
                if (!original || !equal(original.summary, data.backup))
                    return bad();
            }
        }
        else if (o.state === "failed") {
            if (o.result !== null)
                return bad();
            text(o.error, 1024);
        }
        else
            return bad();
    }
    return structuredClone(value) as OfflineStatus;
}
