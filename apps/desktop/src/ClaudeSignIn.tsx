import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ArrowUpRight, RefreshCw } from "lucide-react";
import type { ClaudeLoginApi } from "./direct-chat-api";
import { claudeLoginPending, useClaudeLoginState } from "./claude-login-state";
import "./ClaudeSignIn.css";

interface Props {
  api: ClaudeLoginApi;
  active: boolean;
  disabled?: boolean;
  reauthenticate?: boolean;
  onCompleted: () => void;
  /** True only after fresh, current-view connection inspection; never an inference. */
  onConnectionChanged?: () => Promise<boolean>;
}

/** Authentication outlives this view. Hiding it never releases the retained UI gate. */
export function ClaudeSignIn({ api, active, disabled = false, reauthenticate = false, onCompleted, onConnectionChanged }: Props) {
  const { state, snapshot } = useClaudeLoginState(api);
  const { status, action, error, uncertain, refreshing } = snapshot;
  const view = useMemo(() => ({}), [state, active, reauthenticate]);
  const currentView = useRef(view); currentView.current = view;
  const callbacks = useRef({ onCompleted, onConnectionChanged }); callbacks.current = { onCompleted, onConnectionChanged };
  const [codeDraft, setCodeDraft] = useState({ view, value: "" });
  const code = codeDraft.view === view ? codeDraft.value : "";
  const clearCode = () => setCodeDraft({ view, value: "" });
  const ownedRefresh = useRef<ReturnType<typeof state.beginConnectionRefresh>>(null);
  const autoRefresh = useRef<{ view: object; key: string } | null>(null);
  const current = () => active && currentView.current === view;
  useLayoutEffect(() => {
    currentView.current = view;
    return () => {
      if (currentView.current === view) currentView.current = {};
      if (ownedRefresh.current) { state.abandonConnectionRefresh(ownedRefresh.current); ownedRefresh.current = null; }
    };
  }, [state, view]);
  useEffect(() => { if (active) state.resume(); }, [state, active]);
  useEffect(() => { clearCode(); }, [status?.id, status?.phase, view]);
  useEffect(() => {
    if (!active || error || !claudeLoginPending(status) || action && action !== "starting") return;
    const timer = window.setTimeout(() => { void state.check(true); }, 1000);
    return () => window.clearTimeout(timer);
  }, [state, active, action, error, status]);

  const refreshConnection = async (automatic = false) => {
    if (!current()) return;
    const refresh = callbacks.current.onConnectionChanged;
    if (!refresh) { callbacks.current.onCompleted(); return; }
    const token = state.beginConnectionRefresh(); if (!token) return;
    if (automatic) autoRefresh.current = { view, key: token.key };
    ownedRefresh.current = token;
    let accepted = false;
    try { accepted = await refresh(); } catch { /* A failed refresh cannot confirm the account. */ }
    if (current()) state.finishConnectionRefresh(token, accepted === true);
    else state.abandonConnectionRefresh(token);
    if (ownedRefresh.current === token) ownedRefresh.current = null;
  };
  const terminalKey = state.terminalKey();
  useEffect(() => {
    if (!active || !terminalKey || state.snapshot().action) return;
    if (!callbacks.current.onConnectionChanged) { state.notifyCompleted(() => callbacks.current.onCompleted()); return; }
    if (autoRefresh.current?.view === view && autoRefresh.current.key === terminalKey) return;
    void refreshConnection(true);
  }, [state, active, view, terminalKey, action, refreshing]);

  const start = () => {
    if (!current() || disabled) return;
    clearCode(); void state.start(reauthenticate || status?.phase === "completed");
  };
  const cancel = () => { if (current()) { clearCode(); void state.cancel(); } };
  const submitCode = () => { if (current() && !disabled) { const submitted = code; clearCode(); void state.submitCode(submitted); } };
  const waiting = claudeLoginPending(status);
  const blocked = (!!action && action !== "polling") || !active || disabled || refreshing;
  const statusBlocked = !active;
  const cancelBlocked = !active || !!action && !["starting", "polling", "checking"].includes(action);
  const message = error ?? (uncertain ? "Checking the existing sign-in. It will not be started again." : action === "starting" ? "Opening the official Claude sign-in…"
    : refreshing ? "Checking your current Claude connection…"
    : status?.phase === "idle" ? "Connect your Claude subscription through the official Claude Code sign-in."
    : status?.phase === "completed" ? "Sign-in completed. Checking your Claude connection…"
    : status?.message || "Checking Claude sign-in…");
  if (!active) return null;
  return <section className="claude-sign-in" aria-label="Claude sign-in">
    <div className="claude-sign-in-copy"><strong>{waiting ? "Finish signing in to Claude" : "Connect Claude Code"}</strong>
      <p role={error || status?.phase === "failed" ? "alert" : "status"}>{message}</p></div>
    <div className="claude-sign-in-actions">
      {waiting ? <>
        {status?.canOpenBrowser && !uncertain && <button type="button" disabled={blocked} onClick={() => { if (current()) void state.openBrowser(); }}>Open browser<ArrowUpRight size={14} aria-hidden /></button>}
        {status?.id && <button type="button" disabled={cancelBlocked} onClick={cancel}>Cancel sign-in</button>}
      </> : status?.phase === "completed" ? <button type="button" className="claude-sign-in-primary" disabled={blocked || !!action || uncertain || !!error} onClick={start}>Sign in again</button>
        : status && !uncertain && <button type="button" className="claude-sign-in-primary" disabled={blocked || !!action || !!error} onClick={start}>{status.phase === "idle" ? "Sign in with Claude" : "Try sign-in again"}<ArrowUpRight size={14} aria-hidden /></button>}
      {terminalKey && <button type="button" disabled={blocked} onClick={() => void refreshConnection()}>Refresh connection</button>}
      {(error || uncertain || waiting || action || !status) && <button type="button" disabled={statusBlocked} onClick={() => { if (current()) void state.check(); }}><RefreshCw size={14} aria-hidden />Check sign-in status</button>}
    </div>
    {waiting && status?.canSubmitCode && api.submitCode && !uncertain && <details className="claude-sign-in-code"><summary>Use a sign-in code</summary>
      <p>If Claude shows a code in your browser, paste it here to finish signing in.</p>
      <form onSubmit={event => { event.preventDefault(); submitCode(); }}>
        <label>Sign-in code<input type="password" autoComplete="off" spellCheck={false} maxLength={4096} value={code} disabled={blocked} onChange={event => setCodeDraft({ view, value: event.target.value })} /></label>
        <button type="submit" disabled={blocked || !code.trim()}>Submit sign-in code</button>
      </form>
    </details>}
  </section>;
}
