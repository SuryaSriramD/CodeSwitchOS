import type { LearningApiOwner } from "./learning-owner";
import type { ReviewEnqueueItem, ReviewEnqueueView } from "./review-enqueue-api";
import { preparationKey, samePreparation, validatePreparation, validatePreparations } from "./review-enqueue-validation";
export interface PreparationRow {
  item: ReviewEnqueueItem; missing: boolean; stopping: boolean; acknowledging: boolean;
  incorporatedPublication: string | null; error: string | null;
}
export interface PreparationProject { rows: Map<string, PreparationRow>; loading: boolean; inspected: boolean; error: string | null }
const owners = new WeakMap<LearningApiOwner, ReviewEnqueueOwner>();
const unavailable = "The original preparation reply is unavailable. Inspect the retained preparation again; no replacement is started.";
export function reviewEnqueueOwner(api: LearningApiOwner): ReviewEnqueueOwner {
  let owner = owners.get(api);
  if (!owner) { owner = new ReviewEnqueueOwner(api); owners.set(api, owner); }
  return owner;
}
export class ReviewEnqueueOwner {
  private listeners = new Set<() => void>();
  private revision = 0;
  private projects = new Map<string, PreparationProject>();
  constructor(readonly api: LearningApiOwner) {}
  subscribe = (fn: () => void) => { this.listeners.add(fn); return () => { this.listeners.delete(fn); }; };
  snapshot = () => this.revision;
  private changed() { this.revision++; this.listeners.forEach(fn => fn()); }
  get available() { return this.api.transport === "native" && !!this.api.listReviewPreparations && !!this.api.stopReviewPreparation && !!this.api.acknowledgeReviewPreparation; }
  project(id: string): PreparationProject {
    let state = this.projects.get(id);
    if (!state) { state = { rows: new Map(), loading: false, inspected: false, error: null }; this.projects.set(id, state); }
    return state;
  }
  private compatible(row: PreparationRow, next: ReviewEnqueueView) {
    const old = row.item.view;
    if (!samePreparation(old.reference, next.reference) || (old.publication && next.publication && (old.publication !== next.publication || !samePreparation(old.receipt, next.receipt)))) throw new Error(unavailable);
  }
  private accept(row: PreparationRow, next: ReviewEnqueueView) {
    this.compatible(row, next);
    const old = row.item.view;
    // A late pending/list response cannot undo a joined result or exact ACK.
    if ((old.publication && !next.publication) || (old.joined && !next.joined) || (old.recoveryRequired && !next.recoveryRequired) || (old.acknowledged && !next.acknowledged)) return;
    row.item.view = { ...next, stopped: old.stopped || next.stopped };
    row.missing = false; row.error = null;
  }
  async inspect(project: string) {
    const state = this.project(project);
    if (!this.available || state.loading) return;
    state.loading = true; state.error = null; this.changed();
    try {
      const items = validatePreparations(await this.api.listReviewPreparations!(project), project);
      // Validate the complete response against every retained original before mutation.
      for (const item of items) {
        const old = state.rows.get(preparationKey(item.owner, item.view.reference.eventId));
        if (old) this.compatible(old, item.view);
      }
      for (const row of state.rows.values()) row.missing = true;
      for (const item of items) {
        const key = preparationKey(item.owner, item.view.reference.eventId), old = state.rows.get(key);
        if (old) { this.accept(old, item.view); old.missing = false; }
        else state.rows.set(key, { item, missing: false, stopping: false, acknowledging: false, incorporatedPublication: null, error: null });
      }
      // Only a complete, validated listing can retire an absent UI projection.
      // Native ACK and rendered incorporation must already settle this exact
      // publication. Missing pending/uncertain originals retain their controls.
      for (const [key, row] of state.rows) {
        const v = row.item.view;
        if (row.missing && !row.stopping && !row.acknowledging && v.acknowledged && v.historyOnly
          && !v.recoveryRequired && (v.joined || v.noWorkerStarted) && v.receipt && v.publication
          && row.incorporatedPublication === v.publication) state.rows.delete(key);
      }
      state.inspected = true;
    } catch { state.error = unavailable; }
    finally { state.loading = false; this.changed(); }
  }
  incorporate(project: string, key: string, publication: string) {
    const row = this.project(project).rows.get(key), v = row?.item.view;
    if (!row || (!v || (!v.joined && !v.noWorkerStarted)) || !v.receipt || v.publication !== publication || v.recoveryRequired || row.incorporatedPublication === publication) return;
    row.incorporatedPublication = publication; this.changed();
  }
  async stop(project: string, key: string) {
    const row = this.project(project).rows.get(key);
    if (!this.available || !row || row.stopping || row.item.view.acknowledged || row.item.view.joined || row.item.view.noWorkerStarted) return;
    const original = structuredClone(row.item);
    row.stopping = true; row.error = null; this.changed();
    try {
      const reply = validatePreparation(await this.api.stopReviewPreparation!(original.owner, project, original.view.reference.eventId), project, original.view.reference);
      if (!reply.stopped) throw new Error(unavailable);
      this.accept(row, reply);
    } catch { row.error = unavailable; }
    finally { row.stopping = false; this.changed(); }
  }
  canAcknowledge(row: PreparationRow) {
    const v = row.item.view;
    return this.available && !row.acknowledging && !v.acknowledged && (v.joined || v.noWorkerStarted) && !!v.receipt && !v.recoveryRequired && !!v.publication && row.incorporatedPublication === v.publication;
  }
  async acknowledge(project: string, key: string) {
    const row = this.project(project).rows.get(key);
    if (!row || !this.canAcknowledge(row)) return;
    const original = structuredClone(row.item), publication = original.view.publication!;
    row.acknowledging = true; row.error = null; this.changed();
    try {
      const reply = validatePreparation(await this.api.acknowledgeReviewPreparation!(original.owner, project, original.view.reference.eventId, publication), project, original.view.reference);
      if (!reply.acknowledged || reply.publication !== publication || !samePreparation(reply.receipt, original.view.receipt)) throw new Error(unavailable);
      this.accept(row, reply);
    } catch { row.error = unavailable; }
    finally { row.acknowledging = false; this.changed(); }
  }
}
