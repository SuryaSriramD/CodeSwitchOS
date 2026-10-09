import { useEffect, useRef, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { createReleaseDownloadApi, type ReleaseDownloadApi, type ReleaseDownloadPlan, type ReleaseDownloadStatus } from "./release-download-api";
const nativeApi = createReleaseDownloadApi(isTauri() ? invoke : null);
type Action = "reading" | "starting" | "stopping" | "recovering" | null;
const unavailable = "The download reply is unavailable. Refresh the original download status.";
function description(status: ReleaseDownloadStatus | null, plan: ReleaseDownloadPlan | null, action: Action) {
  if (action === "starting") return "Starting the update download…";
  if (action === "stopping") return "Requesting download cancellation…";
  if (action === "recovering") return "Checking the saved download result…";
  switch (status?.stage) {
    case "not_started": return plan?.eligible ? `Version ${plan.version} is available to download.` : "An update download is not available for this app right now.";
    case "preparing": return "Preparing the original update download.";
    case "downloading": return "Downloading update files. Refresh to see the result.";
    case "staged_awaiting_verification": return "Update files were downloaded. Further verification is required before installation.";
    case "stop_requested": return "Download cancellation was requested. The original download is retained for recovery.";
    case "recovery_required": return "The original download needs attention. You can check its saved result without downloading again.";
    default: return action === "reading" ? "Reading download status…" : "Download status is unavailable.";
  }
}
/** One original download per native setup; mounting/refreshing only reads.
 * Stop has independent delivery and fences late positive replies. */
export function ReleaseDownloadPanel({ verificationId, api = nativeApi }: { verificationId: string | null; api?: ReleaseDownloadApi }) {
  const [status, setStatus] = useState<ReleaseDownloadStatus | null>(null);
  const [plan, setPlan] = useState<ReleaseDownloadPlan | null>(null);
  const [action, setAction] = useState<Action>("reading");
  const [error, setError] = useState<string | null>(null);
  const original = useRef<string | null>(null);
  const claimed = useRef(false);
  const stopped = useRef(false);
  const serial = useRef(0);
  const busy = useRef(false);
  const mounted = useRef(false);
  function accept(next: ReleaseDownloadStatus) {
    if ((original.current !== null && next.requestId !== original.current)
      || (claimed.current && next.stage === "not_started")) throw new Error("Original download mismatch");
    original.current = next.requestId;
    if (next.stage !== "not_started") claimed.current = true;
    setStatus(next);
  }
  async function read() {
    if (busy.current) return;
    busy.current = true;
    const ticket = ++serial.current;
    setAction("reading"); setError(null); setPlan(null);
    try {
      const next = await api.status();
      if (!mounted.current || ticket !== serial.current) return;
      accept(next);
      // Only a fresh read enables another explicit negative request after lost
      // delivery. It never retries begin or replays transport automatically.
      if (next.stage !== "not_started") stopped.current = false;
      if (verificationId !== null && !claimed.current) {
        const candidate = await api.plan(verificationId);
        if (mounted.current && ticket === serial.current) {
          if (candidate.requestId !== verificationId) throw new Error("Original verification mismatch");
          setPlan(candidate);
        }
      }
    } catch {
      if (mounted.current && ticket === serial.current) setError(unavailable);
    } finally {
      if (mounted.current && ticket === serial.current) { busy.current = false; setAction(null); }
    }
  }
  useEffect(() => {
    mounted.current = true; busy.current = false;
    void read();
    return () => { mounted.current = false; serial.current += 1; };
    // Reads stay bound to one API/verification selection; refs preserve any
    // previously spent original even if the caller changes that selection.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api, verificationId]);
  async function begin() {
    const request = original.current;
    if (!request || busy.current || claimed.current || error !== null || !plan?.eligible
      || plan.requestId !== verificationId || status?.stage !== "not_started") return;
    claimed.current = true; busy.current = true;
    const ticket = ++serial.current;
    setAction("starting"); setError(null);
    try {
      const next = await api.begin(request);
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
    stopped.current = true; busy.current = true;
    const ticket = ++serial.current;
    setAction("stopping"); setError(null);
    try {
      const next = await api.stop(request);
      if (mounted.current && ticket === serial.current) accept(next);
    } catch {
      if (mounted.current && ticket === serial.current) setError("The cancellation reply is unavailable. Refresh before requesting cancellation again.");
    } finally {
      if (mounted.current && ticket === serial.current) { busy.current = false; setAction(null); }
    }
  }
  async function recover() {
    const request = original.current;
    if (!request || !claimed.current || busy.current) return;
    busy.current = true;
    const ticket = ++serial.current;
    setAction("recovering"); setError(null);
    try {
      const next = await api.recover(request);
      if (mounted.current && ticket === serial.current) accept(next);
    } catch {
      if (mounted.current && ticket === serial.current) setError("The saved result could not be confirmed. The original download has not been restarted.");
    } finally {
      if (mounted.current && ticket === serial.current) { busy.current = false; setAction(null); }
    }
  }
  const canStop = original.current !== null && claimed.current && !stopped.current && action !== "stopping";
  const canBegin = !claimed.current && plan?.eligible && plan.requestId === verificationId && status?.stage === "not_started" && error === null;
  const visible = ((error !== null || claimed.current) && status?.stage === "not_started") ? null : status;
  return <div aria-label="Update download">
    <p role="status">{description(visible, plan, action)}</p>
    {canBegin && <button className="button secondary" disabled={action !== null} onClick={() => void begin()}>Download update files</button>}
    <button className="button secondary" disabled={action !== null} onClick={() => void read()}>Refresh download status</button>
    {canStop && <button className="button secondary" onClick={() => void stop()}>Cancel download</button>}
    {claimed.current && <button className="button secondary" disabled={action !== null} onClick={() => void recover()}>Check saved download result</button>}
    {error && <p role="alert">{error}</p>}
  </div>;
}
