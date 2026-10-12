import type { CoordinatorApi, GithubIssueTaskResult, GithubIssueTaskPage, GithubPublicationOutcome, PublicationCheckEvidence, GithubPublicationPreview, ExternalActionEvidence, ExternalHistoryPage, ExternalHistoryReadView, ExternalHistoryRequest } from "@codeswitchos/shared";
type Project = { id: string; name: string; revision: number };
const unavailable = "This history read could not be verified. Inspect its original status or request a fresh read-only snapshot.";
const owners = new WeakMap<CoordinatorApi, HistoryOwner>();
const signature = (api: CoordinatorApi) => [api.transport, api.getProjectCatalog, api.externalHistory, api.externalHistory?.prepare, api.externalHistory?.read, api.externalHistory?.list, api.externalHistory?.status, api.externalHistory?.stop];
export function historyOwner(api: CoordinatorApi) {
  let owner = owners.get(api);
  if (!owner) { owner = new HistoryOwner(api); owners.set(api, owner); }
  owner.checkSource(); return owner;
}
export class HistoryOwner {
  private source: unknown[];
  private epoch = 0;
  private revision = 0;
  private serial = 0;
  private rowSerial = new Map<string, number>();
  private listeners = new Set<() => void>();
  private stopped = new Set<string>();
  project: Project | null = null;
  page: ExternalHistoryPage | null = null;
  issueTasks: GithubIssueTaskPage | null = null;
  issueTask: GithubIssueTaskResult | null = null;
  evidence: ExternalActionEvidence | null = null;
  publicationPreview: GithubPublicationPreview | null = null;
  publicationChecks: PublicationCheckEvidence | null = null;
  publicationOutcome: GithubPublicationOutcome | null = null;
  rows = new Map<string, ExternalHistoryReadView>();
  pending = false;
  refreshing = false;
  failure: string | null = null;
  omittedReads = 0;
  constructor(readonly api: CoordinatorApi) { this.source = signature(api); }
  checkSource() {
    const source = signature(this.api);
    if (this.source.some((v, i) => v !== source[i])) {
      this.source = source; this.epoch++; this.revision++;
      this.project = null; this.page = null; this.issueTasks = null; this.issueTask = null; this.evidence = null; this.publicationPreview = null; this.publicationChecks = null; this.publicationOutcome = null; this.pending = false; this.refreshing = false;
      this.failure = "The native source changed. Load a fresh history snapshot; previous reads remain available to inspect or stop.";
    }
  }
  snapshot = () => this.revision;
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  private changed() { this.revision++; for (const listener of this.listeners) listener(); }
  private current(epoch: number) { this.checkSource(); return epoch === this.epoch; }
  get available() { return this.api.transport === "native" && this.api.externalHistory != null; }
  private merge(values: ExternalHistoryReadView[], serial: number) {
    for (const v of values) {
      const prior = this.rows.get(v.original);
      if (prior && prior.project !== v.project) throw new Error(unavailable);
    }
    for (const v of values) {
      if ((this.rowSerial.get(v.original) ?? 0) > serial) continue;
      this.rowSerial.set(v.original, serial);
      const prior = this.rows.get(v.original);
      if (prior?.joined && !v.joined) continue;
      this.rows.set(v.original, this.stopped.has(v.original) ? { ...v, stopped: true } : v);
      while (this.rows.size > 72) {
        const omitted = [...this.rows.values()].find(row => row.joined)?.original ?? this.rows.keys().next().value!;
        this.rows.delete(omitted); this.rowSerial.delete(omitted); this.stopped.delete(omitted); this.omittedReads++;
      }
    }
  }
  async loadSelected() {
    if (!this.available || this.pending) return;
    const epoch = this.epoch; this.pending = true; this.failure = null; this.page = null; this.issueTasks = null; this.issueTask = null; this.evidence = null; this.publicationPreview = null; this.publicationChecks = null; this.publicationOutcome = null; this.project = null; this.changed();
    try {
      const catalog = await this.api.getProjectCatalog();
      if (!this.current(epoch)) return;
      const selected = catalog.projects.find(p => p.id === catalog.selectedProjectId);
      if (!selected) throw new Error(unavailable);
      this.project = { id: selected.id, name: selected.name, revision: catalog.projectRevision };
      await this.read({ kind: "page", project: selected.id, after: null, upperBound: null, limit: 32 }, epoch);
    } catch { if (this.current(epoch)) this.failure = unavailable; }
    finally { if (this.current(epoch)) { this.pending = false; this.changed(); } }
  }
  async select(request: ExternalHistoryRequest) {
    if (!this.available || this.pending || request.project !== this.project?.id) return;
    const epoch = this.epoch; this.pending = true; this.failure = null; this.evidence = null; if (request.kind !== "publicationChecks") this.publicationPreview = null; this.publicationChecks = null; this.publicationOutcome = null; this.issueTask = null; this.changed();
    try { await this.read(request, epoch); }
    catch { if (this.current(epoch)) this.failure = unavailable; }
    finally { if (this.current(epoch)) { this.pending = false; this.changed(); } }
  }
  private async read(request: ExternalHistoryRequest, epoch: number) {
    const api = this.api.externalHistory!;
    const serial = ++this.serial;
    const prepared = await api.prepare(request);
    if (!this.current(epoch)) return;
    if (prepared.project !== request.project || prepared.started || prepared.stopped) throw new Error(unavailable);
    this.merge([prepared], serial); this.changed(); // Original is visible before the read IPC.
    if (this.stopped.has(prepared.original)) return;
    const value = await api.read(prepared.original);
    if (!this.current(epoch) || this.stopped.has(prepared.original)) return;
    if (request.kind === "issueTask" && value.kind === "issueTask" && value.task.project === request.project && value.task.original === request.original && value.task.revision === request.revision) this.issueTask = value.task;
    else if (request.kind === "issueTasks" && value.kind === "issueTasks" && value.project === request.project) this.issueTasks = value.page;
    else if (request.kind === "page" && value.kind === "page" && value.project === request.project) this.page = value.page;
    else if (request.kind === "action" && value.kind === "action" && value.evidence.project === request.project && value.evidence.status.original === request.original) this.evidence = value.evidence;
    else if (request.kind === "publication" && value.kind === "publication" && value.preview.project === request.project && value.preview.original === request.original) this.publicationPreview = value.preview;
    else if (request.kind === "publicationWorkflow" && value.kind === "publicationWorkflow" && value.outcome.project === request.project && value.outcome.original === request.original && value.outcome.revision === request.revision) this.publicationOutcome = value.outcome;
    else if (request.kind === "publicationChecks" && value.kind === "publicationChecks" && value.evidence.project === request.project && value.evidence.original === request.original && value.evidence.nativeCheck.reference.batchId === request.check.batchId && value.evidence.nativeCheck.reference.sourceDigest === request.check.sourceDigest) this.publicationChecks = value.evidence;
    else throw new Error(unavailable);
    // Native read returns only after the original handle has joined. Status is
    // still observed separately; no result can create a broker/SDK action.
    this.changed();
    await this.inspect(prepared.original);
  }
  async refresh() {
    if (!this.available || this.refreshing) return;
    const epoch = this.epoch, serial = ++this.serial; this.refreshing = true; this.changed();
    try { const rows = await this.api.externalHistory!.list(); if (this.current(epoch)) this.merge(rows, serial); }
    catch { if (this.current(epoch)) this.failure = unavailable; }
    finally { if (this.current(epoch)) { this.refreshing = false; this.changed(); } }
  }
  async inspect(original: string) {
    if (!this.available) return;
    const epoch = this.epoch, serial = ++this.serial;
    this.rowSerial.set(original, serial);
    try { const row = await this.api.externalHistory!.status(original); if (this.current(epoch)) this.merge([row], serial); }
    catch { if (this.current(epoch)) this.failure = unavailable; }
    finally { if (this.current(epoch)) this.changed(); }
  }
  async stop(original: string) {
    if (!this.available) return;
    const epoch = this.epoch; this.stopped.add(original);
    const row = this.rows.get(original); if (row) this.rows.set(original, { ...row, stopped: true });
    this.evidence = null; this.publicationPreview = null; this.publicationChecks = null; this.publicationOutcome = null; this.issueTask = null; this.changed();
    try { await this.api.externalHistory!.stop(original); }
    catch { if (this.current(epoch)) this.failure = "Stop could not be confirmed. Inspect this original read or request Stop again."; }
    finally { if (this.current(epoch)) this.changed(); }
  }
}
