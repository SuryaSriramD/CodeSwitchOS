import type {
  CoordinatorApi, WorkerInputAnswerInput, WorkerInputAnswerReceipt, WorkerInputAnswers,
  WorkerInputRequestView, WorkerInputTurnView, WorkerTurnStopInput, WorkerTurnStopReceipt, WorkerTurnView,
} from "@codeswitchos/shared";
import {
  sameWorkerInputAnswer, unavailableInputReason, validateInputStopReceipt, validateInputStopViews,
  validateWorkerInputAnswer, validateWorkerInputAnswers, validateWorkerInputReceipt,
  validateWorkerInputTurns, workerInputIdentity,
} from "./worker-input-validation";

type Lane = { epoch: number; primary: boolean; recovery: boolean };
const lane = (): Lane => ({ epoch: 0, primary: false, recovery: false });
const busy = (value: Lane) => value.primary || value.recovery;
const room = (value: Lane) => !(value.primary && value.recovery);
export type InputDraft = { identity: string; values: Record<string, string>; modes: Record<string, "option" | "other"> };
export type RetainedAnswer = {
  input: WorkerInputAnswerInput;
  original: WorkerInputTurnView;
  question: WorkerInputRequestView | null;
  lane: Lane;
  receipt: WorkerInputAnswerReceipt | null;
  error: string | null;
};
export type RetainedInputStop = {
  input: WorkerTurnStopInput;
  projectId: string;
  runId: string;
  actionId: string;
  lane: Lane;
  receipt: WorkerTurnStopReceipt | null;
  error: string | null;
};
const copy = <T,>(value: T): T => structuredClone(value);
const key = (dispatch: string, input: string) => `${dispatch}:${input}`;
const committedRank = (state: WorkerInputAnswerReceipt["state"]) =>
  ({ queued: 0, applying: 1, retryRequired: 2, rejected: 3, persisted: 4, reconciliationRequired: 5, written: 6 })[state];

/** Only UI intent survives navigation. Native owner identity and eligibility never do. */
export class WorkerInputOwner {
  turns: WorkerInputTurnView[] = [];
  workers = new Map<string, WorkerTurnView>();
  drafts = new Map<string, InputDraft>();
  answers = new Map<string, RetainedAnswer>();
  stops = new Map<string, RetainedInputStop>();
  inputStatus = lane();
  workerStatus = lane();
  inputError: string | null = null;
  workerError: string | null = null;
  inputReady = false;
  private version = 0;
  private listeners = new Set<() => void>();
  constructor(readonly api: CoordinatorApi) {}
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  snapshot = () => this.version;
  private emit() { this.version++; this.listeners.forEach(listener => listener()); }
  private retire(value: Lane) { value.epoch++; value.primary = false; value.recovery = false; }
  private start(value: Lane, recovery: boolean) {
    if ((busy(value) && !recovery) || !room(value)) return null;
    if (!busy(value)) value.epoch++;
    const slot = value.primary ? "recovery" : "primary";
    value[slot] = true;
    return { epoch: value.epoch, slot } as const;
  }
  get statusBusy() { return busy(this.inputStatus) || busy(this.workerStatus); }
  get recoveryAvailable() { return room(this.inputStatus) || room(this.workerStatus); }
  requestKey(turn: WorkerInputTurnView, request: WorkerInputRequestView) { return key(turn.dispatchId, request.inputId); }
  retained(turn: WorkerInputTurnView, request: WorkerInputRequestView) {
    return [...this.answers.values()].find(item => item.input.dispatchId === turn.dispatchId && item.input.inputId === request.inputId);
  }
  draft(turn: WorkerInputTurnView, request: WorkerInputRequestView) {
    const id = this.requestKey(turn, request);
    const identity = workerInputIdentity(turn, request);
    let current = this.drafts.get(id);
    if (!current || current.identity !== identity) {
      current = { identity, values: Object.create(null), modes: Object.create(null) };
      this.drafts.set(id, current);
    }
    return current;
  }
  setDraft(turn: WorkerInputTurnView, request: WorkerInputRequestView, questionId: string, value: string, mode: "option" | "other") {
    if (!this.canAnswer(turn, request) || !request.questions?.some(question => question.id === questionId)) return;
    const current = this.draft(turn, request);
    current.values[questionId] = value;
    current.modes[questionId] = mode;
    this.emit();
  }
  answerValues(turn: WorkerInputTurnView, request: WorkerInputRequestView): WorkerInputAnswers | null {
    if (!request.questions) return null;
    const draft = this.draft(turn, request);
    const answers = Object.fromEntries(request.questions.map(question => [question.id, [draft.values[question.id] ?? ""]]));
    try { return validateWorkerInputAnswers(answers, request.questions); } catch { return null; }
  }
  canAnswer(turn: WorkerInputTurnView, request: WorkerInputRequestView) {
    const fresh = this.turns.find(item => item.dispatchId === turn.dispatchId);
    const current = fresh?.requests.find(item => item.inputId === request.inputId);
    return this.api.transport === "native" && !this.inputError && !!fresh && fresh.live && fresh.phase === "running"
      && !!current && current.answerAvailable && current.deadlineMs > Date.now()
      && current.revision === request.revision && workerInputIdentity(fresh, current) === workerInputIdentity(turn, request)
      && unavailableInputReason(current) === null && !this.retained(turn, request) && !this.stops.has(turn.dispatchId);
  }
  refresh(recovery = false) {
    // Endpoints settle independently; a hung question read cannot hold Stop facts.
    void this.readInputs(recovery);
    void this.readWorkers(recovery);
  }
  async readInputs(recovery = false) {
    if (this.api.transport !== "native") return;
    const started = this.start(this.inputStatus, recovery);
    if (!started) return;
    this.emit();
    try {
      const incoming = validateWorkerInputTurns(await this.api.getWorkerInputRequests());
      if (this.inputStatus.epoch !== started.epoch) return;
      const merged = incoming.map(turn => {
        const prior = this.turns.find(item => item.dispatchId === turn.dispatchId);
        if (prior && (prior.projectId !== turn.projectId || prior.runId !== turn.runId || prior.actionId !== turn.actionId))
          throw new Error("Changed original worker identity");
        for (const request of turn.requests) {
          const old = prior?.requests.find(item => item.inputId === request.inputId);
          if (old && workerInputIdentity(prior!, old) !== workerInputIdentity(turn, request))
            throw new Error("Changed original input identity");
        }
        if (prior && turn.revision < prior.revision) return { ...prior, live: false,
          requests: prior.requests.map(request => ({ ...request, answerAvailable: false })) };
        return turn;
      });
      for (const turn of incoming) for (const receipt of turn.commands) {
        const commandKey = key(receipt.request.dispatchId, receipt.commandId);
        let retained = this.answers.get(commandKey);
        if (!retained) {
          retained = { input: copy(receipt.request), original: copy(turn),
            question: copy(turn.requests.find(request => request.inputId === receipt.request.inputId) ?? null),
            lane: lane(), receipt: null, error: null };
          this.answers.set(commandKey, retained);
        }
        this.acceptAnswer(retained, receipt);
      }
      this.turns = merged;
      this.inputError = null;
      this.inputReady = true;
      this.retire(this.inputStatus);
    } catch {
      if (this.inputStatus.epoch === started.epoch) this.inputError = "Native input requests could not be verified. Refresh to check the original request.";
    } finally {
      if (this.inputStatus.epoch === started.epoch) this.inputStatus[started.slot] = false;
      this.emit();
    }
  }
  async readWorkers(recovery = false) {
    if (this.api.transport !== "native") return;
    const started = this.start(this.workerStatus, recovery);
    if (!started) return;
    this.emit();
    try {
      const incoming = validateInputStopViews(await this.api.getWorkerTurns());
      if (this.workerStatus.epoch !== started.epoch) return;
      const next = new Map<string, WorkerTurnView>();
      for (const view of incoming) {
        const prior = this.workers.get(view.dispatchId);
        if (prior && (prior.projectId !== view.projectId || prior.runId !== view.runId || prior.actionId !== view.actionId))
          throw new Error("Changed original Stop identity");
        next.set(view.dispatchId, prior && prior.revision > view.revision ? { ...prior, live: false, stopAvailable: false } : view);
        const stopped = this.stops.get(view.dispatchId);
        if (stopped) for (const receipt of view.stops) if (receipt.request.commandId === stopped.input.commandId)
          this.acceptStop(stopped, receipt);
      }
      this.workers = next;
      this.workerError = null;
      this.retire(this.workerStatus);
    } catch {
      if (this.workerStatus.epoch === started.epoch) this.workerError = "Original worker Stop status is unavailable. Refresh it independently of the answer.";
    } finally {
      if (this.workerStatus.epoch === started.epoch) this.workerStatus[started.slot] = false;
      this.emit();
    }
  }
  async submit(turn: WorkerInputTurnView, request: WorkerInputRequestView) {
    if (!this.canAnswer(turn, request)) return;
    const answers = this.answerValues(turn, request);
    if (!answers) return;
    const current = this.turns.find(item => item.dispatchId === turn.dispatchId)!;
    const input = validateWorkerInputAnswer({ commandId: crypto.randomUUID(), dispatchId: turn.dispatchId,
      inputId: request.inputId, expectedRevision: current.revision, requestDigest: request.requestDigest, answers: copy(answers) });
    const retained: RetainedAnswer = { input, original: copy(turn), question: copy(request), lane: lane(), receipt: null, error: null };
    this.answers.set(key(input.dispatchId, input.commandId), retained);
    await this.send(retained, false);
  }
  private acceptAnswer(retained: RetainedAnswer, incoming: WorkerInputAnswerReceipt) {
    const receipt = validateWorkerInputReceipt(incoming, retained.input);
    const previous = retained.receipt;
    if (previous && (!sameWorkerInputAnswer(previous.request, receipt.request)
      || receipt.revision < previous.revision || previous.state === "written"
      || (receipt.revision === previous.revision && committedRank(receipt.state) < committedRank(previous.state)))) return false;
    retained.receipt = receipt;
    retained.error = null;
    if (["persisted", "written", "rejected", "reconciliationRequired"].includes(receipt.state)) this.retire(retained.lane);
    return true;
  }
  canRecoverAnswer(retained: RetainedAnswer) { return room(retained.lane) && retained.receipt?.state !== "written" && retained.receipt?.state !== "rejected"; }
  async recoverAnswer(retained: RetainedAnswer) {
    if (this.answers.get(key(retained.input.dispatchId, retained.input.commandId)) !== retained || !this.canRecoverAnswer(retained)) return false;
    return this.send(retained, true);
  }
  private async send(retained: RetainedAnswer, recovery: boolean): Promise<boolean> {
    const started = this.start(retained.lane, recovery);
    if (!started) return false;
    retained.error = null;
    this.emit();
    try {
      const receipt = await this.api.answerWorkerInput(retained.input);
      if (retained.lane.epoch === started.epoch && this.answers.get(key(retained.input.dispatchId, retained.input.commandId)) === retained
        && this.acceptAnswer(retained, receipt)) return receipt.state === "written" || receipt.state === "rejected";
      return false;
    } catch {
      if (retained.lane.epoch === started.epoch) retained.error = "The answer response is unknown. Recover this exact answer; do not send a changed answer.";
      return false;
    } finally {
      if (retained.lane.epoch === started.epoch) retained.lane[started.slot] = false;
      this.emit();
    }
  }
  canStop(turn: Pick<WorkerInputTurnView, "dispatchId" | "projectId" | "runId" | "actionId">) {
    const prior = this.stops.get(turn.dispatchId);
    if (prior) return !prior.receipt && room(prior.lane);
    const view = this.workers.get(turn.dispatchId);
    return !this.workerError && !!view && view.live && view.stopAvailable && view.projectId === turn.projectId
      && view.runId === turn.runId && view.actionId === turn.actionId;
  }
  async stop(turn: Pick<WorkerInputTurnView, "dispatchId" | "projectId" | "runId" | "actionId">) {
    if (!this.canStop(turn)) return;
    let retained = this.stops.get(turn.dispatchId);
    if (!retained) {
      const original = this.workers.get(turn.dispatchId)!;
      retained = { input: { commandId: crypto.randomUUID(), dispatchId: turn.dispatchId, expectedRevision: original.revision },
        projectId: original.projectId, runId: original.runId, actionId: original.actionId,
        lane: lane(), receipt: null, error: null };
      this.stops.set(turn.dispatchId, retained);
    }
    const started = this.start(retained.lane, true);
    if (!started) return;
    retained.error = null;
    this.emit();
    try {
      const receipt = await this.api.stopWorkerTurn(retained.input);
      if (retained.lane.epoch === started.epoch) this.acceptStop(retained, receipt);
    } catch {
      if (retained.lane.epoch === started.epoch) retained.error = "The Stop response is unknown. Retry the same Stop request or refresh status.";
    } finally {
      if (retained.lane.epoch === started.epoch) retained.lane[started.slot] = false;
      this.emit();
    }
  }
  private acceptStop(retained: RetainedInputStop, value: WorkerTurnStopReceipt) {
    const receipt = validateInputStopReceipt(value, retained.input);
    if (retained.receipt && JSON.stringify(retained.receipt) !== JSON.stringify(receipt)) return;
    retained.receipt = receipt;
    retained.error = null;
    this.retire(retained.lane);
  }
}
const owners = new WeakMap<CoordinatorApi, WorkerInputOwner>();
export function workerInputOwner(api: CoordinatorApi) {
  let owner = owners.get(api);
  if (!owner) { owner = new WorkerInputOwner(api); owners.set(api, owner); }
  return owner;
}
