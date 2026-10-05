import { useEffect, useSyncExternalStore } from "react";
import type { ClaudeLoginApi, ClaudeLoginStatus } from "./direct-chat-api";

type Action = "starting" | "checking" | "polling" | "cancelling" | "opening" | "submitting" | null;
type Snapshot = Readonly<{ status: ClaudeLoginStatus | null; blocked: boolean; uncertain: boolean; error: string | null; action: Action; refreshing: boolean }>;
type Terminal = "completed" | "failed" | "cancelled";
export const claudeLoginPending = (status: ClaudeLoginStatus | null) => status?.phase === "starting" || status?.phase === "waiting";
const terminal = (status: ClaudeLoginStatus | null): Terminal | null => status && ["completed", "failed", "cancelled"].includes(status.phase) ? status.phase as Terminal : null;
const states = new WeakMap<ClaudeLoginApi, ClaudeLoginState>();
const unknown = "Could not confirm the original Claude sign-in. Check its status before continuing.";

/** UI coordination only. Native code still owns authentication and request identity. */
class ClaudeLoginState {
  private value: Snapshot = { status: null, blocked: true, uncertain: false, error: null, action: null, refreshing: false };
  private listeners = new Set<() => void>();
  private discovered = false;
  private epoch = 0;
  private authenticationGeneration = 0;
  private read = 0;
  private operation = 0;
  private startTicket: number | null = null;
  private refresh = 0;
  private originalRequest: Parameters<ClaudeLoginApi["start"]>[0] | null = null;
  private attemptId: string | null = null;
  private settled: Terminal | null = null;
  private completedNotified = false;
  constructor(private api: ClaudeLoginApi) {}
  snapshot = () => this.value;
  generation = () => this.authenticationGeneration;
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  private update(patch: Partial<Snapshot>) {
    if (!this.value.blocked && patch.blocked === true) this.authenticationGeneration++;
    this.value = { ...this.value, ...patch }; for (const listener of this.listeners) listener();
  }
  discover = () => { if (!this.discovered) { this.discovered = true; void this.check(); } };
  resume = () => { if (!this.discovered) this.discover(); else if (this.value.blocked && (this.originalRequest || this.attemptId)) void this.check(); };
  private fail(message = unknown) { this.update({ blocked: true, uncertain: !!(this.originalRequest || this.attemptId), error: message }); }
  private accept(next: ClaudeLoginStatus): boolean {
    if (next?.phase === "idle" && (this.originalRequest || this.attemptId)) {
      this.update({ blocked: true, uncertain: true, error: "Checking the existing sign-in. It will not be started again." }); return false;
    }
    if (!next || !["idle", "starting", "waiting", "completed", "failed", "cancelled"].includes(next.phase)
      || (next.phase === "idle" ? next.id !== null : typeof next.id !== "string" || !next.id)
      || (this.attemptId !== null && next.id !== this.attemptId)
      || (this.settled !== null && next.phase !== this.settled)) { this.fail(); return false; }
    const firstTerminal = this.settled === null && terminal(next) !== null;
    if (next.id !== null) {
      if (this.attemptId === null && this.originalRequest === null) this.authenticationGeneration++;
      this.attemptId = next.id;
    }
    this.settled = terminal(next);
    this.startTicket = null;
    this.update({ status: { ...next }, uncertain: false, error: null,
      blocked: next.phase === "idle" ? false : claudeLoginPending(next) || firstTerminal ? true : this.value.blocked,
      action: this.value.action === "starting" ? null : this.value.action });
    return true;
  }
  /** Exact original command when known; discovery-only attempts stay pinned to their native ID. */
  check = async (poll = false) => {
    const epoch = this.epoch, ticket = ++this.read;
    // Read-only recovery remains available even when an earlier IPC mutation
    // never returns. Its late reply cannot replace this newer observation.
    this.operation++; this.startTicket = null;
    if (this.value.refreshing) { this.refresh++; this.update({ refreshing: false }); }
    this.update({ blocked: true, action: poll ? "polling" : "checking" });
    try {
      const next = await this.api.status(this.originalRequest ? { commandId: this.originalRequest.commandId } : undefined);
      if (this.epoch === epoch && this.read === ticket) this.accept(next);
    } catch {
      if (this.epoch === epoch && this.read === ticket) this.fail("Could not check Claude sign-in. Check status before trying again.");
    } finally {
      if (this.epoch === epoch && this.read === ticket && ["checking", "polling"].includes(this.value.action ?? "")) this.update({ action: null });
    }
  };
  start = async (reauthenticate: boolean) => {
    if (this.value.action || this.value.refreshing || this.value.uncertain || this.value.error
      || !this.value.status || claudeLoginPending(this.value.status)) return;
    this.epoch++; this.authenticationGeneration++; this.read++; this.refresh++;
    this.originalRequest = Object.freeze({ commandId: crypto.randomUUID(), ...(reauthenticate ? { reauthenticate: true } : {}) });
    this.attemptId = null; this.settled = null; this.completedNotified = false;
    const epoch = this.epoch, ticket = ++this.operation;
    this.startTicket = ticket;
    // Publish the block and immutable original command before crossing the API boundary.
    this.update({ blocked: true, uncertain: false, error: null, action: "starting", refreshing: false,
      status: { id: null, phase: "starting", message: "Opening the official Claude sign-in…", canOpenBrowser: false } });
    try {
      const next = await this.api.start(this.originalRequest);
      if (this.epoch === epoch && this.startTicket === ticket) this.accept(next);
    } catch {
      if (this.epoch !== epoch || this.startTicket !== ticket) return;
      this.startTicket = null;
      this.update({ action: null, uncertain: true, error: "The sign-in response was interrupted. Checking the existing sign-in…" });
      await this.check();
    } finally {
      if (this.epoch === epoch && this.startTicket === ticket) { this.startTicket = null; this.update({ action: null }); }
    }
  };
  cancel = async () => {
    if (!this.attemptId || this.settled || this.value.action && !["polling", "checking", "starting"].includes(this.value.action)) return;
    await this.mutate("cancelling", id => this.api.cancel({ id }));
  };
  submitCode = async (code: string) => {
    if (!this.value.status?.canSubmitCode || !this.api.submitCode || !code.trim() || this.value.uncertain || this.settled) return;
    await this.mutate("submitting", id => this.api.submitCode!({ id, code: code.trim() }));
  };
  private async mutate(action: Action, invoke: (id: string) => Promise<ClaudeLoginStatus>) {
    if (!this.attemptId || this.value.action && !["polling", "checking", "starting"].includes(this.value.action)) return;
    const epoch = this.epoch, ticket = ++this.operation, id = this.attemptId;
    this.read++; this.startTicket = null;
    this.update({ action, blocked: true, error: null });
    try {
      const next = await invoke(id);
      if (this.epoch === epoch && this.operation === ticket) this.accept(next);
    } catch {
      if (this.epoch !== epoch || this.operation !== ticket) return;
      this.update({ action: null }); this.fail(); await this.check();
    } finally {
      if (this.epoch === epoch && this.operation === ticket && this.value.action === action) this.update({ action: null });
    }
  }
  openBrowser = async () => {
    if (!this.attemptId || !this.value.status?.canOpenBrowser || this.value.uncertain || this.settled
      || this.value.action && !["polling", "checking"].includes(this.value.action)) return;
    const epoch = this.epoch, ticket = ++this.operation, id = this.attemptId;
    this.read++; this.update({ action: "opening", error: null });
    try { await this.api.openBrowser({ id }); }
    catch { if (this.epoch === epoch && this.operation === ticket) this.update({ error: "Could not open the browser. Check sign-in status and try Open browser again." }); }
    finally { if (this.epoch === epoch && this.operation === ticket) this.update({ action: null }); }
  };
  terminalKey = () => this.settled && !this.value.uncertain ? `${this.epoch}:${this.attemptId}:${this.settled}` : null;
  notifyCompleted = (notify: () => void) => {
    if (this.settled === "completed" && !this.value.uncertain && !this.completedNotified) { this.completedNotified = true; notify(); }
  };
  beginConnectionRefresh = () => {
    const key = this.terminalKey();
    if (!key || this.value.refreshing || this.value.action) return null;
    const ticket = ++this.refresh;
    this.update({ blocked: true, refreshing: true });
    return { key, ticket };
  };
  finishConnectionRefresh = (token: { key: string; ticket: number }, accepted: boolean) => {
    if (this.refresh !== token.ticket || this.terminalKey() !== token.key) return;
    this.refresh++;
    this.update({ refreshing: false, blocked: !accepted, error: accepted ? null : "Sign-in has settled, but the current connection is not confirmed. Refresh connection before continuing." });
  };
  abandonConnectionRefresh = (token: { key: string; ticket: number }) => {
    if (this.refresh === token.ticket) { this.refresh++; this.update({ refreshing: false }); }
  };
}

export function claudeLoginState(api: ClaudeLoginApi) {
  let state = states.get(api); if (!state) { state = new ClaudeLoginState(api); states.set(api, state); } return state;
}
export function useClaudeLoginState(api: ClaudeLoginApi) {
  const state = claudeLoginState(api);
  return { state, snapshot: useSyncExternalStore(state.subscribe, state.snapshot, state.snapshot) };
}
const noSubscribe = () => () => {};
const unblocked = () => false;
export function useClaudeAuthenticationBlocked(api?: ClaudeLoginApi): boolean {
  const state = api ? claudeLoginState(api) : null;
  useEffect(() => { state?.discover(); }, [state]);
  return useSyncExternalStore(state?.subscribe ?? noSubscribe, state ? () => state.snapshot().blocked : unblocked, state ? () => state.snapshot().blocked : unblocked);
}
export function isClaudeAuthenticationBlocked(api?: ClaudeLoginApi): boolean { return api ? claudeLoginState(api).snapshot().blocked : false; }
export function getClaudeAuthenticationGeneration(api?: ClaudeLoginApi): number { return api ? claudeLoginState(api).generation() : 0; }
