import type { CoordinatorApi, GithubPublicationPreview, GithubPublicationSelection, ExternalHistoryReadView } from "@codeswitchos/shared";
const owners = new WeakMap<CoordinatorApi, PublicationOwner>();
const signature = (api: CoordinatorApi) => [api.transport, api.githubPublication, api.githubPublication?.prepare, api.githubPublication?.capture, api.githubPublication?.status, api.githubPublication?.list, api.githubPublication?.stop];
const unavailable = "The local preview could not be verified. Inspect the original workflow and its saved preview before preparing another.";
export function publicationOwner(api: CoordinatorApi, project: string | null) { let owner = owners.get(api); if (!owner) { owner = new PublicationOwner(api); owners.set(api, owner); } owner.checkSource(project); return owner; }
export class PublicationOwner {
  private source: unknown[]; private project: string | null = null; private epoch = 0; private revision = 0; private serial = 0;
  private listeners = new Set<() => void>(); private stopped = new Set<string>(); private rowSerial = new Map<string, number>();
  rows = new Map<string, ExternalHistoryReadView>(); preview: GithubPublicationPreview | null = null; pending = false; refreshing = false; failure: string | null = null; omitted = 0;
  constructor(readonly api: CoordinatorApi) { this.source = signature(api); }
  checkSource(project: string | null = this.project) { const source = signature(this.api); if (this.source.some((v, i) => v !== source[i]) || project !== this.project) { this.source = source; this.project = project; this.epoch++; this.revision++; this.preview = null; this.pending = false; this.refreshing = false; } }
  snapshot = () => this.revision;
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  private changed() { this.revision++; for (const listener of this.listeners) listener(); }
  private current(epoch: number) { this.checkSource(); return epoch === this.epoch; }
  get available() { return this.api.transport === "native" && this.api.githubPublication != null; }
  private merge(values: ExternalHistoryReadView[], serial: number) {
    for (const value of values) if (this.rows.has(value.original) && this.rows.get(value.original)!.project !== value.project) throw new Error(unavailable);
    for (const value of values) {
      if ((this.rowSerial.get(value.original) ?? 0) > serial) continue;
      this.rowSerial.set(value.original, serial); if (this.rows.get(value.original)?.joined && !value.joined) continue;
      this.rows.set(value.original, this.stopped.has(value.original) ? { ...value, stopped: true } : value);
      while (this.rows.size > 72) { const id = [...this.rows.values()].find(v => v.joined)?.original ?? this.rows.keys().next().value!; this.rows.delete(id); this.rowSerial.delete(id); this.stopped.delete(id); this.omitted++; }
    }
  }
  async capture(request: GithubPublicationSelection) {
    if (!this.available || this.pending || request.project !== this.project) return;
    const epoch = this.epoch, serial = ++this.serial, api = this.api.githubPublication!, selected = structuredClone(request);
    this.pending = true; this.failure = null; this.preview = null; this.changed();
    try {
      const prepared = await api.prepare(selected);
      if (!this.current(epoch)) return;
      if (prepared.project !== selected.project || prepared.started || prepared.stopped) throw new Error(unavailable);
      this.merge([prepared], serial); this.changed(); // Retained before the effectful local capture await.
      if (this.stopped.has(prepared.original)) return;
      const preview = await api.capture(prepared.original);
      if (!this.current(epoch) || this.stopped.has(prepared.original)) return;
      if (preview.original !== prepared.original || preview.project !== selected.project || preview.issueAction !== selected.issueAction) throw new Error(unavailable);
      this.preview = preview; this.changed(); await this.inspect(prepared.original);
    } catch { if (this.current(epoch)) this.failure = unavailable; }
    finally { if (this.current(epoch)) { this.pending = false; this.changed(); } }
  }
  async inspect(original: string) {
    if (!this.available) return; const epoch = this.epoch, serial = ++this.serial; this.rowSerial.set(original, serial);
    try { const value = await this.api.githubPublication!.status(original); if (this.current(epoch)) this.merge([value], serial); }
    catch { if (this.current(epoch)) this.failure = unavailable; }
    finally { if (this.current(epoch)) this.changed(); }
  }
  async refresh() {
    if (!this.available || this.refreshing) return; const epoch = this.epoch, serial = ++this.serial; this.refreshing = true; this.changed();
    try { const values = await this.api.githubPublication!.list(); if (this.current(epoch)) this.merge(values, serial); }
    catch { if (this.current(epoch)) this.failure = unavailable; }
    finally { if (this.current(epoch)) { this.refreshing = false; this.changed(); } }
  }
  async stop(original: string) {
    if (!this.available) return; const epoch = this.epoch; this.stopped.add(original); const row = this.rows.get(original); if (row) this.rows.set(original, { ...row, stopped: true }); this.preview = null; this.changed();
    try { await this.api.githubPublication!.stop(original); }
    catch { if (this.current(epoch)) this.failure = unavailable; }
    finally { if (this.current(epoch)) this.changed(); }
  }
}
