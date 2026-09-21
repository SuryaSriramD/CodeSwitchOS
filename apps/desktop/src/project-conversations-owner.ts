import type {
  ConversationCatalogView, ConversationListRequest, ConversationOperation,
  ConversationReceipt, ConversationRequest, CoordinatorApi,
} from "@codeswitchos/shared";
import { validateConversationCatalog, validateConversationReceipt, validateConversationRequest } from "./project-conversations-validation";

type Lane = { epoch: number; primary: boolean; retry: boolean };
export type ConversationPending = {
  request: ConversationRequest;
  targetTeamId?: string;
  awaiting: boolean;
  absent: boolean;
  receipt: ConversationReceipt | null;
  error: string | null;
  epoch: number;
};
const errorMessage = (error: unknown) => error instanceof Error ? error.message
  : typeof error === "string" ? error : "The conversation response is unavailable. Recover this same request.";
const sameScope = (a: ConversationListRequest | null, b: ConversationListRequest | null) =>
  a?.expectedProjectId === b?.expectedProjectId && a?.expectedProjectRevision === b?.expectedProjectRevision;
const immutableReceipt = (receipt: ConversationReceipt) => JSON.stringify({ ...receipt, duplicate: false });

/** Renderer retention only. Native authenticated reads remain the source of saved state. */
export class ConversationOwner {
  scope: ConversationListRequest | null = null;
  catalog: ConversationCatalogView | null = null;
  catalogError: string | null = null;
  pending: ConversationPending | null = null;
  receiptError: string | null = null;
  catalogLane: Lane = { epoch: 0, primary: false, retry: false };
  receiptLane: Lane = { epoch: 0, primary: false, retry: false };
  evidence = 0;
  private revision = 0;
  private minimumSelectionRevision = 0;
  private listeners = new Set<() => void>();
  constructor(readonly api: CoordinatorApi) {}
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  snapshot = () => this.revision;
  private emit() { this.revision++; this.listeners.forEach(listener => listener()); }
  private retire(lane: Lane) { lane.epoch++; lane.primary = false; lane.retry = false; }
  setScope(scope: ConversationListRequest | null) {
    if (sameScope(this.scope, scope)) return;
    this.scope = scope;
    this.minimumSelectionRevision = 0;
    this.catalog = null;
    this.catalogError = null;
    this.retire(this.catalogLane);
    this.emit();
  }
  observePlanSelection(revision: number) {
    if (!Number.isSafeInteger(revision) || revision <= this.minimumSelectionRevision) return false;
    this.minimumSelectionRevision = revision;
    if (this.catalog && this.catalog.selectionRevision >= revision) return false;
    this.catalog = null;
    this.catalogError = "The conversation list predates the selected plan. Refreshing the current list.";
    this.emit();
    return true;
  }
  get catalogBusy() { return this.catalogLane.primary || this.catalogLane.retry; }
  get receiptBusy() { return this.receiptLane.primary || this.receiptLane.retry; }
  get canRetrySave() {
    const p = this.pending;
    return !!p && !p.awaiting && !p.receipt && p.absent && sameScope(p.request, this.scope);
  }
  get canFinish() {
    const p = this.pending;
    return !!p && (!!p.receipt || (!p.awaiting && p.absent));
  }
  async refresh(recovery = false) {
    const scope = this.scope && { ...this.scope };
    if (!scope || this.api.transport !== "native") return;
    const lane = this.catalogLane;
    if ((this.catalogBusy && !recovery) || (lane.primary && lane.retry)) return;
    if (!this.catalogBusy) lane.epoch++;
    const epoch = lane.epoch;
    const slot = lane.primary ? "retry" : "primary";
    lane[slot] = true;
    this.catalogError = null;
    this.emit();
    try {
      const next = validateConversationCatalog(await this.api.getConversationCatalog(scope), scope);
      if (lane.epoch !== epoch || !sameScope(scope, this.scope)) return;
      if (next.selectionRevision < this.minimumSelectionRevision)
        throw new Error("The conversation list predates the selected plan. Refresh the current list before making changes.");
      const old = this.catalog;
      if (old && (next.revision < old.revision || next.selectionRevision < old.selectionRevision)) {
        throw new Error("An older conversation list arrived. Refresh the current list.");
      }
      if (old && old.revision === next.revision) {
        const unchanged = (view: ConversationCatalogView) => JSON.stringify({ ...view,
          conversations: view.conversations.map(row => ({ ...row, planState: "reserved" })) });
        if (unchanged(old) !== unchanged(next)) throw new Error("The saved conversation identity changed at the same revision.");
        // A later registration can advance without a catalog write; a regression
        // is inconsistent evidence and must never be rewritten into success.
        if (next.conversations.some(row => row.planState === "reserved" && old.conversations.some(previous =>
          previous.conversationId === row.conversationId && previous.planState === "registered")))
          throw new Error("Team registration changed unexpectedly. The previous list is stale; refresh before making changes.");
      }
      this.catalog = next;
      this.retire(lane);
      this.catalogError = null;
    } catch (error) {
      if (lane.epoch === epoch && sameScope(scope, this.scope)) this.catalogError = errorMessage(error);
    } finally {
      if (lane.epoch === epoch) lane[slot] = false;
      this.emit();
    }
  }
  async change(operation: ConversationOperation) {
    if (this.pending || !this.catalog || this.catalogError || this.catalogBusy || !this.scope || this.api.transport !== "native") return;
    const view = this.catalog;
    const target = operation.kind === "create" ? undefined
      : view.conversations.find(row => row.conversationId === operation.conversationId);
    if (operation.kind !== "create" && !target) return;
    if (operation.kind === "create" && view.conversations.length >= view.limit) return;
    const request = validateConversationRequest({
      commandId: crypto.randomUUID(), ...this.scope, expectedCatalogRevision: view.revision,
      expectedSelectionRevision: view.selectionRevision, expectedConversationId: view.selectedConversationId,
      operation: { ...operation },
    });
    const p: ConversationPending = { request, targetTeamId: target?.teamId, awaiting: false,
      absent: false, receipt: null, error: null, epoch: 0 };
    this.pending = p;
    this.receiptError = null;
    this.retire(this.receiptLane);
    await this.send(p);
  }
  private acceptReceipt(p: ConversationPending, receipt: ConversationReceipt) {
    const next = validateConversationReceipt(receipt, p.request, p.targetTeamId);
    if (p.receipt && immutableReceipt(p.receipt) !== immutableReceipt(next)) {
      throw new Error("The original saved receipt changed. Its previous evidence is retained.");
    }
    p.receipt = next;
    p.awaiting = false;
    p.absent = false;
    p.error = null;
    p.epoch++;
    this.retire(this.receiptLane);
    // The receipt describes a historical selection, never the current selection.
    this.evidence++;
    this.catalog = null;
    this.retire(this.catalogLane);
  }
  private async send(p: ConversationPending) {
    this.retire(this.receiptLane);
    p.awaiting = true;
    p.absent = false;
    p.error = null;
    const epoch = ++p.epoch;
    this.emit();
    try {
      const receipt = await this.api.changeConversation(p.request);
      if (this.pending === p && p.epoch === epoch) this.acceptReceipt(p, receipt);
    } catch (error) {
      if (this.pending === p && p.epoch === epoch) p.error = errorMessage(error);
    } finally {
      if (this.pending === p && p.epoch === epoch) p.awaiting = false;
      this.emit();
    }
  }
  async retrySave() { if (this.canRetrySave && this.pending) await this.send(this.pending); }
  async recover(recovery = false) {
    const p = this.pending;
    if (!p || p.receipt) return;
    const lane = this.receiptLane;
    if ((this.receiptBusy && !recovery) || (lane.primary && lane.retry)) return;
    if (!this.receiptBusy) lane.epoch++;
    const epoch = lane.epoch;
    const operationEpoch = p.epoch;
    const slot = lane.primary ? "retry" : "primary";
    lane[slot] = true;
    this.receiptError = null;
    this.emit();
    try {
      const receipt = await this.api.getConversationReceipt(p.request);
      if (this.pending !== p || lane.epoch !== epoch || p.epoch !== operationEpoch) return;
      if (receipt !== null) this.acceptReceipt(p, receipt);
      else {
        // Absence does not stop an IPC promise that may still enter native work.
        p.absent = true;
        this.retire(lane);
      }
    } catch (error) {
      if (this.pending === p && lane.epoch === epoch && p.epoch === operationEpoch) this.receiptError = errorMessage(error);
    } finally {
      if (lane.epoch === epoch) lane[slot] = false;
      this.emit();
    }
  }
  finish() {
    if (!this.canFinish) return false;
    this.pending = null;
    this.retire(this.receiptLane);
    this.receiptError = null;
    this.emit();
    return true;
  }
}
const owners = new WeakMap<CoordinatorApi, ConversationOwner>();
export function conversationOwner(api: CoordinatorApi) {
  let owner = owners.get(api);
  if (!owner) { owner = new ConversationOwner(api); owners.set(api, owner); }
  return owner;
}
