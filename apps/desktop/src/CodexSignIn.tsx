import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ArrowUpRight, RefreshCw } from "lucide-react";
import "./CodexSignIn.css";

export type CodexLoginFlow = "browser" | "deviceCode";
export interface CodexLoginStatus {
  id: string | null;
  flow: CodexLoginFlow | null;
  phase: "idle" | "starting" | "waiting" | "cancelling" | "reconciling" | "completed" | "failed" | "cancelled" | "unconfirmed";
  message: string;
  canOpenBrowser: boolean;
  deviceCode: string | null;
}
export interface CodexLoginApi {
  start(request: { commandId: string; flow: CodexLoginFlow }): Promise<CodexLoginStatus>;
  status(): Promise<CodexLoginStatus>;
  cancel(request: { id: string }): Promise<CodexLoginStatus>;
  openBrowser(request: { id: string }): Promise<void>;
}
interface Props {
  api: CodexLoginApi;
  active: boolean;
  disabled?: boolean;
  onConnectionChanged: () => void | Promise<void>;
}

type Phase = CodexLoginStatus["phase"];
interface RetainedAttempt {
  original: { id: string; flow: CodexLoginFlow } | null;
  status: CodexLoginStatus | null;
  mutation: number;
  cancelRequested: boolean;
  terminalPhase: Phase | null;
  reconciling: boolean;
  notified: Set<Phase>;
}
const attempts = new WeakMap<CodexLoginApi, RetainedAttempt>();
function retained(api: CodexLoginApi) {
  let value = attempts.get(api);
  if (!value) {
    value = { original: null, status: null, mutation: 0, cancelRequested: false, terminalPhase: null, reconciling: false, notified: new Set() };
    attempts.set(api, value);
  }
  return value;
}
const terminal = (phase: Phase | undefined) => phase === "completed" || phase === "failed" || phase === "cancelled";
const polling = (phase: Phase | undefined) => phase === "starting" || phase === "waiting" || phase === "cancelling" || phase === "reconciling";
const phases: Phase[] = ["idle", "starting", "waiting", "cancelling", "reconciling", "completed", "failed", "cancelled", "unconfirmed"];
const withoutActions = (status: CodexLoginStatus): CodexLoginStatus => ({ ...status, canOpenBrowser: false, deviceCode: null });
function snapshotStatus(value: CodexLoginStatus): CodexLoginStatus | null {
  if (!value || !phases.includes(value.phase) || typeof value.message !== "string" || value.message.length > 4096
    || typeof value.canOpenBrowser !== "boolean" || !(value.deviceCode === null || (typeof value.deviceCode === "string"
      && value.deviceCode.length > 0 && value.deviceCode.length <= 256 && !/[\u0000-\u001f\u007f-\u009f]/u.test(value.deviceCode)))) return null;
  if (value.phase === "idle") {
    if (value.id !== null || value.flow !== null || value.canOpenBrowser || value.deviceCode !== null) return null;
  } else if (typeof value.id !== "string" || !/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(value.id)
    || value.id === "00000000-0000-0000-0000-000000000000" || (value.flow !== "browser" && value.flow !== "deviceCode")) return null;
  if ((value.canOpenBrowser || value.deviceCode !== null) && value.phase !== "waiting") return null;
  if (value.deviceCode !== null && value.flow !== "deviceCode") return null;
  return { id: value.id, flow: value.flow, phase: value.phase, message: value.message,
    canOpenBrowser: value.canOpenBrowser, deviceCode: value.deviceCode };
}

/** Native code owns authentication. The UI retains only original attempt identity;
 * browser URLs never cross this interface, and device codes are never cached. */
export function CodexSignIn({ api, active, disabled = false, onConnectionChanged }: Props) {
  const memory = useMemo(() => retained(api), [api]);
  const view = useMemo(() => ({}), [api, active, disabled]);
  const alive = useRef<object | null>(null);
  const callback = useRef(onConnectionChanged);
  callback.current = onConnectionChanged;
  const readTicket = useRef(0);
  const reading = useRef(false);
  const actionTicket = useRef(0);
  const pendingStart = useRef<number | null>(null);
  const [visible, setVisible] = useState<{ view: object; status: CodexLoginStatus | null }>({ view, status: null });
  const [checkedView, setCheckedView] = useState<object | null>(null);
  const [error, setError] = useState<{ view: object; message: string } | null>(null);
  const [checking, setChecking] = useState(false);
  const [action, setAction] = useState<"starting" | "cancelling" | "opening" | null>(null);
  const [choice, setChoice] = useState<CodexLoginFlow | null>(null);
  const flowId = useId();
  const status = visible.view === view ? visible.status : null;
  const messageError = error?.view === view ? error.message : null;
  function current(mutation = memory.mutation) { return active && alive.current === view && mutation === memory.mutation; }
  function show(next: CodexLoginStatus) {
    memory.status = withoutActions(next);
    setVisible({ view, status: next });
  }
  function unconfirmed(message: string) {
    const original = memory.original;
    if (original) show({ ...original, phase: "unconfirmed", message, canOpenBrowser: false, deviceCode: null });
    setCheckedView(null);
    setError({ view, message });
  }
  function accept(value: CodexLoginStatus, mutation: number) {
    if (!current(mutation)) return false;
    const next = snapshotStatus(value);
    const original = memory.original;
    if (!next || (original && (next.id !== original.id || next.flow !== original.flow))) {
      unconfirmed("The sign-in status did not confirm the original attempt. Check its status before continuing.");
      return false;
    }
    if (original && memory.terminalPhase && next.phase !== memory.terminalPhase) {
      unconfirmed("The sign-in status changed unexpectedly. Check the original attempt before continuing.");
      return false;
    }
    if (!original && next.id && next.flow) memory.original = { id: next.id, flow: next.flow };
    if (next.phase === "cancelling") memory.cancelRequested = true;
    if (next.phase === "reconciling") memory.reconciling = true;
    if (memory.reconciling && (next.phase === "starting" || next.phase === "waiting")) {
      unconfirmed("The sign-in status returned an earlier phase. Check the original attempt before continuing.");
      return false;
    }
    if (memory.cancelRequested && !terminal(next.phase) && next.phase !== "cancelling" && next.phase !== "reconciling" && next.phase !== "unconfirmed") {
      unconfirmed("Cancellation has not been confirmed. Check the original sign-in status before continuing.");
      return false;
    }
    show(memory.cancelRequested ? withoutActions(next) : next);
    setError(null); setCheckedView(view);
    if (terminal(next.phase)) { memory.terminalPhase = next.phase; setAction(null); }
    return true;
  }
  async function check() {
    if (!current() || reading.current) return;
    const mutation = memory.mutation;
    const ticket = ++readTicket.current;
    reading.current = true; setChecking(true);
    try {
      const next = await api.status();
      if (current(mutation) && ticket === readTicket.current && accept(next, mutation)
        && pendingStart.current !== null && next.phase !== "starting") {
        // An exact status read can recover a lost start reply. Retire that
        // reply's UI ticket so it cannot later regress the recovered state.
        pendingStart.current = null; actionTicket.current++; setAction(null);
      }
    } catch {
      if (current(mutation) && ticket === readTicket.current) {
        unconfirmed("Could not check Codex sign-in. Check the original status before trying anything else.");
        setCheckedView(null);
      }
    } finally {
      if (current(mutation) && ticket === readTicket.current) { reading.current = false; setChecking(false); }
    }
  }
  useLayoutEffect(() => {
    alive.current = view; reading.current = false;
    setVisible({ view, status: memory.status }); setCheckedView(null); setError(null); setChecking(false); setAction(null);
    return () => { alive.current = null; readTicket.current++; actionTicket.current++; pendingStart.current = null; reading.current = false; };
  }, [view, memory]);
  useEffect(() => { if (active) void check(); }, [view]);
  useEffect(() => {
    if (!active || checking || messageError || !polling(status?.phase)) return;
    const timer = window.setTimeout(() => { void check(); }, 1000);
    return () => window.clearTimeout(timer);
  }, [view, status, checking, messageError]);
  useEffect(() => {
    if (!current() || checkedView !== view || !status || !status.id || status.id !== memory.original?.id || status.flow !== memory.original.flow
      || !(terminal(status.phase) || status.phase === "unconfirmed")
      || memory.notified.has(status.phase)) return;
    memory.notified.add(status.phase);
    try { void Promise.resolve(callback.current()).catch(() => {}); } catch { /* One bounded connection refresh per outcome. */ }
  }, [view, status, checkedView, memory]);

  function invalidateReads() { readTicket.current++; reading.current = false; setChecking(false); }
  async function start() {
    if (!current() || disabled || checkedView !== view || !choice || action || checking
      || !(memory.status?.phase === "idle" || terminal(memory.status?.phase))) return;
    const original = { id: crypto.randomUUID(), flow: choice };
    memory.original = original; memory.cancelRequested = false; memory.terminalPhase = null; memory.reconciling = false; memory.notified.clear();
    const mutation = ++memory.mutation; const ticket = ++actionTicket.current;
    pendingStart.current = ticket;
    invalidateReads(); setError(null); setAction("starting");
    show({ ...original, phase: "starting", message: "Starting official Codex sign-in…", canOpenBrowser: false, deviceCode: null });
    try {
      const next = await api.start({ commandId: original.id, flow: original.flow });
      if (current(mutation) && ticket === actionTicket.current) accept(next, mutation);
    }
    catch {
      if (!current(mutation) || ticket !== actionTicket.current) return;
      unconfirmed("The start reply was interrupted. Checking the original sign-in; it will not be started again.");
      await check();
    } finally {
      if (pendingStart.current === ticket) pendingStart.current = null;
      if (current(mutation) && ticket === actionTicket.current) setAction(null);
    }
  }
  async function cancel() {
    if (!current() || !memory.original || memory.terminalPhase || terminal(memory.status?.phase) || memory.status?.phase === "idle"
      || memory.status?.phase === "cancelling" || memory.status?.phase === "reconciling" || action === "cancelling") return;
    const original = memory.original;
    memory.cancelRequested = true;
    const mutation = ++memory.mutation; const ticket = ++actionTicket.current;
    pendingStart.current = null;
    invalidateReads(); setAction("cancelling"); setError(null);
    show({ ...original, phase: "cancelling", message: "Cancelling the original sign-in and checking its outcome…", canOpenBrowser: false, deviceCode: null });
    try { accept(await api.cancel({ id: original.id }), mutation); }
    catch {
      if (current(mutation) && ticket === actionTicket.current) unconfirmed("The cancellation reply was interrupted. Check the original sign-in status; cancellation is not confirmed.");
    } finally { if (current(mutation) && ticket === actionTicket.current) setAction(null); }
  }
  async function openBrowser() {
    if (!current() || disabled || action || !status?.id || !status.canOpenBrowser || status.phase !== "waiting" || memory.cancelRequested) return;
    const mutation = memory.mutation; const ticket = ++actionTicket.current;
    setAction("opening"); setError(null);
    try { await api.openBrowser({ id: status.id }); }
    catch { if (current(mutation) && ticket === actionTicket.current) setError({ view, message: "Could not open the browser. Check sign-in status before trying Open browser again." }); }
    finally { if (current(mutation) && ticket === actionTicket.current) setAction(null); }
  }

  if (!active) return null;
  const mayStart = status?.phase === "idle" || terminal(status?.phase);
  const mayCancel = !!status?.id && !memory.terminalPhase && !terminal(status.phase) && status.phase !== "idle";
  const code = status?.phase === "waiting" && status.flow === "deviceCode" && !memory.cancelRequested ? status.deviceCode : null;
  return <section className="codex-sign-in" aria-label="Codex sign-in">
    <div className="codex-sign-in-copy"><strong>{polling(status?.phase) ? "Finish signing in to Codex" : "Connect Codex"}</strong>
      <p role={messageError || status?.phase === "failed" || status?.phase === "unconfirmed" ? "alert" : "status"}>
        {messageError ?? (checking && !status ? "Checking Codex sign-in…" : status?.phase === "idle"
          ? "Choose how to sign in using the official Codex account flow." : status?.message ?? "Checking Codex sign-in…")}
      </p>
      {mayCancel && <p>Cancelling this sign-in does not sign out an existing Codex account.</p>}
    </div>
    {mayStart && <fieldset className="codex-sign-in-flows" disabled={disabled || checking || !!action || checkedView !== view}>
      <legend>Sign-in method</legend>
      <label><input type="radio" name={`${flowId}-flow`} checked={choice === "browser"} onChange={() => setChoice("browser")} />Browser</label>
      <label><input type="radio" name={`${flowId}-flow`} checked={choice === "deviceCode"} onChange={() => setChoice("deviceCode")} />Device code</label>
    </fieldset>}
    {code && <div className="codex-sign-in-device"><p>Enter this provider-issued code on the official sign-in page.</p><code aria-label="Device sign-in code">{code}</code></div>}
    <div className="codex-sign-in-actions">
      {mayStart && <button type="button" className="codex-sign-in-primary" disabled={disabled || checking || !!action || checkedView !== view || !choice} onClick={() => void start()}>
        {status?.phase === "idle" ? "Start Codex sign-in" : "Start a new sign-in"}<ArrowUpRight size={14} aria-hidden /></button>}
      {status?.phase === "waiting" && status.canOpenBrowser && !memory.cancelRequested && <button type="button" disabled={disabled || !!action} onClick={() => void openBrowser()}>Open browser<ArrowUpRight size={14} aria-hidden /></button>}
      {mayCancel && <button type="button" disabled={action === "cancelling" || status?.phase === "cancelling" || status?.phase === "reconciling"} onClick={() => void cancel()}>Cancel sign-in</button>}
      <button type="button" disabled={checking} onClick={() => void check()}><RefreshCw size={14} aria-hidden />Check sign-in status</button>
    </div>
  </section>;
}
