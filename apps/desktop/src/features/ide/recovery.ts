import type { EditorCheckpointRequest, EditorDraftChange, EditorDraftCheckpoint, EditorRecoveryView, IdeApi } from "./api";
const changeKey = (change: EditorDraftChange) => JSON.stringify(change.kind === "upsert" ? [change.document.binding, change.document.path] : [change.binding, change.path]);
/** One ordered checkpoint stream. Lost replies retry exact bytes; tombstones
 * cannot be overtaken by an older edit or a replaced renderer. */
export class EditorRecovery {
  readonly rendererId = crypto.randomUUID();
  view: EditorRecoveryView | null = null;
  error: string | null = null;
  busy = false;
  private opening: Promise<void> | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private pending = new Map<string, EditorDraftChange>();
  private request: EditorCheckpointRequest | null = null;
  private running: Promise<void> | null = null;
  private runtimeReady = false;
  private restorePending: EditorDraftCheckpoint[] | null = null;
  constructor(private api: IdeApi, private changed: () => void, private restored: (documents: EditorDraftCheckpoint[]) => void) {}
  get available() { return this.api.available && !!this.api.openRecovery && !!this.api.checkpointRecovery; }
  get ready() { return this.runtimeReady; }
  get unsaved() { return !!this.pending.size || !!this.request; }
  /** Readiness suspends this stream; it never replaces its renderer, epoch or
   * unconfirmed request. In particular, offline maintenance must not open it. */
  setReady(ready: boolean) {
    const changed = this.runtimeReady !== ready;
    this.runtimeReady = ready;
    if (!ready) this.cancelTimer();
    else {
      this.restore();
      // A genuine failure remains visible until an explicit retry. Readiness
      // transitions must not replay an uncertain checkpoint behind the UI.
      if (!this.error) { void this.open(); if (this.view && this.unsaved) this.schedule(); }
    }
    if (changed) this.changed();
  }
  private restore() {
    if (!this.runtimeReady || !this.restorePending) return;
    const documents = this.restorePending; this.restorePending = null;
    this.restored(documents);
  }
  private cancelTimer() { if (this.timer) clearTimeout(this.timer); this.timer = null; }
  async open() {
    if (!this.available || !this.runtimeReady || this.view) return;
    if (this.opening) return this.opening;
    this.opening = (async () => {
      try {
        this.view = await this.api.openRecovery!({ rendererId: this.rendererId }); this.error = null;
        this.restorePending = this.view.documents; this.restore();
      }
      catch (error) { this.error = `Draft recovery is unavailable: ${String(error)}`; }
      finally { this.opening = null; this.changed(); if (this.pending.size && this.view) this.schedule(); }
    })();
    return this.opening;
  }
  queue(change: EditorDraftChange) { if (!this.available) return; this.pending.set(changeKey(change), structuredClone(change)); this.schedule(); this.changed(); }
  private schedule() {
    this.cancelTimer();
    if (!this.runtimeReady || this.error) return;
    this.timer = setTimeout(() => { this.timer = null; void this.flush(); }, 500);
  }
  async flush(): Promise<void> {
    if (!this.available || !this.runtimeReady) return;
    this.cancelTimer();
    if (this.running) return this.running;
    if (!this.view) { await this.open(); if (!this.view) return; }
    // Several callers may have awaited the same open. Only one can send the
    // next sequence, and readiness may have changed while native storage opened.
    if (!this.runtimeReady) return;
    if (this.running) return this.running;
    this.cancelTimer();
    if (!this.request && !this.pending.size) return;
    if (!this.request) { this.request = { rendererId: this.rendererId, epoch: this.view.epoch, sequence: this.view.sequence + 1, changes: [...this.pending.values()] }; this.pending.clear(); }
    const request = this.request;
    this.running = (async () => {
      this.busy = true; this.changed();
      try {
        const result = await this.api.checkpointRecovery!(request);
        if (result.epoch !== request.epoch || result.sequence !== request.sequence) throw new Error("The checkpoint acknowledgment did not match this editor.");
        this.view = result; this.request = null; this.error = null;
      } catch (error) { this.error = `Draft checkpoint not confirmed: ${String(error)}`; }
      finally { this.busy = false; this.running = null; this.changed(); if (!this.request && this.pending.size) this.schedule(); }
    })();
    return this.running;
  }
  dispose() { this.cancelTimer(); if (!this.error) void this.flush(); this.setReady(false); }
}
