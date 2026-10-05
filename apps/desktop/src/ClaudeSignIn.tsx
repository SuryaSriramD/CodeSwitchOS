import { useEffect, useRef, useState } from "react";
import { ArrowUpRight, RefreshCw } from "lucide-react";
import type { ClaudeLoginStatus, DirectChatApi } from "./direct-chat-api";
import "./ClaudeSignIn.css";

type LoginApi = NonNullable<DirectChatApi["claudeLogin"]>;
interface Props {
  api: LoginApi;
  active: boolean;
  disabled?: boolean;
  reauthenticate?: boolean;
  onCompleted: () => void;
}
const pending = (status: ClaudeLoginStatus | null) => status?.phase === "starting" || status?.phase === "waiting";

/** The native broker owns authentication and its lifetime, including while this view is closed. */
export function ClaudeSignIn({ api, active, disabled = false, reauthenticate = false, onCompleted }: Props) {
  const [status, setStatus] = useState<ClaudeLoginStatus | null>(null);
  const [action, setAction] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [uncertain, setUncertain] = useState(false);
  const [code, setCode] = useState("");
  const generation = useRef(0);
  const alive = useRef(false);
  const completed = useRef(new Set<string>());
  const callback = useRef(onCompleted);
  callback.current = onCompleted;

  const accept = (next: ClaudeLoginStatus, token: number) => {
    if (!alive.current || generation.current !== token) return false;
    setStatus(next);
    setError(null);
    if (next.phase !== "idle") setUncertain(false);
    if (next.phase === "completed") {
      const key = next.id ?? "completed";
      if (!completed.current.has(key)) { completed.current.add(key); callback.current(); }
    }
    return true;
  };

  const reconcile = async (token: number) => {
    try { accept(await api.status(), token); }
    catch {
      if (alive.current && generation.current === token) setError("Could not check Claude sign-in. Check status before trying again.");
    }
  };

  useEffect(() => {
    if (!active) return;
    alive.current = true;
    const token = ++generation.current;
    setAction("checking");
    void reconcile(token).finally(() => {
      if (alive.current && generation.current === token) setAction(null);
    });
    return () => { alive.current = false; generation.current++; };
  }, [api, active, reauthenticate]);

  useEffect(() => { setCode(""); }, [status?.id, status?.phase, active]);

  useEffect(() => {
    if (!active || action || error || !pending(status)) return;
    const timer = window.setTimeout(() => {
      const token = ++generation.current;
      setAction("polling");
      void reconcile(token).finally(() => {
        if (alive.current && generation.current === token) setAction(null);
      });
    }, 1000);
    return () => window.clearTimeout(timer);
  }, [api, active, action, error, status]);

  const check = async () => {
    if (action || !active) return;
    const token = ++generation.current;
    setAction("checking");
    await reconcile(token);
    if (alive.current && generation.current === token) setAction(null);
  };

  const start = async () => {
    if (action || !active || disabled || uncertain || !status || pending(status)) return;
    const token = ++generation.current;
    setAction("starting"); setError(null);
    try { accept(await api.start({ commandId: crypto.randomUUID(),
      ...(reauthenticate || status.phase === "completed" ? { reauthenticate: true } : {}) }), token); }
    catch {
      if (!alive.current || generation.current !== token) return;
      setUncertain(true);
      setError("The sign-in response was interrupted. Checking the existing sign-in…");
      await reconcile(token);
    } finally { if (alive.current && generation.current === token) setAction(null); }
  };

  const cancel = async () => {
    if ((action && action !== "polling") || !active || !status?.id) return;
    const token = ++generation.current;
    setAction("cancelling"); setError(null); setCode("");
    try { accept(await api.cancel({ id: status.id }), token); }
    catch {
      if (!alive.current || generation.current !== token) return;
      setUncertain(true);
      await reconcile(token);
    } finally { if (alive.current && generation.current === token) setAction(null); }
  };

  const submitCode = async () => {
    if ((action && action !== "polling") || !active || !status?.id || !status.canSubmitCode || !api.submitCode || !code.trim()) return;
    const token = ++generation.current;
    const value = code.trim();
    setCode(""); setAction("submitting"); setError(null);
    try { accept(await api.submitCode({ id: status.id, code: value }), token); }
    catch {
      if (!alive.current || generation.current !== token) return;
      setUncertain(true);
      await reconcile(token);
    } finally { if (alive.current && generation.current === token) setAction(null); }
  };

  const openBrowser = async () => {
    if ((action && action !== "polling") || !active || !status?.id || !status.canOpenBrowser) return;
    const token = ++generation.current;
    setAction("opening"); setError(null);
    try { await api.openBrowser({ id: status.id }); }
    catch { if (alive.current && generation.current === token) setError("Could not open the browser. Check sign-in status and try Open browser again."); }
    finally { if (alive.current && generation.current === token) setAction(null); }
  };

  const waiting = pending(status) || action === "starting";
  const blocked = (!!action && action !== "polling") || !active || disabled;
  const message = error ?? (uncertain ? "Checking the existing sign-in. It will not be started again." : action === "starting" ? "Opening the official Claude sign-in…"
    : status?.phase === "idle" ? "Connect your Claude subscription through the official Claude Code sign-in."
    : status?.phase === "completed" ? "Sign-in completed. Checking your Claude connection…"
    : status?.message || "Checking Claude sign-in…");
  return <section className="claude-sign-in" aria-label="Claude sign-in">
    <div className="claude-sign-in-copy"><strong>{waiting ? "Finish signing in to Claude" : "Connect Claude Code"}</strong>
      <p role={error || status?.phase === "failed" ? "alert" : "status"}>{message}</p></div>
    <div className="claude-sign-in-actions">
      {waiting ? <>
        {status?.canOpenBrowser && <button type="button" disabled={blocked} onClick={() => void openBrowser()}>Open browser<ArrowUpRight size={14} aria-hidden /></button>}
        {status?.id && <button type="button" disabled={blocked} onClick={() => void cancel()}>Cancel sign-in</button>}
      </> : status?.phase === "completed" ? <><button type="button" className="claude-sign-in-primary" disabled={blocked} onClick={() => void start()}>Sign in again</button><button type="button" disabled={blocked} onClick={() => callback.current()}>Refresh connection</button></>
        : status && !uncertain && <button type="button" className="claude-sign-in-primary" disabled={blocked} onClick={() => void start()}>{status.phase === "idle" ? "Sign in with Claude" : "Try sign-in again"}<ArrowUpRight size={14} aria-hidden /></button>}
      {(error || uncertain || (!status && !action)) && <button type="button" disabled={blocked} onClick={() => void check()}><RefreshCw size={14} aria-hidden />Check sign-in status</button>}
    </div>
    {waiting && status?.canSubmitCode && api.submitCode && <details className="claude-sign-in-code"><summary>Use a sign-in code</summary>
      <p>If Claude shows a code in your browser, paste it here to finish signing in.</p>
      <form onSubmit={event => { event.preventDefault(); void submitCode(); }}>
        <label>Sign-in code<input type="password" autoComplete="off" spellCheck={false} maxLength={4096} value={code} disabled={blocked} onChange={event => setCode(event.target.value)} /></label>
        <button type="submit" disabled={blocked || !code.trim()}>Submit sign-in code</button>
      </form>
    </details>}
  </section>;
}
