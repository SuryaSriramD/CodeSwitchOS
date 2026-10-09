import { useEffect, useRef, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { ReleaseDownloadPanel } from "./ReleaseDownloadPanel";
import type { ReleaseDownloadApi } from "./release-download-api";
import { createReleaseIdentityApi, type ReleaseIdentityApi, type ReleaseIdentityStatus } from "./release-identity-api";

const nativeApi = createReleaseIdentityApi(isTauri() ? invoke : null);
const unavailable = "The verification reply is unavailable. Refresh its status before continuing.";
type Action = "reading" | "starting" | "stopping" | null;

function description(status: ReleaseIdentityStatus | null, action: Action) {
  if (action === "starting") return "Verifying this app…";
  if (action === "stopping") return "Requesting cancellation…";
  switch (status?.stage) {
    case "not_started": return "You can verify this app before software updates become available.";
    case "verifying": return "Verifying this app. Refresh its status to see the result.";
    case "publisher_unprovisioned": return "App verification is not available in this build.";
    case "verified_awaiting_rollout": return `App version ${status.version} was verified. Check update availability below.`;
    case "stopped_recovery_required": return "Cancellation was requested. Refresh the verification status; the check has not been cleared.";
    case "recovery_required": return "The verification could not be confirmed. Its original check is retained.";
    default: return action === "reading" ? "Reading verification status…" : "Verification status is unavailable.";
  }
}

/** Mount/remount and refresh only inspect the setup-owned native original.
 * A lost start reply retains its ID and never enables a second start. */
export function ReleaseIdentityPanel({ api = nativeApi, downloadApi }: { api?: ReleaseIdentityApi; downloadApi?: ReleaseDownloadApi }) {
  const [status, setStatus] = useState<ReleaseIdentityStatus | null>(null);
  const [action, setAction] = useState<Action>("reading");
  const [error, setError] = useState<string | null>(null);
  const original = useRef<string | null>(null);
  const claimed = useRef(false);
  const stopped = useRef(false);
  const serial = useRef(0);
  const busy = useRef(false);
  const mounted = useRef(false);

  function accept(next: ReleaseIdentityStatus) {
    if ((original.current !== null && original.current !== next.requestId)
      || (claimed.current && next.stage === "not_started")) throw new Error("Mismatched original status");
    original.current = next.requestId;
    if (next.stage !== "not_started") claimed.current = true;
    setStatus(next);
  }
  async function read() {
    if (busy.current) return;
    busy.current = true;
    const ticket = ++serial.current;
    setAction("reading"); setError(null);
    try {
      const next = await api.status();
      if (mounted.current && ticket === serial.current) {
        accept(next);
        // A fresh original status may show that a lost cancellation never
        // arrived. Re-enable only another explicit negative request, never start.
        if (next.stage === "verifying" || next.stage === "recovery_required") stopped.current = false;
      }
    } catch {
      if (mounted.current && ticket === serial.current) setError(unavailable);
    } finally {
      if (mounted.current && ticket === serial.current) { busy.current = false; setAction(null); }
    }
  }
  useEffect(() => {
    mounted.current = true;
    busy.current = false;
    void read();
    return () => { mounted.current = false; serial.current += 1; };
    // One API owner per mounted panel; remount performs only another status read.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api]);

  async function begin() {
    if (busy.current || error !== null || claimed.current || original.current === null || status?.stage !== "not_started") return;
    claimed.current = true; busy.current = true;
    const ticket = ++serial.current;
    setAction("starting"); setError(null);
    try {
      const next = await api.begin();
      if (mounted.current && ticket === serial.current) accept(next);
    } catch {
      if (mounted.current && ticket === serial.current) setError(unavailable);
    } finally {
      if (mounted.current && ticket === serial.current) { busy.current = false; setAction(null); }
    }
  }
  async function stop() {
    const request = original.current;
    if (!request || !claimed.current || stopped.current) return;
    stopped.current = true;
    const ticket = ++serial.current;
    // Independent of the pending start promise. Its later reply is now stale.
    busy.current = true; setAction("stopping"); setError(null);
    try {
      const next = await api.stop(request);
      if (mounted.current && ticket === serial.current) accept(next);
    } catch {
      if (mounted.current && ticket === serial.current) setError("The cancellation reply is unavailable. Refresh the original verification status.");
    } finally {
      if (mounted.current && ticket === serial.current) { busy.current = false; setAction(null); }
    }
  }
  const canStop = original.current !== null && claimed.current && !stopped.current
    && (action === "starting" || status?.stage === "verifying" || status?.stage === "recovery_required" || error !== null);
  return <section className="support-settings" aria-labelledby="release-verification-heading">
    <h3 id="release-verification-heading">Software updates</h3>
    <p>Verify this app and download available update files. Installation is not available yet.</p>
    <p role="status">{description((error !== null || claimed.current) && status?.stage === "not_started" ? null : status, action)}</p>
    <button className="button secondary" disabled={action !== null || error !== null || claimed.current || status?.stage !== "not_started"} onClick={() => void begin()}>Verify app</button>
    <button className="button secondary" disabled={action !== null} onClick={() => void read()}>Refresh verification status</button>
    {canStop && <button className="button secondary" onClick={() => void stop()}>Cancel verification</button>}
    {error && <p role="alert">{error}</p>}
    <ReleaseDownloadPanel api={downloadApi} verificationId={error === null && action === null && status?.stage === "verified_awaiting_rollout" ? status.requestId : null} />
  </section>;
}
