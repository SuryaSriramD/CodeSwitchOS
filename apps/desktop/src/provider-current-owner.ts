import type { CoordinatorApi, ProviderCurrentApi, ProviderCurrentInspectionView } from "@codeswitchos/shared";
const message = (cause: unknown) => cause instanceof Error ? cause.message : typeof cause === "string" ? cause : "Original provider inspection is unavailable.";
const signature = (api: CoordinatorApi) => { const p = api.providerCurrent; return [api.transport, p, p?.submit, p?.status, p?.list, p?.stop, p?.acknowledge]; };
const ports = (api: CoordinatorApi): ProviderCurrentApi => {
  const p = api.providerCurrent; if (api.transport !== "native" || !p) throw Error("Native provider inspection is unavailable.");
  return { submit: p.submit.bind(p), status: p.status.bind(p), list: p.list.bind(p), stop: p.stop.bind(p), acknowledge: p.acknowledge.bind(p) };
};
function valid(value: ProviderCurrentInspectionView, id: string) {
  if (value.requestId !== id || (value.publication != null && !value.joined)
    || (value.revision != null && (!value.joined || !Number.isSafeInteger(value.revision) || value.revision < 1))) throw Error("Native inspection reply does not match its original request.");
  return structuredClone(value);
}
export interface ProviderInspectionTask {
  id: string; port: ProviderCurrentApi; source: unknown[]; view: ProviderCurrentInspectionView | null;
  error: string | null; submitting: boolean; polling: boolean; stopping: boolean; acknowledging: boolean; acknowledged: boolean; stopRequested: boolean; exists: boolean; stopConfirmed: boolean; stopReplayAttempted: boolean;
}
const owners = new WeakMap<CoordinatorApi, ProviderInspectionOwner>();
/** The same UI owner remains reachable on remount and after capability changes. */
export function providerInspectionOwner(api: CoordinatorApi, previous?: ProviderInspectionOwner) {
  if (previous?.retained) { owners.set(api, previous); return previous; }
  let owner = owners.get(api);
  if (!owner || (!owner.retained && owner.api !== api)) { owner = new ProviderInspectionOwner(api); owners.set(api, owner); }
  return owner;
}
export class ProviderInspectionOwner {
  private revision = 0;
  private listeners = new Set<() => void>();
  private observing: ProviderInspectionTask | null = null;
  task: ProviderInspectionTask | null = null;
  rows: ProviderCurrentInspectionView[] = [];
  private rowsPort: ProviderCurrentApi | null = null;
  private rowsSource: unknown[] = [];
  error: string | null = null;
  refreshing = false;
  constructor(readonly api: CoordinatorApi) {}
  subscribe = (notify: () => void) => { this.listeners.add(notify); return () => { this.listeners.delete(notify); }; };
  snapshot = () => this.revision;
  private changed() { this.revision++; this.listeners.forEach(notify => notify()); }
  get retained() { const t = this.task; return !!t && (!t.acknowledged || t.submitting || t.polling || t.stopping || t.acknowledging); }
  current(api: CoordinatorApi) { return api === this.api && api.transport === "native" && !!api.providerCurrent && (!this.retained || this.task!.source.every((v,i) => v === signature(api)[i])); }
  canStart(api: CoordinatorApi) { return this.current(api) && !this.retained && this.rows.length === 0; }
  async refresh() {
    if (this.refreshing || this.retained || this.api.transport !== "native" || !this.api.providerCurrent) return;
    const selected = signature(this.api), port = ports(this.api); this.refreshing = true; this.changed();
    try {
      const rows = await port.list();
      if (selected.some((v,i) => v !== signature(this.api)[i]) || this.retained) return;
      if (rows.length > 4 || new Set(rows.map(r => r.requestId)).size !== rows.length) throw Error("Retained inspection page is invalid.");
      this.rows = rows.map(row => valid(row, row.requestId)); this.rowsPort = port; this.rowsSource = selected; this.error = null;
    } catch (cause) { this.error = message(cause); }
    finally { this.refreshing = false; this.changed(); }
  }
  private create(id: string): ProviderInspectionTask {
    return { id, port: ports(this.api), source: signature(this.api), view: null, error: null, submitting: false, polling: false, stopping: false, acknowledging: false, acknowledged: false, stopRequested: false, exists: false, stopConfirmed: false, stopReplayAttempted: false };
  }
  start(api: CoordinatorApi) {
    if (!this.canStart(api)) return;
    const task = this.create(crypto.randomUUID()); this.task = task; task.submitting = true; this.changed();
    // Status is independent of this promise. An unresolved submit never causes
    // a replacement request and cannot prevent original Stop/status/ACK.
    void Promise.resolve().then(() => task.port.submit(task.id)).then(value => this.accept(task, value)).catch(cause => { if (!task.view?.joined) task.error = message(cause); }).finally(() => { task.submitting = false; this.changed(); });
    this.observe(task);
  }
  get canRecover() { return !this.retained && this.rowsPort !== null; }
  recover(id: string) {
    if (!this.canRecover || !this.rowsPort || !this.rows.some(row => row.requestId === id)) return;
    const task: ProviderInspectionTask = { id, port: this.rowsPort, source: [...this.rowsSource], view: null, error: null, submitting: false, polling: false, stopping: false, acknowledging: false, acknowledged: false, stopRequested: false, exists: false, stopConfirmed: false, stopReplayAttempted: false };
    this.task = task; this.changed(); this.observe(task);
  }
  private accept(task: ProviderInspectionTask, value: ProviderCurrentInspectionView) {
    if (this.task !== task || task.acknowledged) return;
    const next = valid(value, task.id), old = task.view;
    task.exists = true;
    task.stopConfirmed ||= next.stopped;
    if (old?.joined && !next.joined) return;
    if (old?.joined && (old.revision !== next.revision || old.error !== next.error || old.publication !== next.publication)) throw Error("Original inspection result changed.");
    task.view = { ...next, stopped: next.stopped || old?.stopped === true || task.stopRequested };
    task.error = next.error; this.changed();
    this.replayStop(task);
  }
  async inspect(task = this.task) {
    if (!task || task.polling || task.acknowledged) return;
    task.polling = true; this.changed();
    try { this.accept(task, await task.port.status(task.id)); }
    catch (cause) { if (!task.view?.joined) task.error = message(cause); }
    finally { task.polling = false; this.changed(); }
  }
  private observe(task: ProviderInspectionTask) {
    if (this.observing === task) return;
    this.observing = task;
    void (async () => {
      const end = Date.now() + 10000;
      try {
        for (let reads = 0; reads < 40 && Date.now() < end && this.task === task && !task.view?.joined && !task.acknowledged; reads++) {
          await this.inspect(task);
          if (!task.view?.joined) await new Promise(resolve => setTimeout(resolve, 250));
        }
      } finally { if (this.observing === task) this.observing = null; this.changed(); }
    })();
  }
  private replayStop(task: ProviderInspectionTask) {
    if (this.task !== task || !task.exists || !task.stopRequested || task.stopConfirmed || task.stopReplayAttempted || task.stopping || task.acknowledged) return;
    // A successful original reply proves that an early Stop can now address
    // its native owner. Replay that negative request once, never submit again.
    task.stopReplayAttempted = true;
    void this.stopOriginal(task);
  }
  private async stopOriginal(task: ProviderInspectionTask) {
    task.stopping = true; this.changed();
    try { await task.port.stop(task.id); task.stopConfirmed = true; }
    catch (cause) { task.error = message(cause); }
    finally { task.stopping = false; this.changed(); this.replayStop(task); }
  }
  async stop() {
    const task = this.task; if (!task || task.stopping || task.acknowledged) return;
    task.stopRequested = true;
    await this.stopOriginal(task);
  }
  async acknowledge() {
    const task = this.task, view = task?.view;
    if (!task || task.acknowledged || task.acknowledging || !view?.joined || !view.publication) return;
    task.acknowledging = true; this.changed();
    try { await task.port.acknowledge(task.id, view.publication); task.acknowledged = true; task.error = null; this.rows = this.rows.filter(row => row.requestId !== task.id); }
    catch (cause) { task.error = message(cause); }
    finally { task.acknowledging = false; this.changed(); }
  }
}
