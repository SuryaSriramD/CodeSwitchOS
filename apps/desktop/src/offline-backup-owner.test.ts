import { describe, expect, it, vi } from "vitest";
import type { CoordinatorApi, OfflineStatus, StartupStatus } from "@codeswitchos/shared";
import { OfflineBackupOwner, offlineMutationBusy } from "./offline-backup-owner";
import { choice, completed, deferred, fixture, id, maintenance, request, running, session } from "./offline-backup-test-fixtures";
async function ready() { const f = fixture(), owner = new OfflineBackupOwner(f.api); owner.adoptStartup(maintenance()); await owner.refresh(); return { ...f, owner }; }
describe("offline backup owner", () => {
    it("accepts native provider startup status and exposes a later recovery failure without reopening", async () => {
        const f = fixture(), owner = new OfflineBackupOwner(f.api);
        owner.adoptStartup(choice());
        const starting: StartupStatus = { phase: "starting", attempt: 2, error: null,
            providerConnections: { phase: "pending", original: null, detail: null },
            progress: { attemptId: id(202), stage: "unlocking", canCancel: true, cancellationRequested: false, recoveryPackage: null } };
        f.api.retryStartup = vi.fn().mockResolvedValue(starting);
        expect(await owner.startupAction("open")).toBe(true);
        expect(owner.startup).toEqual(starting);
        expect(owner.error).toBeNull();
        const failed: StartupStatus = { ...starting, phase: "failed", error: "Native workspace recovery failed.",
            progress: { ...starting.progress!, stage: "recovering", canCancel: false } };
        f.api.getStartupStatus = vi.fn().mockResolvedValue(failed);
        expect(await owner.readStartup()).toEqual(failed);
        expect(owner.startup?.error).toBe("Native workspace recovery failed.");
        expect(owner.error).toBeNull();
        expect(f.api.retryStartup).toHaveBeenCalledOnce();
        expect(f.api.getStartupStatus).toHaveBeenCalledOnce();
        expect(f.api.enterOfflineBackup).not.toHaveBeenCalled();
        expect(f.api.startOfflineBackupOperation).not.toHaveBeenCalled();
    });
    it("keeps a startup cancellation tied to its original attempt while status advances", async () => {
        const f = fixture(), owner = new OfflineBackupOwner(f.api), pending = deferred<StartupStatus>();
        const starting: StartupStatus = { phase: "starting", attempt: 1, error: null, progress: {
            attemptId: id(200), stage: "backingUp", canCancel: true, cancellationRequested: false, recoveryPackage: null,
        } };
        owner.adoptStartup(starting);
        f.api.cancelStartup = vi.fn(() => pending.promise);
        const stopping = owner.cancelStartup();
        expect(f.api.cancelStartup).toHaveBeenCalledWith({ attempt: 1, attemptId: id(200) });
        expect(owner.canCancelStartup).toBe(false);
        expect(await owner.cancelStartup()).toBe(false);
        const ready: StartupStatus = { phase: "ready", attempt: 1, error: null };
        owner.adoptStartup(ready);
        pending.resolve({ ...starting, progress: { ...starting.progress!, cancellationRequested: true } });
        expect(await stopping).toBe(false);
        expect(owner.startup).toEqual(ready);
        expect(owner.error).toBeNull();
    });
    it("shows native migration progress and rejects cancellation after its boundary", async () => {
        const f = fixture(), owner = new OfflineBackupOwner(f.api);
        f.api.cancelStartup = vi.fn();
        owner.adoptStartup({ phase: "starting", attempt: 2, error: null, progress: {
            attemptId: id(201), stage: "migrating", canCancel: false, cancellationRequested: false, recoveryPackage: null,
        } });
        expect(await owner.cancelStartup()).toBe(false);
        expect(f.api.cancelStartup).not.toHaveBeenCalled();
        expect(() => owner.adoptStartup({ ...owner.startup, progress: { ...owner.startup!.progress, canCancel: true } })).toThrow();
    });
    it("requires explicit cold entry and does not open workspace or start an operation", async () => {
        const f = fixture(), owner = new OfflineBackupOwner(f.api);
        owner.adoptStartup(choice());
        expect(owner.canStart).toBe(false);
        expect(await owner.startupAction("enter")).toBe(true);
        expect(f.api.enterOfflineBackup).toHaveBeenCalledOnce();
        expect(f.api.retryStartup).not.toHaveBeenCalled();
        expect(f.api.startOfflineBackupOperation).not.toHaveBeenCalled();
    });
    it("retains one physical submit across recovery and API replacement", async () => {
        const f = await ready(), pending = deferred<OfflineStatus>();
        f.api.startOfflineBackupOperation = vi.fn(() => pending.promise);
        const submit = f.owner.start({ kind: "chooseDestination" }), original = f.owner.original!;
        f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue(completed(original));
        await f.owner.refresh();
        expect(f.owner.operation?.state).toBe("succeeded");
        expect(f.owner.canStart).toBe(false);
        const other = await ready();
        expect(other.owner.canStart).toBe(false);
        expect(offlineMutationBusy()).toBe(true);
        pending.reject(new Error("late lost reply"));
        await submit;
        expect(f.owner.operation?.state).toBe("succeeded");
        expect(f.owner.error).toBeNull();
        expect(other.owner.canStart).toBe(true);
    });
    it("keeps status and Stop independent while start reply is unresolved", async () => {
        const f = await ready(), pending = deferred<OfflineStatus>();
        f.api.startOfflineBackupOperation = vi.fn(() => pending.promise);
        const submit = f.owner.start({ kind: "choosePackage" }), original = f.owner.original!;
        f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue(running(original));
        const stopped = running(original, 2);
        stopped.operation!.stopRequested = true;
        f.api.stopOfflineBackupOperation = vi.fn().mockResolvedValue(stopped);
        await f.owner.refresh();
        await f.owner.stop();
        expect(f.api.stopOfflineBackupOperation).toHaveBeenCalledWith({ sessionId: session, requestId: original.requestId });
        expect(f.owner.operation?.stopRequested).toBe(true);
        expect(f.owner.canLeave).toBe(false);
        pending.resolve(completed(original, 3));
        await submit;
    });
    it("does not treat status failure as absence or permission to repeat an uncertain request", async () => {
        const f = await ready();
        f.api.startOfflineBackupOperation = vi.fn().mockRejectedValue(new Error("lost"));
        await f.owner.start({ kind: "chooseDestination" });
        const original = f.owner.original;
        f.api.getOfflineBackupStatus = vi.fn().mockRejectedValue(new Error("not retained"));
        await f.owner.refresh();
        expect(f.owner.original).toEqual(original);
        expect(f.owner.canStart).toBe(false);
        expect(f.owner.canLeave).toBe(false);
        expect(f.api.startOfflineBackupOperation).toHaveBeenCalledOnce();
    });
    it("rejects stale revisions and changed original request payloads", async () => {
        const f = await ready();
        await f.owner.start({ kind: "chooseDestination" });
        const original = f.owner.original!;
        f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue(running(original, 1));
        await f.owner.refresh();
        expect(f.owner.operation?.state).toBe("succeeded");
        f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue(completed({ ...original, operation: { kind: "choosePackage" } }, 4));
        await f.owner.refresh();
        expect(f.owner.operation?.request).toEqual(original);
        expect(f.owner.fresh).toBe(false);
    });
    it("does not let a delayed old status settle or select for a newer request", async () => {
        const f = await ready();
        await f.owner.start({ kind: "chooseDestination" });
        const old = f.owner.original!;
        const read = deferred<OfflineStatus>();
        f.api.getOfflineBackupStatus = vi.fn(() => read.promise);
        const reading = f.owner.refresh();
        await f.owner.start({ kind: "choosePackage" });
        const current = f.owner.original!;
        read.resolve(completed(old, 5));
        await reading;
        expect(f.owner.original).toEqual(current);
        expect(f.owner.selectedPackage?.kind).toBe("package");
    });
    it("preserves previous selection and inspection when a chooser is cancelled", async () => {
        const f = await ready();
        await f.owner.start({ kind: "choosePackage" });
        await f.owner.start({ kind: "inspect", packageId: f.owner.selectedPackage!.selectionId });
        const before = f.owner.inspection;
        f.api.startOfflineBackupOperation = vi.fn(async (req): Promise<OfflineStatus> => ({ ...f.owner.status!, revision: 6, operation: { request: req, state: "succeeded", stopRequested: false, result: { kind: "cancelled" }, error: null } }));
        await f.owner.start({ kind: "choosePackage" });
        expect(f.owner.inspection).toEqual(before);
    });
    it("binds restore to explicit inspection and consumes original destination once", async () => {
        const f = await ready();
        await f.owner.start({ kind: "choosePackage" });
        await f.owner.start({ kind: "inspect", packageId: f.owner.selectedPackage!.selectionId });
        await f.owner.start({ kind: "chooseDestination" });
        const inspection = f.owner.inspection!, destinationId = f.owner.destination!.selectionId;
        expect(await f.owner.start({ kind: "restore", inspectionId: id(99), destinationId })).toBe(false);
        expect(await f.owner.start({ kind: "restore", inspectionId: inspection.inspectionId, destinationId })).toBe(true);
        const original = f.owner.original!;
        expect(f.owner.destinationUsable).toBe(false);
        expect(await f.owner.start({ kind: "backup", destinationId })).toBe(false);
        expect(await f.owner.start({ kind: "lookupAttempt", originalRequestId: original.requestId })).toBe(true);
        expect(f.owner.operation?.result).toMatchObject({ kind: "attempt", requestId: original.requestId, published: false });
    });
    it("does not authorize new work from historical completion while another worker is live", async () => {
        const f = await ready();
        await f.owner.start({ kind: "chooseDestination" });
        f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue({ ...f.owner.status!, inFlight: true, revision: 3 });
        await f.owner.refresh();
        expect(f.owner.canStart).toBe(false);
        expect(f.owner.canLeave).toBe(false);
        expect(f.owner.operation?.state).toBe("succeeded");
    });
    it("fences an old-session reply after a new maintenance session is observed", async () => {
        const f = await ready(), read = deferred<OfflineStatus>();
        f.api.getOfflineBackupStatus = vi.fn(() => read.promise);
        const pending = f.owner.refresh();
        f.owner.adoptStartup({ ...maintenance(), maintenanceId: id(90) });
        read.resolve(completed());
        await pending;
        expect(f.owner.sessionId).toBe(id(90));
        expect(f.owner.status).toBeNull();
        expect(f.owner.destination).toBeNull();
    });
    it("retains the physical entry request after status recovers maintenance", async () => {
        const f = fixture(), owner = new OfflineBackupOwner(f.api), pending = deferred<StartupStatus>();
        owner.adoptStartup(choice());
        f.api.enterOfflineBackup = vi.fn(() => pending.promise);
        const entering = owner.startupAction("enter");
        owner.adoptStartup(maintenance());
        await owner.refresh();
        expect(owner.canLeave).toBe(false);
        expect(owner.canStart).toBe(false);
        pending.resolve(maintenance());
        await entering;
        expect(owner.canStart).toBe(true);
    });
    it("rejects returning to cold maintenance after ordinary startup has begun", () => {
        const f = fixture(), owner = new OfflineBackupOwner(f.api);
        owner.adoptStartup({ phase: "failed", attempt: 1, error: "Startup failed" });
        expect(owner.adoptStartup(maintenance())).toBe(false);
        expect(owner.sessionId).toBeNull();
    });
    it("bounds status and Stop waits independently without overlapping repeated calls", async () => {
        const f = await ready();
        f.setState(running(request()));
        await f.owner.refresh();
        const read = deferred<OfflineStatus>(), stop = deferred<OfflineStatus>();
        f.api.getOfflineBackupStatus = vi.fn(() => read.promise);
        f.api.stopOfflineBackupOperation = vi.fn(() => stop.promise);
        const reading = f.owner.refresh(), stopping = f.owner.stop();
        expect(await f.owner.refresh()).toBe(false);
        expect(await f.owner.stop()).toBe(false);
        expect(f.api.getOfflineBackupStatus).toHaveBeenCalledOnce();
        expect(f.api.stopOfflineBackupOperation).toHaveBeenCalledOnce();
        read.resolve(running());
        stop.resolve({ ...running(request(), 2), operation: { ...running().operation!, stopRequested: true } });
        await Promise.all([reading, stopping]);
    });
    it("does not allow missing legacy methods to simulate offline availability", () => {
        const f = fixture();
        const legacy: CoordinatorApi = { ...f.api };
        delete legacy.enterOfflineBackup;
        const owner = new OfflineBackupOwner(legacy);
        owner.adoptStartup(maintenance());
        expect(owner.available).toBe(false);
    });
    it("does not replace a newer observed session with a delayed entry ACK", async () => {
        const f = fixture(), owner = new OfflineBackupOwner(f.api), pending = deferred<StartupStatus>();
        owner.adoptStartup(choice());
        f.api.enterOfflineBackup = vi.fn(() => pending.promise);
        const entering = owner.startupAction("enter"), newer = { ...maintenance(), maintenanceId: id(91) };
        try {
            f.api.getStartupStatus = vi.fn().mockResolvedValue(newer);
            await owner.readStartup();
            f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue({ sessionId: id(91), revision: 0, inFlight: false, operation: null, selections: [], inspections: [] });
            await owner.refresh();
            const retained = owner.status;
            pending.resolve(maintenance());
            expect(await entering).toBe(false);
            expect(owner.startup).toEqual(newer);
            expect(owner.status).toBe(retained);
            expect(owner.fresh).toBe(true);
        }
        finally {
            pending.resolve(maintenance());
            await entering;
        }
    });
    it("does not replace a newer observed session with a delayed leave ACK", async () => {
        const f = await ready(), pending = deferred<StartupStatus>();
        f.api.leaveOfflineBackup = vi.fn(() => pending.promise);
        const leaving = f.owner.startupAction("leave"), newer = { ...maintenance(), maintenanceId: id(92) };
        try {
            f.api.getStartupStatus = vi.fn().mockResolvedValue(newer);
            await f.owner.readStartup();
            pending.resolve(choice());
            expect(await leaving).toBe(false);
            expect(f.owner.startup).toEqual(newer);
            expect(f.owner.sessionId).toBe(id(92));
        }
        finally {
            pending.resolve(choice());
            await leaving;
        }
    });
    it("accepts an identical recovered startup ACK without clearing retained session state", async () => {
        const f = fixture(), owner = new OfflineBackupOwner(f.api), pending = deferred<StartupStatus>();
        owner.adoptStartup(choice());
        f.api.enterOfflineBackup = vi.fn(() => pending.promise);
        const entering = owner.startupAction("enter");
        try {
            await owner.readStartup();
            await owner.refresh();
            const retained = owner.status;
            expect(offlineMutationBusy()).toBe(true);
            pending.resolve(maintenance());
            expect(await entering).toBe(true);
            expect(owner.status).toBe(retained);
            expect(owner.fresh).toBe(true);
        }
        finally {
            pending.resolve(maintenance());
            await entering;
        }
    });
    it("accepts a retained pre-dispatch rejection without leaving an unresolved original", async () => {
        const f = await ready();
        f.api.startOfflineBackupOperation = vi.fn(async (req): Promise<OfflineStatus> => ({ ...f.owner.status!, revision: 2, inFlight: false, operation: { request: req, state: "failed", stopRequested: false, result: null, error: "Selection capacity reached." } }));
        expect(await f.owner.start({ kind: "chooseDestination" })).toBe(true);
        expect(f.owner.operation?.state).toBe("failed");
        expect(f.owner.unresolved).toBe(false);
        expect(f.owner.canLeave).toBe(true);
        expect(f.owner.operation?.result).toBeNull();
    });
    it("allows only explicit leave after fresh same-session idle startup evidence for an unknown outcome", async () => {
        const f = await ready();
        await f.owner.readStartup();
        f.api.startOfflineBackupOperation = vi.fn().mockRejectedValue(new Error("request capacity"));
        await f.owner.start({ kind: "chooseDestination" });
        const original = structuredClone(f.owner.original!);
        f.api.getOfflineBackupStatus = vi.fn().mockRejectedValue(new Error("not retained"));
        await f.owner.refresh();
        expect(f.owner.canLeave).toBe(false);
        expect(f.owner.canStart).toBe(false);
        await f.owner.readStartup();
        expect(f.owner.startupConfirmsIdle).toBe(true);
        expect(f.owner.canLeave).toBe(true);
        expect(f.owner.canStart).toBe(false);
        expect(f.owner.operation).toBeNull();
        expect(await f.owner.startupAction("leave")).toBe(true);
        expect(f.owner.startup?.phase).toBe("choice");
        expect(f.owner.departedUnknown?.request).toEqual(original);
        expect(f.api.startOfflineBackupOperation).toHaveBeenCalledTimes(1);
    });
    it("explicitly discovers and stops another active request while preserving a busy rejection and original write recovery", async () => {
        const f = await ready();
        await f.owner.start({ kind: "chooseDestination" });
        await f.owner.start({ kind: "backup", destinationId: f.owner.destination!.selectionId });
        const write = structuredClone(f.owner.lastWrite), destination = structuredClone(f.owner.destination);
        f.api.startOfflineBackupOperation = vi.fn(async (req): Promise<OfflineStatus> => ({ ...f.owner.status!, revision: 6, inFlight: true, operation: { request: req, state: "failed", stopRequested: false, result: null, error: "Another operation is running." } }));
        await f.owner.start({ kind: "choosePackage" });
        const original = structuredClone(f.owner.original!), rejected = structuredClone(f.owner.operation), originalStatus = f.owner.status!;
        const active = request("choosePackage", 70), observed = { ...originalStatus, revision: 6, operation: running(active).operation };
        f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue(observed);
        expect(await f.owner.inspectActive()).toBe(true);
        expect(f.api.getOfflineBackupStatus).toHaveBeenLastCalledWith({ sessionId: session });
        expect(f.owner.canStop).toBe(false);
        expect(f.owner.canStopObserved).toBe(true);
        const stopped = { ...observed, revision: 7, operation: { ...observed.operation!, stopRequested: true } };
        f.api.stopOfflineBackupOperation = vi.fn().mockResolvedValue(stopped);
        expect(await f.owner.stopObserved()).toBe(true);
        expect(f.api.stopOfflineBackupOperation).toHaveBeenCalledWith({ sessionId: session, requestId: active.requestId });
        expect(f.owner.original).toEqual(original);
        expect(f.owner.operation).toEqual(rejected);
        expect(f.owner.lastWrite).toEqual(write);
        expect(f.owner.destination).toEqual(destination);
        expect(f.owner.status).toBe(originalStatus);
        expect(f.owner.canStopObserved).toBe(false);
        expect(f.owner.canStart).toBe(false);
        f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue({ ...originalStatus, revision: 8, inFlight: false, operation: { request: active, state: "failed", stopRequested: true, result: null, error: "Operation stopped." } });
        await f.owner.inspectActive();
        expect(f.owner.activeStatus?.operation?.state).toBe("failed");
        expect(f.owner.canStart).toBe(false);
        expect(f.owner.canStopObserved).toBe(false);
        f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue({ ...originalStatus, revision: 8, inFlight: false });
        await f.owner.refresh();
        expect(f.api.getOfflineBackupStatus).toHaveBeenLastCalledWith({ sessionId: session, requestId: original.requestId });
        expect(f.owner.canStart).toBe(true);
        expect(f.owner.original).toEqual(original);
    });
    it("rejects stale active observations and never enables a write from an observed terminal result", async () => {
        const f = await ready();
        await f.owner.start({ kind: "chooseDestination" });
        const originalStatus = f.owner.status!, active = request("choosePackage", 71);
        f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue({ ...originalStatus, revision: 3, inFlight: true, operation: running(active).operation });
        await f.owner.inspectActive();
        expect(f.owner.canStopObserved).toBe(true);
        expect(f.owner.canStart).toBe(false);
        f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue({ ...originalStatus, revision: 4, inFlight: true });
        await f.owner.refresh();
        expect(f.owner.activeCurrent).toBe(false);
        expect(await f.owner.stopObserved()).toBe(false);
        expect(f.api.stopOfflineBackupOperation).not.toHaveBeenCalled();
        f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue({ ...originalStatus, revision: 3, inFlight: true, operation: running(active).operation });
        expect(await f.owner.inspectActive()).toBe(false);
        expect(f.owner.canStopObserved).toBe(false);
        f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue({ ...originalStatus, revision: 5, inFlight: false, operation: { request: active, state: "failed", stopRequested: false, result: null, error: "Operation failed." } });
        await f.owner.inspectActive();
        expect(f.owner.activeCurrent).toBe(true);
        expect(f.owner.canStopObserved).toBe(false);
        expect(f.owner.canStart).toBe(false);
        expect(f.owner.canLeave).toBe(false);
    });
    it("shares the bounded status lane and fences an active read after the session changes", async () => {
        const f = await ready(), read = deferred<OfflineStatus>();
        f.api.getOfflineBackupStatus = vi.fn(() => read.promise);
        const reading = f.owner.inspectActive();
        try {
            expect(await f.owner.refresh()).toBe(false);
            expect(await f.owner.inspectActive()).toBe(false);
            expect(f.api.getOfflineBackupStatus).toHaveBeenCalledOnce();
            f.owner.adoptStartup({ ...maintenance(), maintenanceId: id(90) });
            read.resolve(running(request("choosePackage", 72), 3));
            expect(await reading).toBe(false);
            expect(f.owner.activeStatus).toBeNull();
            expect(f.owner.original).toBeNull();
            expect(f.owner.canStopObserved).toBe(false);
            expect(f.owner.canStart).toBe(false);
        }
        finally {
            read.resolve(running(request("choosePackage", 72), 3));
            await reading;
        }
    });
    it("does not replace a newer observed worker with a delayed Stop reply for the previous worker", async () => {
        const f = await ready(), first = request("choosePackage", 73), next = request("chooseAttempt", 74);
        f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue(running(first, 3));
        await f.owner.inspectActive();
        const reply = deferred<OfflineStatus>();
        f.api.stopOfflineBackupOperation = vi.fn(() => reply.promise);
        const stopping = f.owner.stopObserved();
        try {
            expect(await f.owner.stopObserved()).toBe(false);
            f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue(running(next, 5));
            await f.owner.inspectActive();
            const late = running(first, 6);
            late.operation!.stopRequested = true;
            reply.resolve(late);
            expect(await stopping).toBe(false);
            expect(f.owner.activeStatus?.operation?.request).toEqual(next);
            expect(f.owner.activeStatus?.revision).toBe(5);
            expect(f.owner.canStopObserved).toBe(true);
            expect(f.owner.original).toBeNull();
            expect(f.owner.canStart).toBe(false);
            expect(f.api.stopOfflineBackupOperation).toHaveBeenCalledOnce();
        }
        finally {
            reply.resolve(running(first, 6));
            await stopping;
        }
    });
    it("fences an observed Stop reply after the session changes without releasing its physical lane early", async () => {
        const f = await ready(), active = request("choosePackage", 75);
        f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue(running(active, 3));
        await f.owner.inspectActive();
        const reply = deferred<OfflineStatus>();
        f.api.stopOfflineBackupOperation = vi.fn(() => reply.promise);
        const stopping = f.owner.stopObserved();
        try {
            f.owner.adoptStartup({ ...maintenance(), maintenanceId: id(90) });
            expect(await f.owner.stopObserved()).toBe(false);
            reply.resolve(running(active, 4));
            expect(await stopping).toBe(false);
            expect(f.owner.activeStatus).toBeNull();
            expect(f.owner.status).toBeNull();
            expect(f.owner.canStopObserved).toBe(false);
            expect(f.owner.canStart).toBe(false);
        }
        finally {
            reply.resolve(running(active, 4));
            await stopping;
        }
    });
    it("does not use an old original running observation to Stop an independently observed terminal request", async () => {
        const f = await ready(), active = request("choosePackage", 76);
        f.setState(running(active, 1));
        await f.owner.refresh();
        expect(f.owner.canStop).toBe(true);
        f.api.getOfflineBackupStatus = vi.fn().mockResolvedValue(completed(active, 2));
        await f.owner.inspectActive();
        expect(f.owner.operation?.state).toBe("running");
        expect(f.owner.activeStatus?.operation?.state).toBe("succeeded");
        expect(await f.owner.stop()).toBe(false);
        expect(await f.owner.stopObserved()).toBe(false);
        expect(f.api.stopOfflineBackupOperation).not.toHaveBeenCalled();
        expect(f.owner.canStart).toBe(false);
    });
});
