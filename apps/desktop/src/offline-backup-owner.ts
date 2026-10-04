import type { CoordinatorApi, OfflineInspection, OfflineOperation, OfflineOperationStatus, OfflineRequest, OfflineSelection, OfflineStatus, StartupStatus, } from "@codeswitchos/shared";
import { sameOfflineValue, validateOfflineRequest, validateOfflineStartup, validateOfflineStatus } from "./offline-backup-validation";
// Physical waits outlive component/API replacement. Status and Stop have independent slots.
const listeners = new Set<() => void>();
let version = 0;
let mutation: symbol | null = null;
let statusRead: symbol | null = null;
let startupRead: symbol | null = null;
let stopWait: symbol | null = null;
let startupStopWait: symbol | null = null;
function changed() {
    version++;
    for (const listener of listeners)
        listener();
}
export const subscribeOffline = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
export const offlineVersion = () => version;
export const offlineMutationBusy = () => mutation !== null;
export const offlineStatusBusy = () => statusRead !== null;
export const offlineStopBusy = () => stopWait !== null;
export const offlineStartupBusy = () => startupRead !== null;
const owners = new WeakMap<CoordinatorApi, OfflineBackupOwner>();
export function offlineOwner(api: CoordinatorApi) {
    let owner = owners.get(api);
    if (!owner) {
        owner = new OfflineBackupOwner(api);
        owners.set(api, owner);
    }
    return owner;
}
export class OfflineBackupOwner {
    startup: StartupStatus | null = null;
    status: OfflineStatus | null = null;
    original: OfflineRequest | null = null;
    operation: OfflineOperationStatus | null = null;
    activeStatus: OfflineStatus | null = null;
    activeError: string | null = null;
    private activeFresh = false;
    private nativeRevision = 0;
    error: string | null = null;
    fresh = false;
    selectedPackage: OfflineSelection | null = null;
    destination: OfflineSelection | null = null;
    attempt: OfflineSelection | null = null;
    inspection: OfflineInspection | null = null;
    lastWrite: OfflineRequest | null = null;
    private epoch = 0;
    private startupObservation = 0;
    private idleStartup: {
        sessionId: string;
        requestId: string | null;
    } | null = null;
    departedUnknown: {
        request: OfflineRequest;
        destinationName: string | null;
    } | null = null;
    private usedDestinations = new Set<string>();
    private applied = new Set<string>();
    constructor(readonly api: CoordinatorApi) { }
    get available() {
        return this.api.transport === "native" && [this.api.enterOfflineBackup, this.api.leaveOfflineBackup,
            this.api.startOfflineBackupOperation, this.api.getOfflineBackupStatus, this.api.stopOfflineBackupOperation].every(fn => typeof fn === "function");
    }
    get sessionId() { return this.startup?.phase === "maintenance" ? this.startup.maintenanceId ?? null : null; }
    get unresolved() { return !!this.original && (!this.operation || this.operation.state === "running"); }
    private originalStillPending(request: OfflineRequest) { return sameOfflineValue(this.original, request) && (!this.operation || this.operation.state === "running"); }
    get statusCurrent() { return this.fresh && this.status?.revision === this.nativeRevision; }
    get activeCurrent() { return this.activeFresh && this.activeStatus?.revision === this.nativeRevision; }
    get canStart() { return this.available && !!this.sessionId && !mutation && this.statusCurrent && !this.status?.inFlight && !this.unresolved; }
    get startupConfirmsIdle() { return !!this.idleStartup && this.idleStartup.sessionId === this.sessionId && this.idleStartup.requestId === (this.original?.requestId ?? null); }
    get canLeave() { return this.available && !!this.sessionId && !mutation && ((this.statusCurrent && !this.status?.inFlight && !this.unresolved) || this.startupConfirmsIdle); }
    get destinationUsable() { return !!this.destination && !this.usedDestinations.has(this.destination.selectionId); }
    get canRestore() { return this.canStart && this.destinationUsable && !!this.inspection && this.inspection.packageId === this.selectedPackage?.selectionId; }
    get canStop() {
        const observed = this.activeStatus?.operation;
        const observedTerminal = observed && sameOfflineValue(observed.request, this.original) && observed.state !== "running";
        return this.available && !!this.original && !observedTerminal && this.operation?.state !== "succeeded" && this.operation?.state !== "failed" && !stopWait;
    }
    get canStopObserved() {
        const observed = this.activeStatus;
        return this.available && !!this.sessionId && !!observed && observed.sessionId === this.sessionId && this.activeCurrent &&
            observed.inFlight && observed.operation?.state === "running" && !observed.operation.stopRequested && !stopWait;
    }
    adoptStartup(raw: unknown) {
        const next = validateOfflineStartup(raw);
        if (this.startup && next.attempt < this.startup.attempt)
            return false;
        // Ordinary startup never returns to the cold choice in this process.
        if (this.startup && ["starting", "ready", "failed"].includes(this.startup.phase) && ["choice", "maintenance"].includes(next.phase))
            return false;
        if (this.startup?.phase === "ready" && next.phase !== "ready")
            return false;
        if (this.sessionId !== (next.phase === "maintenance" ? next.maintenanceId : null)) {
            if (this.original && this.unresolved) {
                const op = this.original.operation;
                this.departedUnknown = { request: structuredClone(this.original), destinationName: (op.kind === "backup" || op.kind === "restore") ? this.status?.selections.find(s => s.selectionId === op.destinationId)?.displayName ?? null : null };
            }
            this.idleStartup = null;
            this.epoch++;
            this.status = null;
            this.activeStatus = null;
            this.activeError = null;
            this.activeFresh = false;
            this.nativeRevision = 0;
            this.original = null;
            this.operation = null;
            this.selectedPackage = null;
            this.destination = null;
            this.attempt = null;
            this.inspection = null;
            this.lastWrite = null;
            this.usedDestinations.clear();
            this.applied.clear();
            this.fresh = false;
        }
        this.startupObservation++;
        this.startup = next;
        this.error = null;
        changed();
        return true;
    }
    async readStartup(): Promise<StartupStatus | null> {
        if (startupRead)
            return null;
        const token = Symbol(), epoch = this.epoch, observation = this.startupObservation;
        const originalRequestId = this.original?.requestId ?? null;
        this.idleStartup = null;
        startupRead = token;
        changed();
        try {
            const next = validateOfflineStartup(await this.api.getStartupStatus());
            if (epoch !== this.epoch || observation !== this.startupObservation)
                return this.startup;
            const accepted = this.adoptStartup(next);
            if (accepted && next.phase === "maintenance" && next.maintenanceBusy === false && originalRequestId === (this.original?.requestId ?? null)) {
                this.idleStartup = { sessionId: next.maintenanceId!, requestId: originalRequestId };
                changed();
            }
            return this.startup;
        }
        catch {
            if (epoch === this.epoch && observation === this.startupObservation) {
                this.error = "Startup status could not be verified. Refresh status explicitly.";
                changed();
            }
            return null;
        }
        finally {
            if (startupRead === token)
                startupRead = null;
            changed();
        }
    }
    async startupAction(kind: "open" | "enter" | "leave") {
        if (mutation || (kind !== "open" && !this.available))
            return false;
        if (kind === "enter" && this.startup?.phase !== "choice")
            return false;
        if (kind === "leave" && !this.canLeave)
            return false;
        if (kind === "open" && !["choice", "failed"].includes(this.startup?.phase ?? ""))
            return false;
        const token = Symbol(), sessionId = this.sessionId, epoch = this.epoch, observation = this.startupObservation;
        mutation = token;
        this.idleStartup = null;
        this.error = null;
        changed();
        try {
            const raw = kind === "open" ? await this.api.retryStartup() : kind === "enter" ? await this.api.enterOfflineBackup!() : await this.api.leaveOfflineBackup!({ sessionId: sessionId! });
            const next = validateOfflineStartup(raw);
            if ((kind === "enter" && next.phase !== "maintenance") || (kind === "leave" && next.phase !== "choice") || (kind === "open" && !["starting", "ready", "failed"].includes(next.phase)))
                throw new Error();
            // A later authenticated observation owns the visible startup state.
            // An identical ACK can finish its await without replacing that state.
            if (epoch !== this.epoch || observation !== this.startupObservation)
                return sameOfflineValue(next, this.startup);
            return this.adoptStartup(next);
        }
        catch {
            if (epoch === this.epoch && observation === this.startupObservation) {
                this.error = "The startup action was not confirmed. Refresh startup status before another action.";
                changed();
            }
            return false;
        }
        finally {
            if (mutation === token)
                mutation = null;
            changed();
        }
    }
    get canCancelStartup() {
        return this.api.transport === "native" && !startupStopWait && this.startup?.phase === "starting"
            && this.startup.progress?.canCancel === true && !this.startup.progress.cancellationRequested;
    }
    async cancelStartup() {
        if (!this.canCancelStartup) return false;
        const token = Symbol(), attempt = this.startup!.attempt, attemptId = this.startup!.progress!.attemptId;
        startupStopWait = token; this.error = null; changed();
        try {
            const next = validateOfflineStartup(await this.api.cancelStartup({ attempt, attemptId }));
            if (next.attempt !== attempt || next.phase !== "starting" || next.progress?.attemptId !== attemptId || !next.progress.cancellationRequested) throw new Error();
            if (this.startup?.attempt !== attempt || this.startup.phase !== "starting") return false;
            return this.adoptStartup(next);
        } catch {
            if (this.startup?.attempt === attempt && this.startup.phase === "starting") {
                this.error = "Startup cancellation was not confirmed. Refresh status to inspect the original attempt.";
            }
            return false;
        } finally {
            if (startupStopWait === token) startupStopWait = null;
            changed();
        }
    }
    private checkedStatus(raw: unknown, session: string, expected?: OfflineRequest) {
        const next = validateOfflineStatus(raw, session, expected);
        if (this.sessionId !== session || next.revision < this.nativeRevision)
            return null;
        const op = next.operation;
        if (op && this.original && op.request.requestId === this.original.requestId && !sameOfflineValue(op.request, this.original))
            throw new Error();
        for (const retained of [this.operation, this.activeStatus?.operation]) {
            if (op && retained && op.request.requestId === retained.request.requestId &&
                (!sameOfflineValue(op.request, retained.request) || (retained.state !== "running" && !sameOfflineValue(op, retained))))
                throw new Error();
        }
        this.nativeRevision = next.revision;
        if (next.inFlight)
            this.idleStartup = null;
        return next;
    }
    private accept(raw: unknown, session: string, expected?: OfflineRequest) {
        const next = this.checkedStatus(raw, session, expected);
        if (!next)
            return false;
        const op = next.operation;
        this.status = next;
        this.fresh = true;
        this.error = null;
        if (op && (!this.original || sameOfflineValue(op.request, this.original))) {
            this.original = op.request;
            this.operation = op;
            if (op.request.operation.kind === "backup" || op.request.operation.kind === "restore") {
                this.lastWrite = op.request;
                this.usedDestinations.add(op.request.operation.destinationId);
            }
            if (op.state === "succeeded" && !this.applied.has(op.request.requestId)) {
                this.applied.add(op.request.requestId);
                const result = op.result!;
                if (result.kind === "selection") {
                    if (result.selection.kind === "package") {
                        this.selectedPackage = result.selection;
                        this.inspection = null;
                    }
                    else if (result.selection.kind === "destination")
                        this.destination = result.selection;
                    else
                        this.attempt = result.selection;
                }
                else if (result.kind === "inspection" && result.inspection.packageId === this.selectedPackage?.selectionId)
                    this.inspection = result.inspection;
            }
        }
        changed();
        return true;
    }
    private acceptActive(raw: unknown, session: string, expected?: OfflineRequest) {
        const next = this.checkedStatus(raw, session, expected);
        if (!next)
            return false;
        // Observation never replaces the original request, its recovery, or form choices.
        this.activeStatus = next;
        this.activeFresh = true;
        this.activeError = null;
        changed();
        return true;
    }
    async inspectActive() {
        const session = this.sessionId;
        if (!session || !this.available || statusRead)
            return false;
        const epoch = this.epoch, token = Symbol();
        statusRead = token;
        this.activeFresh = false;
        this.activeError = null;
        changed();
        try {
            const raw = await this.api.getOfflineBackupStatus!({ sessionId: session });
            if (epoch !== this.epoch)
                return false;
            return this.acceptActive(raw, session);
        }
        catch {
            if (epoch === this.epoch) {
                this.activeError = "The active operation could not be verified. Inspect it again before requesting Stop.";
                changed();
            }
            return false;
        }
        finally {
            if (statusRead === token)
                statusRead = null;
            changed();
        }
    }
    async stopObserved() {
        if (!this.canStopObserved || !this.activeStatus?.operation)
            return false;
        const expected = structuredClone(this.activeStatus.operation.request), epoch = this.epoch, token = Symbol();
        stopWait = token;
        changed();
        try {
            const raw = await this.api.stopOfflineBackupOperation!({ sessionId: expected.sessionId, requestId: expected.requestId });
            if (epoch !== this.epoch || !sameOfflineValue(this.activeStatus?.operation?.request, expected))
                return false;
            return this.acceptActive(raw, expected.sessionId, expected);
        }
        catch {
            if (epoch === this.epoch && sameOfflineValue(this.activeStatus?.operation?.request, expected)) {
                this.activeFresh = false;
                this.activeError = "Stop for the observed operation was not confirmed. Inspect the active operation again.";
                changed();
            }
            return false;
        }
        finally {
            if (stopWait === token)
                stopWait = null;
            changed();
        }
    }
    async refresh() {
        const session = this.sessionId;
        if (!session || !this.available || statusRead)
            return false;
        const expected = this.original ? structuredClone(this.original) : undefined;
        const epoch = this.epoch, token = Symbol();
        statusRead = token;
        changed();
        try {
            const raw = await this.api.getOfflineBackupStatus!({ sessionId: session, ...(expected ? { requestId: expected.requestId } : {}) });
            if (epoch !== this.epoch)
                return false;
            return this.accept(raw, session, expected);
        }
        catch {
            if (epoch === this.epoch) {
                this.fresh = false;
                this.error = "Operation status could not be verified. The original request is retained; refresh its status.";
                changed();
            }
            return false;
        }
        finally {
            if (statusRead === token)
                statusRead = null;
            changed();
        }
    }
    async start(operation: OfflineOperation) {
        if (!this.canStart)
            return false;
        if ((operation.kind === "backup" || operation.kind === "restore") && (!this.destinationUsable || operation.destinationId !== this.destination?.selectionId))
            return false;
        if (operation.kind === "restore" && (!this.canRestore || operation.inspectionId !== this.inspection?.inspectionId))
            return false;
        if (operation.kind === "inspect" && operation.packageId !== this.selectedPackage?.selectionId)
            return false;
        if (operation.kind === "inspectAttempt" && operation.attemptId !== this.attempt?.selectionId)
            return false;
        if (operation.kind === "lookupAttempt" && operation.originalRequestId !== this.lastWrite?.requestId)
            return false;
        const request = validateOfflineRequest({ sessionId: this.sessionId, requestId: crypto.randomUUID(), operation });
        const epoch = this.epoch, token = Symbol();
        mutation = token;
        this.idleStartup = null;
        this.original = request;
        this.activeFresh = false;
        this.operation = null;
        this.error = null;
        if (operation.kind === "backup" || operation.kind === "restore") {
            this.lastWrite = request;
            this.usedDestinations.add(operation.destinationId);
        }
        changed();
        try {
            const raw = await this.api.startOfflineBackupOperation!(structuredClone(request));
            if (epoch !== this.epoch || !sameOfflineValue(this.original, request))
                return false;
            return this.accept(raw, request.sessionId, request);
        }
        catch {
            if (epoch === this.epoch && this.originalStillPending(request)) {
                this.error = "The original request has no confirmed reply. Refresh its status; do not repeat the write.";
                changed();
            }
            return false;
        }
        finally {
            if (mutation === token)
                mutation = null;
            changed();
        }
    }
    async stop() {
        if (!this.canStop || !this.original)
            return false;
        const expected = structuredClone(this.original), epoch = this.epoch, token = Symbol();
        stopWait = token;
        changed();
        try {
            const raw = await this.api.stopOfflineBackupOperation!({ sessionId: expected.sessionId, requestId: expected.requestId });
            if (epoch !== this.epoch)
                return false;
            return this.accept(raw, expected.sessionId, expected);
        }
        catch {
            if (epoch === this.epoch) {
                this.error = "Stop was not confirmed. Refresh the original operation status.";
                changed();
            }
            return false;
        }
        finally {
            if (stopWait === token)
                stopWait = null;
            changed();
        }
    }
}
