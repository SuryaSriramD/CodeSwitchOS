import { OfflineRecovery } from "./OfflineRecovery";
import { ManagedRootSummary } from "./RestoredArtifacts";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { CoordinatorApi, OfflineSummary, StartupStatus } from "@codeswitchos/shared";
import { offlineMutationBusy, offlineOwner, offlineStatusBusy, offlineStopBusy, offlineStartupBusy, offlineVersion, subscribeOffline } from "./offline-backup-owner";
function Summary({ value }: {
    value: OfflineSummary;
}) {
    return <div>
    <p>Encrypted database: {value.databaseBytes} bytes. Physical blobs: {value.blobCount} ({value.ciphertextBytes} encrypted bytes).</p>
    <ManagedRootSummary value={value}/>
    <p>Recovery keys are exported separately.</p>
    <details><summary>Authenticated package details</summary>
      <p>Original backup request: <code>{value.requestId}</code></p>
      <p>Database SHA-256: <code>{value.databaseSha256}</code></p>
      <p>Schema version: {value.schemaVersion}</p>
    </details>
  </div>;
}
export function OfflineBackup({ api, onStartup }: {
    api: CoordinatorApi;
    onStartup: (value: StartupStatus, restoreFocus?: boolean) => void;
}) {
    const owner = offlineOwner(api);
    const [recoveryBusy, setRecoveryBusy] = useState(false);
    const active = useRef(true);
    const activeOwner = useRef(owner);
    activeOwner.current = owner;
    useEffect(() => { active.current = true; return () => { active.current = false; }; }, [owner]);
    useSyncExternalStore(subscribeOffline, offlineVersion, offlineVersion);
    const heading = useRef<HTMLHeadingElement>(null);
    const [confirmation, setConfirmation] = useState<string | null>(null);
    const session = owner.sessionId;
    // Status only: no chooser, key access, import, restore or mutation is automatic.
    useEffect(() => {
        let active = true, timer: ReturnType<typeof setTimeout> | undefined;
        const poll = async () => {
            await owner.refresh();
            if (active && !owner.status && offlineStatusBusy())
                timer = setTimeout(() => void poll(), 500);
        };
        void poll();
        return () => { active = false; clearTimeout(timer); };
    }, [owner, session]);
    // A newly started worker needs its own non-overlapping status loop.
    const running = !!owner.status?.inFlight || owner.unresolved;
    useEffect(() => {
        if (!running)
            return;
        let active = true, timer: ReturnType<typeof setTimeout> | undefined;
        const poll = async () => {
            await owner.refresh();
            if (active && (owner.status?.inFlight || owner.unresolved))
                timer = setTimeout(() => void poll(), 500);
        };
        timer = setTimeout(() => void poll(), 500);
        return () => { active = false; clearTimeout(timer); };
    }, [owner, running]);
    const confirmIdentity = owner.inspection && owner.destination ? `${owner.inspection.inspectionId}:${owner.destination.selectionId}` : null;
    const op = owner.operation, result = op?.result;
    async function refreshStartup(button: HTMLButtonElement) {
        let restoreFocus = document.activeElement === button;
        const moved = (event: FocusEvent) => {
            if (event.target !== button)
                restoreFocus = false;
        };
        document.addEventListener("focusin", moved);
        try {
            const next = await owner.readStartup();
            if (active.current && activeOwner.current === owner && next)
                onStartup(next, restoreFocus);
        }
        finally {
            document.removeEventListener("focusin", moved);
        }
    }
    async function leave(button: HTMLButtonElement) {
        let restoreFocus = document.activeElement === button;
        const moved = (event: FocusEvent) => {
            if (event.target !== button)
                restoreFocus = false;
        };
        document.addEventListener("focusin", moved);
        try {
            if (await owner.startupAction("leave")) {
                if (active.current && activeOwner.current === owner && owner.startup)
                    onStartup(owner.startup, restoreFocus);
            }
        }
        finally {
            document.removeEventListener("focusin", moved);
        }
    }
    return <section className="empty-panel" aria-labelledby="offline-backup-heading">
    <h2 id="offline-backup-heading" ref={heading} tabIndex={-1}>Offline backup and recovery</h2>
    <p>Back up the encrypted application database, physical blobs, and private managed working copies. Original project folders stay in their existing locations. Export a recovery key separately.</p>
    <p>Restore writes a new data directory. Use Activate restored data below when you are ready to open it.</p>
    {!owner.available ? <p role="status">Offline backup and recovery require the native application. This adapter does not provide this capability.</p> : <>
      <p>Operations require the existing application key. If macOS asks for Keychain access, status and Stop remain available while the original request waits.</p>
      <div className="button-row">
        <button className="button" disabled={offlineStartupBusy()} onClick={event => void refreshStartup(event.currentTarget)}>Refresh startup status</button>
        <button className="button" disabled={offlineStatusBusy()} onClick={() => void owner.refresh()}>Refresh operation status</button>
        <button className="button" disabled={!owner.canStop} onClick={() => void owner.stop()}>{offlineStopBusy() ? "Requesting Stop…" : "Stop original operation"}</button>
        <button className="button" disabled={!owner.canLeave || recoveryBusy} onClick={event => void leave(event.currentTarget)}>Return to startup choices</button>
      </div>
      {offlineMutationBusy() && <p role="status">An original native request is still awaiting its reply. New actions remain unavailable; status and Stop are independent.</p>}
      {!owner.statusCurrent && <p role="status">Current operation status is unverified or stale. Refresh before starting another action.</p>}
      {owner.error && <p role="alert">{owner.error}</p>}
      {owner.unresolved && owner.startupConfirmsIdle && <p>Startup currently confirms this session is idle. You may explicitly leave, but the original result remains unknown. Inspect its original destination or attempt before any new write. Leaving does not authorize retry.</p>}
      {owner.departedUnknown && <p role="status">A previous session has an unknown result for request <code>{owner.departedUnknown.request.requestId}</code>. Inspect its original destination or attempt before any new write.</p>}
      <div role="region" aria-label="Observed active operation">
        <h3>Observed active operation</h3>
        <p>Inspect the native worker currently active in this session. This separate observation does not replace your original request or its recovery record.</p>
        <div className="button-row">
          <button className="button" disabled={offlineStatusBusy()} onClick={() => void owner.inspectActive()}>Inspect active operation</button>
          <button className="button" disabled={!owner.canStopObserved} onClick={() => void owner.stopObserved()}>Stop observed active operation</button>
        </div>
        {owner.activeError && <p role="alert">{owner.activeError}</p>}
        {owner.activeStatus && <>
          {!owner.activeCurrent && <p role="status">This active-operation observation is stale or unverified. Inspect again before requesting Stop.</p>}
          {owner.activeStatus.operation ? <>
            <p>Observed request: <code>{owner.activeStatus.operation.request.requestId}</code>. Operation: {owner.activeStatus.operation.request.operation.kind}. State: {owner.activeStatus.operation.state}. Status revision: {owner.activeStatus.revision}.</p>
            {owner.activeStatus.operation.stopRequested && <p>Stop was requested for this observed operation. Completion has not been inferred.</p>}
          </> : <p>No operation was retained when this session was inspected.</p>}
          {!owner.activeStatus.inFlight && <p>No native worker was running at this observation. Refresh your original operation status before another action.</p>}
        </>}
      </div>
      <fieldset><legend>New private destination</legend>
        <p>Choose a new folder name. The explicit backup or restore action creates a private container without replacing existing folders or changing their permissions. Backup publishes inside “backup”; restore publishes inside “restored-data”. Interrupted work may leave a container for inspection.</p>
        <button className="button" disabled={!owner.canStart || recoveryBusy} onClick={() => void owner.start({ kind: "chooseDestination" })}>Choose new private destination</button>
        <p>{owner.destination ? `Selected destination: ${owner.destination.displayName}` : "No destination selected."}</p>
        {owner.destination && !owner.destinationUsable && <p>This destination was assigned to an original request. Inspect that attempt; choose a new destination for separate work.</p>}
        <button className="button primary" disabled={!owner.canStart || recoveryBusy || !owner.destinationUsable} onClick={() => void owner.start({ kind: "backup", destinationId: owner.destination!.selectionId })}>Create encrypted backup</button>
      </fieldset>
      <fieldset><legend>Inspect a package and restore new data</legend>
        <button className="button" disabled={!owner.canStart || recoveryBusy} onClick={() => void owner.start({ kind: "choosePackage" })}>Choose backup package</button>
        <p>{owner.selectedPackage ? `Selected package: ${owner.selectedPackage.displayName}` : "No backup package selected."}</p>
        <button className="button" disabled={!owner.canStart || recoveryBusy || !owner.selectedPackage} onClick={() => void owner.start({ kind: "inspect", packageId: owner.selectedPackage!.selectionId })}>Inspect selected package</button>
        {owner.inspection && <div><h3>Inspected original package</h3><Summary value={owner.inspection.summary}/>
          <p>Restore uses this original inspected package. Changed source contents require a new explicit inspection.</p>
        </div>}
        <label><input type="checkbox" checked={!!confirmIdentity && confirmation === confirmIdentity} disabled={!owner.canRestore || recoveryBusy} onChange={event => setConfirmation(event.target.checked ? confirmIdentity : null)}/>I reviewed this inspected package and the selected new destination. Restore data without activating it.</label>
        <button className="button primary" disabled={!owner.canRestore || recoveryBusy || confirmation !== confirmIdentity} onClick={() => void owner.start({ kind: "restore", inspectionId: owner.inspection!.inspectionId, destinationId: owner.destination!.selectionId })}>Restore into new folder</button>
      </fieldset>
      {session && <OfflineRecovery api={api} sessionId={session} disabled={!owner.canStart} onBusy={setRecoveryBusy}/>}
      <fieldset><legend>Recover an original attempt</legend>
        <p>Inspection authenticates saved data. Incomplete or unavailable evidence never resumes a write or authorizes repeating it.</p>
        <button className="button" disabled={!owner.canStart || recoveryBusy || !owner.lastWrite} onClick={() => void owner.start({ kind: "lookupAttempt", originalRequestId: owner.lastWrite!.requestId })}>Inspect original write attempt</button>
        <button className="button" disabled={!owner.canStart || recoveryBusy} onClick={() => void owner.start({ kind: "chooseAttempt" })}>Choose original attempt directory</button>
        <p>{owner.attempt ? `Selected attempt: ${owner.attempt.displayName}` : "After restarting, explicitly select the original hidden attempt directory."}</p>
        <button className="button" disabled={!owner.canStart || recoveryBusy || !owner.attempt} onClick={() => void owner.start({ kind: "inspectAttempt", attemptId: owner.attempt!.selectionId })}>Inspect selected attempt</button>
      </fieldset>
      {owner.original && <div aria-label="Original operation">
        <h3>Original operation</h3>
        <p>{!op ? "Reply unknown. Refresh this original request." : op.state === "running" ? "Original worker is running." : op.state === "failed" ? "Original operation ended with an error. Its destination may contain retained work." : "Original operation returned a verified result."}</p>
        {op?.stopRequested && <p>Stop requested. It does not undo completed publication or prove the worker has finished.</p>}
        {owner.status?.inFlight && op?.state !== "running" && <p>Another native operation is still running. This result describes the original request only.</p>}
        {op?.error && <p role="alert">{op.error}</p>}
        {result?.kind === "cancelled" && <p>Chooser cancelled. Previous selections are retained.</p>}
        {result?.kind === "selection" && <p>Selection retained: {result.selection.displayName}. No backup or restore was performed by choosing it.</p>}
        {result?.kind === "backup" && <><p>Backup published in {result.destinationName}/backup.</p><Summary value={result.summary}/></>}
        {result?.kind === "restored" && <><p>Restored data published in {result.destinationName}/restored-data. It has not been activated.</p><Summary value={result.backup}/></>}
        {result?.kind === "attempt" && <><p>{result.published ? "The original published data currently authenticates." : "The original incomplete attempt authenticates. It cannot be resumed here."}</p><p>Original destination: {result.destinationName}</p>{result.backup && <Summary value={result.backup}/>}</>}
        <details><summary>Original request identity</summary><p>Request: <code>{owner.original.requestId}</code></p><p>Session: <code>{owner.original.sessionId}</code></p><p>Operation: {owner.original.operation.kind}</p><p>Status revision: {owner.status?.revision ?? "unavailable"}</p></details>
      </div>}
    </>}
  </section>;
}
