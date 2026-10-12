import type { CoordinatorApi, GithubIssueTaskApi, GithubIssueTaskSelection, GithubIssueTaskView, Provider } from "@codeswitchos/shared";
export interface IssueTaskSnapshot { rows: GithubIssueTaskView[]; pending: boolean; refreshing: boolean; attempted: boolean; submitted: ReadonlySet<string>; stopped: ReadonlySet<string>; failure: string | null }
const signature = (api: CoordinatorApi) => { const n = api.githubIssueTasks; return [api.transport, n, n?.prepare, n?.submit, n?.status, n?.list, n?.stop, api.getProjectCatalog]; };
const owners = new WeakMap<CoordinatorApi, Map<string, IssueTaskOwner>>();
export function issueTaskOwner(api: CoordinatorApi, project: string, session: string, issue: string): IssueTaskOwner {
  let map = owners.get(api); if (!map) { map = new Map(); owners.set(api, map); }
  const key = JSON.stringify([project, session, issue]); let owner = map.get(key);
  if (!owner) { owner = new IssueTaskOwner(api, project, session, issue); map.set(key, owner); } return owner;
}
export class IssueTaskOwner {
  private readonly source: unknown[];
  private readonly native: GithubIssueTaskApi | null;
  private readonly catalog: CoordinatorApi["getProjectCatalog"];
  private readonly listeners = new Set<() => void>();
  private readonly prepared = new Map<string, GithubIssueTaskSelection>();
  private readonly rowSerial = new Map<string, number>();
  private serial = 0;
  private readonly statusReads = new Map<string, Promise<void>>();
  private stopPending = false;
  private snapshot: IssueTaskSnapshot = {rows:[], pending:false, refreshing:false, attempted:false, submitted:new Set(), stopped:new Set(), failure:null};
  constructor(private readonly api: CoordinatorApi, readonly project: string, readonly session: string, readonly issue: string) {
    this.source = signature(api); const n = api.githubIssueTasks;
    this.native = n ? {prepare:n.prepare.bind(n), submit:n.submit.bind(n), status:n.status.bind(n), list:n.list.bind(n), stop:n.stop.bind(n)} : null;
    this.catalog = api.getProjectCatalog.bind(api);
  }
  subscribe = (notify: () => void) => { this.listeners.add(notify); return () => { this.listeners.delete(notify); }; };
  getSnapshot = () => this.snapshot;
  current = () => this.api.transport === "native" && this.native !== null && this.source.every((v, i) => v === signature(this.api)[i]);
  canSubmit(original: string) { return this.current() && this.prepared.has(original) && !this.snapshot.submitted.has(original) && !this.snapshot.stopped.has(original) && !this.stopPending; }
  private update(patch: Partial<IssueTaskSnapshot>) { this.snapshot = {...this.snapshot, ...patch}; for (const notify of this.listeners) notify(); }
  private merge(view: GithubIssueTaskView, serial: number) {
    if (view.project !== this.project || view.session !== this.session || view.issueAction !== this.issue) throw new Error("Original issue task source changed");
    if ((this.rowSerial.get(view.original) ?? 0) > serial) return;
    const old = this.snapshot.rows.find(v => v.original === view.original);
    if (old && ((old.started && !view.started) || (old.returned && !view.returned) || (old.joined && !view.joined))) throw new Error("Original issue task state regressed");
    this.rowSerial.set(view.original, serial);
    const stopped = view.stopped || this.snapshot.stopped.has(view.original);
    const rows = new Map(this.snapshot.rows.map(v => [v.original, v])); rows.set(view.original, {...view, stopped});
    this.update({rows:[...rows.values()]});
  }
  async prepare(provider: Provider, title: string, instructions: string) {
    if (!this.current() || !this.native || this.snapshot.attempted || this.snapshot.pending || this.snapshot.rows.length) return;
    this.update({attempted:true, pending:true, failure:null});
    try {
      const catalog = await this.catalog();
      if (!this.current() || this.stopPending || catalog.selectedProjectId !== this.project || !Number.isSafeInteger(catalog.projectRevision) || catalog.projectRevision < 1) throw new Error("Project selection changed");
      const selected: GithubIssueTaskSelection = {session:this.session, task:{project:this.project, projectRevision:catalog.projectRevision, issueAction:this.issue, provider, title, instructions}};
      const serial = ++this.serial, view = await this.native.prepare(selected);
      if (view.started || view.project !== this.project || view.session !== this.session || view.issueAction !== this.issue) throw new Error("Original task differs");
      this.prepared.set(view.original, selected); this.merge(view, serial);
      if (this.stopPending || !this.current()) await this.stop(view.original);
    } catch { this.update({failure:"Preparation is unresolved. Refresh retained tasks; preparation will not retry automatically."}); }
    finally { this.update({pending:false}); }
  }
  async submit(original: string) {
    if (!this.native || !this.canSubmit(original) || this.snapshot.pending) return;
    this.update({pending:true, submitted:new Set([...this.snapshot.submitted, original]), failure:null});
    const serial = ++this.serial;
    try { this.merge(await this.native.submit(original), serial); }
    catch { this.update({failure:"The original copy reply is uncertain. Refresh its status; creating a replacement is disabled."}); }
    finally { this.update({pending:false}); }
    void this.observe(original);
  }
  async refresh() {
    if (!this.native || this.snapshot.refreshing) return;
    const serial = ++this.serial; this.update({refreshing:true, failure:null});
    try { for (const view of await this.native.list()) if (view.project === this.project && view.session === this.session && view.issueAction === this.issue) {
      this.merge(view, serial);
      if (this.stopPending) void this.stop(view.original);
    } }
    catch { this.update({failure:"Retained task status is unavailable. No task or copy was retried."}); }
    finally { this.update({refreshing:false}); }
  }
  async status(original: string) {
    const retained = this.statusReads.get(original); if (retained) return retained;
    if (!this.native) return; const native = this.native, serial = ++this.serial;
    // Retain the exact outstanding read independently of mutation and Stop.
    const read = Promise.resolve().then(async () => {
      try { this.merge(await native.status(original), serial); }
      catch { this.update({failure:"Original status is unavailable. Retry this same status read or request Stop."}); }
      finally { this.statusReads.delete(original); }
    });
    this.statusReads.set(original, read); return read;
  }
  private async observe(original: string) {
    const deadline = Date.now() + 10000;
    for (let reads = 0; reads < 40 && Date.now() < deadline; reads++) {
      const row = this.snapshot.rows.find(v => v.original === original);
      if (!this.current() || row?.joined) return;
      await new Promise(resolve => setTimeout(resolve, 250));
      if (Date.now() >= deadline || !this.current()) return;
      await this.status(original);
    }
  }
  async stop(original?: string) {
    if (!this.native) return;
    if (!original) this.stopPending = true;
    const ids = original ? [original] : this.snapshot.rows.map(v => v.original);
    this.update({stopped:new Set([...this.snapshot.stopped, ...ids]), submitted:new Set([...this.snapshot.submitted, ...ids]), rows:this.snapshot.rows.map(v => ids.includes(v.original) ? {...v, stopped:true} : v)});
    for (const id of ids) try { await this.native.stop(id); } catch { this.update({failure:"Stop is not confirmed. Request Stop again for the same original task."}); }
  }
}
