import type { CodexDemoApi, CodexDemoStatus } from "./codex-demo-api";

type State = { value: CodexDemoStatus | null; busy: boolean; error: string | null; uncertain: boolean };
const owners = new WeakMap<CodexDemoApi, CodexDemoOwner>();
const live = (value: CodexDemoStatus | null) => !!value?.run && ["preparing", "running", "stopping"].includes(value.run.phase);

/** Keep the original request through navigation and lost replies. Status never retries a turn. */
class CodexDemoOwner {
  state: State = { value: null, busy: false, error: null, uncertain: false };
  private listeners = new Set<() => void>();
  private reading = false;
  private generation = 0;
  private command: string | null = null;
  constructor(private readonly api: CodexDemoApi) {}
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  snapshot = () => this.state;
  private update(patch: Partial<State>) { this.state = { ...this.state, ...patch }; this.listeners.forEach(listener => listener()); }
  async refresh() {
    if (this.reading || this.state.busy) return;
    this.reading = true;
    const generation = this.generation;
    try {
      const value = await this.api.status();
      if (generation === this.generation) this.update({ value, error: null,
        // An empty snapshot cannot prove a timed-out start did not execute.
        uncertain: this.state.uncertain && !value.run });
    } catch {
      if (generation === this.generation) this.update({ error: "Demo status could not be refreshed. Refresh again to inspect the original run." });
    } finally { this.reading = false; }
  }
  async start() {
    if (this.state.busy || this.state.uncertain || this.command || this.state.value?.run
      || !this.state.value?.runtimeAvailable || !this.state.value.signedIn) return;
    this.command = crypto.randomUUID();
    ++this.generation;
    this.update({ busy: true, error: null });
    try {
      const value = await this.api.start(this.command);
      // A successful preflight reply can explicitly decline a run (for example,
      // if login expired). Only an actual response can release this local latch.
      if (!value.run) this.command = null;
      this.update({ value, uncertain: false });
    }
    catch { this.update({ uncertain: true, error: "The start reply was interrupted. Refresh to inspect the original run; it will not be started again." }); }
    finally { this.update({ busy: false }); }
  }
  async stop() {
    const run = this.state.value?.run;
    if (!run || this.state.busy || !live(this.state.value) || run.phase === "stopping") return;
    ++this.generation;
    this.update({ busy: true, error: null });
    try { this.update({ value: await this.api.stop(run.id) }); }
    catch { this.update({ error: "The Stop reply was interrupted. Refresh to inspect the original run. Stopping has not been confirmed." }); }
    finally { this.update({ busy: false }); }
  }
}
export function codexDemoOwner(api: CodexDemoApi) {
  let owner = owners.get(api);
  if (!owner) { owner = new CodexDemoOwner(api); owners.set(api, owner); }
  return owner;
}
export const codexDemoRunning = live;
