import type { AppSnapshot, CoordinatorApi, OpenProjectRequest, ProjectOpenReceipt, ProjectSelectionApi, ProjectSelectionView } from "@codeswitchos/shared";

type Api = Pick<CoordinatorApi, "projectSelection" | "openLocalProject" | "getProjectOpenReceipt">;
const key = "codeswitchos.project-selection.v1";
const unavailable = () => Error("The original project request needs a status check before another project can be opened.");
const uuid = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
const integer = (v: unknown): v is number => Number.isSafeInteger(v) && (v as number) >= 0;
export function selectionCodec(request: OpenProjectRequest): string {
  const o = request.operation;
  return JSON.stringify({ commandId: request.commandId, expectedProjectId: request.expectedProjectId, expectedProjectRevision: request.expectedProjectRevision,
    expectedCatalogRevision: request.expectedCatalogRevision, operation: o.kind === "register" ? { kind: o.kind, name: o.name, rootPath: o.rootPath } : { kind: o.kind, projectId: o.projectId } });
}
function freezeRequest(value: OpenProjectRequest): OpenProjectRequest {
  const r = structuredClone(value), o = r?.operation;
  if (!r || !uuid(r.commandId) || !(r.expectedProjectId === null || uuid(r.expectedProjectId)) || !integer(r.expectedProjectRevision)
    || !integer(r.expectedCatalogRevision) || !o || !["register", "select", "remove"].includes(o.kind)
    || (o.kind === "register" ? typeof o.name !== "string" || !o.name.trim() || new TextEncoder().encode(o.name).length > 256
      || typeof o.rootPath !== "string" || !o.rootPath.startsWith("/") || o.rootPath.includes("\0") || new TextEncoder().encode(o.rootPath).length > 4096 : !uuid(o.projectId))) throw unavailable();
  return JSON.parse(selectionCodec(r)) as OpenProjectRequest;
}
export async function selectionDigest(request: OpenProjectRequest): Promise<string> {
  const value = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(selectionCodec(request)));
  return Array.from(new Uint8Array(value), byte => byte.toString(16).padStart(2, "0")).join("");
}
export function checkSelectionReceipt(receipt: ProjectOpenReceipt, request: OpenProjectRequest): void {
  if (!receipt || receipt.commandId !== request.commandId || !uuid(receipt.projectId) || receipt.executionAvailable !== false
    || receipt.projectRevision !== request.expectedProjectRevision + 1 || receipt.catalogRevision !== request.expectedCatalogRevision + 1
    || !integer(receipt.projectRevision) || !integer(receipt.catalogRevision) || typeof receipt.duplicate !== "boolean"
    || (request.operation.kind === "select" && receipt.projectId !== request.operation.projectId)
    || (request.operation.kind === "remove" && receipt.projectId !== request.expectedProjectId)) throw unavailable();
}
export async function checkSelectionView(value: ProjectSelectionView, request: OpenProjectRequest): Promise<ProjectSelectionView> {
  const view = structuredClone(value);
  if (!view || selectionCodec(freezeRequest(view.request)) !== selectionCodec(request) || view.requestDigest !== await selectionDigest(request)
    || [view.returned, view.joined, view.stopped, view.recoveryRequired].some(flag => typeof flag !== "boolean")
    || !(view.error === null || typeof view.error === "string") || !(view.publication === null || uuid(view.publication))
    || (view.joined && !view.returned) || ((view.result !== null || view.publication !== null) && (!view.joined || view.recoveryRequired))
    || (view.joined && !view.recoveryRequired && (!view.publication || (view.result === null && view.error === null)))
    || (view.result !== null && view.error !== null)) throw unavailable();
  if (view.result !== null) checkSelectionReceipt(view.result, request);
  return view;
}
const receiptIdentity = (r: ProjectOpenReceipt) => JSON.stringify([r.commandId, r.projectId, r.projectRevision, r.catalogRevision, r.executionAvailable]);
interface Marker { request: OpenProjectRequest; publication?: string; receipt?: ProjectOpenReceipt; noEffect?: string; }
export class ProjectSelectionOwner {
  request: OpenProjectRequest | null = null;
  view: ProjectSelectionView | null = null;
  blocked = false;
  private submitted = false;
  private discovered = false;
  private discovery: Promise<void> | null = null;
  private stopped = false;
  private historical = false;
  private marker: Marker | null = null;
  private acceptedReceipt: ProjectOpenReceipt | null = null;
  constructor(private readonly api: Api, private readonly native: ProjectSelectionApi) {
    try {
      const text = localStorage.getItem(key);
      if (text !== null) {
        const value = JSON.parse(text) as Marker;
        const request = freezeRequest(value.request);
        if (value.publication !== undefined && !uuid(value.publication)) throw unavailable();
        if (value.receipt !== undefined) checkSelectionReceipt(value.receipt, request);
        if (value.noEffect !== undefined && typeof value.noEffect !== "string") throw unavailable();
        if (value.publication && !value.receipt && value.noEffect === undefined) throw unavailable();
        this.marker = { ...value, request }; this.request = request; this.submitted = true;
      }
    } catch { this.blocked = true; }
  }
  private save(marker: Marker) { localStorage.setItem(key, JSON.stringify(marker)); this.marker = structuredClone(marker); }
  private clear() {
    localStorage.removeItem(key); this.request = null; this.view = null; this.marker = null; this.submitted = false; this.stopped = false; this.historical = false; this.acceptedReceipt = null; this.discovered = false;
  }
  private async list(): Promise<ProjectSelectionView[]> {
    const values = await this.native.list();
    if (!Array.isArray(values) || values.length > 64 || new Set(values.map(v => v?.request?.commandId)).size !== values.length) throw unavailable();
    return Promise.all(values.map(v => checkSelectionView(v, freezeRequest(v.request))));
  }
  async discover(): Promise<void> {
    if (this.blocked) throw unavailable();
    if (this.discovered) return;
    if (this.discovery) return this.discovery;
    this.discovery = (async () => {
      const views = await this.list();
      if (!this.request) {
        if (views.length > 1) { this.blocked = true; throw unavailable(); }
        if (views.length === 1) {
          const view = views[0]; this.save({ request: view.request }); this.request = view.request; await this.accept(view); this.submitted = true;
        }
      } else {
        if (views.some(v => v.request.commandId !== this.request!.commandId)) { this.blocked = true; throw unavailable(); }
        const view = views.find(v => v.request.commandId === this.request!.commandId);
        if (view) await this.accept(view);
        else this.historical = true;
      }
      this.discovered = true;
    })();
    try { await this.discovery; } finally { this.discovery = null; }
  }
  private async accept(value: ProjectSelectionView) {
    if (!this.request) throw unavailable();
    const view = await checkSelectionView(value, this.request), old = this.view;
    if ((old?.joined && !view.joined) || (old?.stopped && !view.stopped) || (old?.publication && view.publication !== old.publication)
      || (old?.result && JSON.stringify(old.result) !== JSON.stringify(view.result))) throw unavailable();
    if (this.marker?.publication && view.publication !== this.marker.publication) throw unavailable();
    if (this.marker?.receipt && view.result && receiptIdentity(this.marker.receipt) !== receiptIdentity(view.result)) throw unavailable();
    this.view = view;
    if (view.result) this.acceptedReceipt = structuredClone(view.result);
    return view;
  }
  async submit(request: OpenProjectRequest): Promise<ProjectOpenReceipt> {
    await this.discover();
    if (this.request && selectionCodec(this.request) !== selectionCodec(request)) throw unavailable();
    if (this.submitted) throw unavailable(); // Unknown original submissions are status-only.
    const frozen = freezeRequest(request); this.save({ request: frozen }); this.request = frozen; this.submitted = true;
    await this.accept(await this.native.submit(structuredClone(frozen)));
    const deadline = Date.now() + 120_000;
    while (!this.view?.joined && !this.view?.recoveryRequired && Date.now() < deadline) {
      if (this.stopped) await this.stop();
      await new Promise(resolve => setTimeout(resolve, 150));
      await this.accept(await this.native.status({ commandId: frozen.commandId }));
    }
    if (!this.view?.result) throw Error(this.view?.error ?? "The original project request is still pending. Check its saved outcome.");
    return structuredClone(this.view.result);
  }
  async recover(request: OpenProjectRequest): Promise<ProjectOpenReceipt | null> {
    await this.discover();
    if (!this.request || selectionCodec(this.request) !== selectionCodec(request)) throw unavailable();
    if (this.marker?.publication && this.marker.receipt) {
      // A retired ACK authenticates cleanup, not renderer-saved receipt fields.
      // Re-read the exact durable original before incorporating or clearing it.
      const saved = await this.api.getProjectOpenReceipt(structuredClone(request));
      if (!saved) return null;
      checkSelectionReceipt(saved, request);
      if (receiptIdentity(saved) !== receiptIdentity(this.marker.receipt)) throw unavailable();
      this.acceptedReceipt = structuredClone(saved);
      return saved;
    }
    if (this.marker?.publication && this.marker.noEffect !== undefined && this.historical) {
      // A local negative marker and an ACK token do not authenticate outcome
      // kind. Recover any actual committed receipt; otherwise retain uncertainty.
      const saved = await this.api.getProjectOpenReceipt(structuredClone(request));
      if (!saved) return null;
      checkSelectionReceipt(saved, request);
      this.acceptedReceipt = structuredClone(saved);
      return saved;
    }
    if (!this.historical) {
      await this.accept(await this.native.status({ commandId: request.commandId }));
      return this.view?.result ?? null;
    }
    const saved = await this.api.getProjectOpenReceipt(structuredClone(request));
    if (!saved) return null;
    checkSelectionReceipt(saved, request);
    this.acceptedReceipt = structuredClone(saved);
    return saved;
  }
  noEffect(): string | null {
    if (this.historical) return null;
    return this.view?.joined && !this.view.recoveryRequired && !this.view.result && this.view.publication ? this.view.error : null;
  }
  async incorporate(request: OpenProjectRequest, receipt: ProjectOpenReceipt, snapshot: AppSnapshot): Promise<void> {
    if (!this.request || selectionCodec(request) !== selectionCodec(this.request)) throw unavailable();
    checkSelectionReceipt(receipt, request);
    if (!this.acceptedReceipt || JSON.stringify(receipt) !== JSON.stringify(this.acceptedReceipt)
      || !integer(snapshot.revision) || snapshot.revision < receipt.projectRevision
      || !snapshot.project || !uuid(snapshot.project.id) || typeof snapshot.project.name !== "string" || !snapshot.project.name
      || typeof snapshot.project.rootPath !== "string" || !snapshot.project.rootPath.startsWith("/")
      || (snapshot.revision === receipt.projectRevision && snapshot.project.id !== receipt.projectId)) throw unavailable();
    if (this.historical) {
      if (this.marker?.publication) {
        try { await this.native.acknowledge({ commandId: request.commandId, publication: this.marker.publication }); }
        catch { /* Complete live-list absence plus the exact durable receipt settles metadata only. */ }
      }
      this.clear(); return;
    }
    const publication = this.marker?.publication ?? this.view?.publication;
    if (!publication || (!this.marker?.receipt && !this.view?.result)) throw unavailable();
    this.save({ request: this.request, publication, receipt }); // Persist incorporation before ACK, including lost replies.
    await this.native.acknowledge({ commandId: request.commandId, publication }); this.clear();
  }
  async acknowledgeNoEffect(): Promise<void> {
    const noEffect = this.noEffect(), publication = this.marker?.publication ?? this.view?.publication;
    if (!this.request || noEffect === null || !publication) throw unavailable();
    this.save({ request: this.request, publication, noEffect });
    await this.native.acknowledge({ commandId: this.request.commandId, publication }); this.clear();
  }
  async stop(): Promise<void> {
    if (!this.request || this.historical) throw unavailable();
    this.stopped = true;
    await this.accept(await this.native.stop({ commandId: this.request.commandId }));
  }
}
const owners = new WeakMap<object, ProjectSelectionOwner>();
export function projectSelectionOwner(api: Api): ProjectSelectionOwner | null {
  if (!api.projectSelection) return null;
  let owner = owners.get(api);
  if (!owner) { owner = new ProjectSelectionOwner(api, api.projectSelection); owners.set(api, owner); }
  return owner;
}
export const submitProjectSelection = (api: Api, request: OpenProjectRequest) => projectSelectionOwner(api)?.submit(request) ?? api.openLocalProject(request);
export const recoverProjectSelection = (api: Api, request: OpenProjectRequest) => projectSelectionOwner(api)?.recover(request) ?? api.getProjectOpenReceipt(request);
export const incorporateProjectSelection = async (api: Api, request: OpenProjectRequest, receipt: ProjectOpenReceipt, snapshot: AppSnapshot) => {
  await projectSelectionOwner(api)?.incorporate(request, receipt, snapshot);
};
