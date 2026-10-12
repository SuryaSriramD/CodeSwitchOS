import type { CoordinatorApi, GithubPublicationWorkflowView, GithubPublicationWorkflowSelection, GithubPublicationPreview, NativeCheckEvidenceRef } from "@codeswitchos/shared";
const owners = new WeakMap<CoordinatorApi, WorkflowOwner>();
const signature = (api: CoordinatorApi) => [api.transport, api.githubPublicationWorkflow, ...Object.values(api.githubPublicationWorkflow ?? {})];
const failure = "The original publication needs inspection. Refresh its retained status; no publication request will retry automatically.";
export function publicationWorkflowOwner(api: CoordinatorApi, project: string) { let owner = owners.get(api); if (!owner) { owner = new WorkflowOwner(api); owners.set(api, owner); } owner.bind(project); return owner; }
export class WorkflowOwner {
  private source: unknown[]; private project = ""; private epoch = 0; private revision = 0; private serial = 0;
  private listeners = new Set<() => void>(); private rowSerial = new Map<string, number>(); private verified = new Map<string, number>(); private stopped = new Set<string>();
  private approvals = new Set<string>(); private actions = new Set<string>(); private preparations = new Set<string>();
  rows = new Map<string, GithubPublicationWorkflowView>(); pending = new Set<string>(); failure: string | null = null;
  constructor(readonly api: CoordinatorApi) { this.source = signature(api); }
  bind(project = this.project) { const next = signature(this.api); if (project !== this.project || next.length !== this.source.length || next.some((v, i) => v !== this.source[i])) { this.source = next; this.project = project; this.epoch++; this.revision++; this.pending.clear(); this.verified.clear(); } }
  snapshot = () => this.revision;
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  private changed() { this.revision++; for (const listener of this.listeners) listener(); }
  private current(epoch: number) { this.bind(); return epoch === this.epoch; }
  get available() { return this.api.transport === "native" && this.api.githubPublicationWorkflow != null; }
  private merge(value: GithubPublicationWorkflowView, serial: number) {
    const previous = this.rows.get(value.original);
    if (previous && (previous.project !== value.project || previous.previewOriginal !== value.previewOriginal || previous.grant !== value.grant)) throw new Error(failure);
    if ((this.rowSerial.get(value.original) ?? 0) > serial) return;
    if ((previous?.outcome?.revision ?? 0) > (value.outcome?.revision ?? 0)) return;
    this.rowSerial.set(value.original, serial); this.verified.set(value.original, this.epoch);
    if (value.stopped) this.stopped.add(value.original);
    this.rows.set(value.original, this.stopped.has(value.original) ? { ...value, stopped: true, phase: "stopped", approval: null } : value);
  }
  private async run(key: string, call: () => Promise<GithubPublicationWorkflowView[]>) {
    if (!this.available || this.pending.has(key)) return;
    const epoch = this.epoch, serial = ++this.serial; this.pending.add(key); this.failure = null; this.changed();
    try { const values = await call(); if (this.current(epoch)) for (const value of values) this.merge(value, serial); }
    catch { if (this.current(epoch)) this.failure = failure; }
    finally { if (this.current(epoch)) { this.pending.delete(key); this.changed(); } }
  }
  async prepare(selected: GithubPublicationWorkflowSelection) {
    if (!this.available || selected.check.projectId !== this.project) return;
    const request = structuredClone(selected), key = JSON.stringify(request);
    if (this.preparations.has(key)) return; this.preparations.add(key);
    await this.run(`prepare:${selected.preview}`, async () => {
      const row = await this.api.githubPublicationWorkflow!.prepare(request);
      if (row.project !== request.check.projectId || row.grant !== request.grant || row.previewOriginal !== request.preview) throw new Error(failure);
      return [row];
    });
  }
  async refresh() { await this.run("list", () => this.api.githubPublicationWorkflow!.list()); }
  async inspect(original: string) { await this.run(`status:${original}`, async () => { const value = await this.api.githubPublicationWorkflow!.status(original); if (value.original !== original) throw new Error(failure); return [value]; }); }
  matches(row: GithubPublicationWorkflowView, preview: GithubPublicationPreview, check: NativeCheckEvidenceRef) {
    return this.verified.get(row.original) === this.epoch && row.project === this.project && row.project === preview.project && row.previewOriginal === preview.original && !row.stopped && row.approval !== null
      && row.approval.previewDigest === preview.contentDigest && row.approval.restDigest === preview.restPlan?.digest && row.approval.gitDataDigest === preview.gitData?.digest && JSON.stringify(row.approval.check) === JSON.stringify(check);
  }
  async approve(row: GithubPublicationWorkflowView, preview: GithubPublicationPreview, check: NativeCheckEvidenceRef) {
    if (!this.matches(row, preview, check) || row.phase !== "review" || this.approvals.has(row.original)) return;
    this.approvals.add(row.original);
    await this.run(`approve:${row.original}`, async () => [await this.api.githubPublicationWorkflow!.approve(row.original, row.approval!.digest)]);
  }
  async activate(row: GithubPublicationWorkflowView) { if (this.verified.get(row.original) !== this.epoch || row.project !== this.project || row.stopped || row.phase !== "approved") return; await this.run(`activate:${row.original}`, async () => [await this.api.githubPublicationWorkflow!.activate(row.original)]); }
  async prepareAction(row: GithubPublicationWorkflowView, reconciliation: boolean) {
    if (this.verified.get(row.original) !== this.epoch || row.project !== this.project || row.stopped || row.phase !== "ready" || (row.action && (!row.action.joined || !row.action.outcome))) return;
    const after = row.action?.original ?? null;
    await this.run(`action:${row.original}`, async () => [await this.api.githubPublicationWorkflow!.prepareAction(row.original, after, reconciliation)]);
  }
  async submit(row: GithubPublicationWorkflowView) {
    const action = row.action;
    if (!action || action.started || action.joined || row.stopped || row.project !== this.project || this.verified.get(row.original) !== this.epoch || this.actions.has(action.original)) return;
    this.actions.add(action.original); // Retain the native action before the submission await.
    await this.run(`submit:${row.original}`, async () => { const result = await this.api.githubPublicationWorkflow!.submitAction(row.original, action.original); if (result.action?.original !== action.original) throw new Error(failure); return [result]; });
  }
  async stop(original: string) {
    if (!this.available) return; const epoch = this.epoch; this.stopped.add(original); const row = this.rows.get(original); if (row) this.rows.set(original, { ...row, stopped: true, phase: "stopped", approval: null }); this.changed();
    try { await this.api.githubPublicationWorkflow!.stop(original); } catch { if (this.current(epoch)) this.failure = "Stop is not confirmed. Request Stop again for this original publication."; }
    finally { if (this.current(epoch)) this.changed(); }
  }
}
