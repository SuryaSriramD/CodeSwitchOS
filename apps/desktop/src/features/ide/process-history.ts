import type { NativeProcessHistory, NativeProcessPage, NativeProcessReceipt, WorkingCopyBinding } from "@codeswitchos/shared";
import type { IdeApi } from "./api";

export const sameProcessCopy = (a: WorkingCopyBinding, b: WorkingCopyBinding) => a.projectId === b.projectId && a.workingCopyId === b.workingCopyId && a.rootGeneration === b.rootGeneration;
const count = (value: number, minimum = 0) => Number.isSafeInteger(value) && value >= minimum;
const identity = (value: string) => typeof value === "string" && value.length > 0;
export interface ProcessIdentity {
  projectId: string; processRunId?: string; requestId?: string; binding?: WorkingCopyBinding;
  kind?: "ptyShell" | "namedTask"; serviceSessionId?: string | null;
  projectRevision?: number; taskId?: string; version?: string;
}
export function validateProcessReceipt(receipt: NativeProcessReceipt, projectId: string, runId = receipt.processRunId) {
  if (receipt.projectId !== projectId || receipt.processRunId !== runId || !identity(runId) || !identity(receipt.commandId) ||
    !identity(receipt.requestDigest) || !count(receipt.revision, 1) || !count(receipt.projectSequence, 1) || receipt.executionAvailable !== false)
    throw Error("Process receipt does not match its original native identity.");
}
export function validateProcessHistory(history: NativeProcessHistory, expected: ProcessIdentity) {
  const intent = history.intent, descriptor = intent.descriptor;
  validateProcessReceipt(history.receipt, expected.projectId, expected.processRunId ?? intent.processRunId);
  if (history.executionAvailable !== false || intent.format !== 1 || intent.processRunId !== history.receipt.processRunId ||
    descriptor.projectId !== expected.projectId || descriptor.binding.projectId !== expected.projectId || !identity(descriptor.requestId) ||
    !count(descriptor.originalProjectRevision) || !count(intent.projectLifecycleGeneration) || !count(intent.coreGeneration, 1) ||
    !count(intent.preparedAtMs) || !identity(intent.coreInstance) || !identity(intent.originalDescriptorDigest) || !identity(intent.retainedDescriptorDigest) ||
    !count(intent.redactionVersion) || !["ptyShell", "namedTask"].includes(descriptor.kind) ||
    expected.requestId !== undefined && descriptor.requestId !== expected.requestId ||
    expected.binding !== undefined && !sameProcessCopy(descriptor.binding, expected.binding) ||
    expected.kind !== undefined && descriptor.kind !== expected.kind ||
    expected.serviceSessionId !== undefined && descriptor.nativeServiceSessionId !== expected.serviceSessionId ||
    expected.projectRevision !== undefined && descriptor.originalProjectRevision !== expected.projectRevision ||
    expected.taskId !== undefined && descriptor.definition?.taskId !== expected.taskId ||
    expected.version !== undefined && descriptor.definition?.version !== expected.version)
    throw Error("Process history belongs to another request, service, or working copy.");
  if (!['prepared', 'launchIssued', 'spawnObserved', 'launchNotStarted', 'spawnFailed', 'leaderExited', 'unknown'].includes(history.phase) ||
    history.observationPending && !history.liveCoreMatches && history.phase !== 'unknown')
    throw Error("Process history has an invalid recovery state.");
  let sequence = 0;
  const events = new Set<string>();
  for (const observation of history.observations) {
    if (!identity(observation.eventId) || events.has(observation.eventId) || !count(observation.sequence, 1) || observation.sequence <= sequence ||
      !['nativeLauncher', 'nativeWaitid', 'packagedTaskHost'].includes(observation.source) || !count(observation.observedAtMs) || !count(observation.recordedAtMs) || observation.outputCoverage !== 'omitted' || observation.descendantSettlement !== 'unverified')
      throw Error("Process observation has invalid native metadata.");
    events.add(observation.eventId); sequence = observation.sequence;
    const data = observation.data;
    if (!['launchIssued', 'spawnObserved', 'launchNotStarted', 'spawnFailed', 'observationUnknown', 'leaderExited'].includes(data.kind)) throw Error('Unknown native process observation.');
    if (data.kind === 'spawnObserved' && !count(data.startedAtMs) || data.kind === 'leaderExited' &&
      (!count(data.startedAtMs) || !count(data.endedAtMs) || !count(data.durationMs) || data.endedAtMs < data.startedAtMs ||
        data.exitCode !== null && !Number.isSafeInteger(data.exitCode))) throw Error("Process timing or exit evidence is invalid.");
  }
  const lastKind = history.observations.at(-1)?.data.kind;
  const observedPhase = lastKind === 'observationUnknown' ? 'unknown' : lastKind ?? 'prepared';
  const pending = ['prepared', 'launchIssued', 'spawnObserved'].includes(observedPhase);
  if (history.observationPending !== pending || history.phase !== (pending && !history.liveCoreMatches ? 'unknown' : observedPhase)) throw Error('Process state is not supported by its native observations.');
  return history;
}
export function validateProcessPage(page: NativeProcessPage, projectId: string, after: number | null, through: number | null) {
  if (page.executionAvailable !== false || page.batches.length > 16 ||
    page.throughRevision !== null && !count(page.throughRevision) || page.nextRevision !== null && !count(page.nextRevision) ||
    through !== null && page.throughRevision !== through) throw Error("Process history pagination changed its original boundary.");
  let previous = after ?? 0;
  for (const batch of page.batches) {
    validateProcessReceipt(batch.receipt, projectId);
    if (batch.format !== 1 || batch.receipt.projectSequence <= previous || page.throughRevision === null || batch.receipt.projectSequence > page.throughRevision ||
      batch.intent && (batch.intent.processRunId !== batch.receipt.processRunId || batch.intent.descriptor.projectId !== projectId || batch.intent.descriptor.binding.projectId !== projectId))
      throw Error("Process history page contains mismatched or repeated evidence.");
    previous = batch.receipt.projectSequence;
  }
  if ((page.nextRevision ?? 0) !== previous || page.hasMore && (page.nextRevision === null || page.throughRevision === null || previous >= page.throughRevision || !page.batches.length))
    throw Error("Process history cursor cannot advance safely.");
}
interface HistoryView {
  entries: NativeProcessHistory[]; next: number | null; through: number | null; hasMore: boolean;
  loaded: boolean; loading: boolean; error: string | null; epoch: number;
}
const empty = (): HistoryView => ({ entries: [], next: null, through: null, hasMore: false, loaded: false, loading: false, error: null, epoch: 0 });
/** Read-only projections. Neither pagination nor inspection can recreate execution authority. */
export class ProcessHistory {
  private views = new Map<string, HistoryView>();
  private key: string | null = null;
  private projectId: string | null = null;
  private binding: WorkingCopyBinding | null = null;
  constructor(private api: IdeApi, private changed: () => void) {}
  bind(projectId: string | null, binding: WorkingCopyBinding | null) {
    const key = projectId ? JSON.stringify([projectId, binding?.workingCopyId ?? 'original', binding?.rootGeneration ?? '']) : null;
    if (this.key !== key && this.key) this.invalidate(this.views.get(this.key)!);
    this.projectId = projectId; this.binding = binding ? { ...binding } : null;
    this.key = key;
    if (this.key && !this.views.has(this.key)) this.views.set(this.key, empty());
  }
  private invalidate(view: HistoryView) {
    const epoch = view.epoch + 1;
    Object.assign(view, empty(), { epoch });
  }
  get view() { return this.key ? this.views.get(this.key)! : empty(); }
  get available() { return !!this.api.terminalEvidencePage && !!this.api.terminalHistory; }
  async read(expected: ProcessIdentity) {
    if (!this.api.terminalHistory || !expected.processRunId) throw Error('Native process history is unavailable.');
    return validateProcessHistory(await this.api.terminalHistory({ projectId: expected.projectId, processRunId: expected.processRunId }), expected);
  }
  async loadMore(refresh = false) {
    const key = this.key, projectId = this.projectId, binding = this.binding;
    if (!key || !projectId) return;
    const view = this.views.get(key)!;
    if (!refresh && (view.loading || view.loaded && !view.hasMore)) return;
    // Refresh is an independent access check and can supersede a lost reply.
    // Cached command details are hidden until that check completes successfully.
    if (refresh) this.invalidate(view);
    const epoch = ++view.epoch;
    const current = () => this.key === key && this.views.get(key) === view && view.epoch === epoch;
    view.loading = true; view.error = null; this.changed();
    const after = refresh ? null : view.next, through = refresh ? null : view.through;
    try {
      if (!this.api.terminalEvidencePage || !this.api.terminalHistory) throw Error('Native process history is unavailable.');
      const page = await this.api.terminalEvidencePage({ projectId, afterRevision: after, throughRevision: through, limit: 16 });
      if (!current()) return;
      validateProcessPage(page, projectId, after, through);
      const runs = [...new Set(page.batches.map(batch => batch.receipt.processRunId))];
      const histories = await Promise.all(runs.map(processRunId => this.read({ projectId, processRunId })));
      if (!current()) return;
      const entries = new Map<string, NativeProcessHistory>((refresh ? [] : view.entries).map(history => [history.intent.processRunId, history]));
      for (const history of histories) if (binding ? sameProcessCopy(history.intent.descriptor.binding, binding) : history.intent.descriptor.binding.workingCopyId === 'original') entries.set(history.intent.processRunId, history);
      view.entries = [...entries.values()]; view.next = page.nextRevision; view.through = page.throughRevision; view.hasMore = page.hasMore; view.loaded = true;
    } catch (error) {
      if (current()) {
        // A denied exact read can mean the project or its retained content was erased.
        // Do not leave earlier pages visible after that access failure.
        this.invalidate(view); view.error = error instanceof Error ? error.message : String(error); this.changed();
      }
    }
    finally { if (current()) { view.loading = false; this.changed(); } }
  }
}
