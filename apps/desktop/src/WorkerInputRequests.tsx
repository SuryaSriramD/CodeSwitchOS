import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import type { CoordinatorApi, WorkerInputAnswerReceipt, WorkerInputRequestView, WorkerInputTurnView } from "@codeswitchos/shared";
import { workerInputOwner, type RetainedAnswer, type WorkerInputOwner } from "./worker-input-owner";
import { unavailableInputReason } from "./worker-input-validation";

const answerState: Record<WorkerInputAnswerReceipt["state"], string> = {
  queued: "Answer queued; saving has not been confirmed.",
  applying: "Saving this answer; the result is not confirmed yet.",
  persisted: "Answer saved; delivery to the worker is not confirmed yet.",
  written: "Answer written to the original worker. This does not prove the provider accepted it or completed any action.",
  rejected: "This answer was refused before it was saved.",
  retryRequired: "The saved answer result is unknown. Recover this same answer.",
  reconciliationRequired: "The original worker cannot safely send this answer. Its saved outcome needs reconciliation.",
};
const deadline = (milliseconds: number) => Math.abs(milliseconds) <= 8_640_000_000_000_000
  ? new Date(milliseconds).toISOString() : `${milliseconds} Unix milliseconds`;

type RecoveryFocus = {
  button: HTMLButtonElement; moved: boolean; done: boolean; success: boolean;
  onFocus: (event: FocusEvent) => void;
  onInteraction: () => void;
};
function clearRecoveryFocus(action: RecoveryFocus) {
  document.removeEventListener("focusin", action.onFocus);
  document.removeEventListener("pointerdown", action.onInteraction);
  document.removeEventListener("keydown", action.onInteraction);
}
function AnswerResult({ owner, retained, focusHeading }: {
  owner: WorkerInputOwner; retained: RetainedAnswer; focusHeading: () => void;
}) {
  const focus = useRef<RecoveryFocus | null>(null);
  const [, revisitFocus] = useState(0);
  useEffect(() => () => {
    if (focus.current) clearRecoveryFocus(focus.current);
    focus.current = null;
  }, []);
  useLayoutEffect(() => {
    const action = focus.current;
    if (!action?.done) return;
    clearRecoveryFocus(action);
    focus.current = null;
    if (action.success && !action.moved && !action.button.isConnected && document.activeElement === document.body) focusHeading();
  });
  const recover = (button: HTMLButtonElement) => {
    if (focus.current) clearRecoveryFocus(focus.current);
    const action: RecoveryFocus = { button, moved: document.activeElement !== button, done: false, success: false,
      onFocus: event => { if (event.target !== button) action.moved = true; },
      onInteraction: () => { action.moved = true; } };
    focus.current = action;
    document.addEventListener("focusin", action.onFocus);
    document.addEventListener("pointerdown", action.onInteraction);
    document.addEventListener("keydown", action.onInteraction);
    void owner.recoverAnswer(retained).then(success => {
      // This result must belong to this explicit call. Background status does
      // not satisfy it, and unmount or a later action retires this focus intent.
      if (focus.current !== action) return;
      action.done = true; action.success = success; revisitFocus(value => value + 1);
    });
  };
  return <div className="tool-retry">
    <p role="status">{retained.receipt ? answerState[retained.receipt.state] : "The answer response is not confirmed. Keep this request for recovery."}</p>
    {retained.error && <p role="alert">{retained.error}</p>}
    {retained.receipt?.state !== "written" && retained.receipt?.state !== "rejected" && <button
      className="button secondary" disabled={!owner.canRecoverAnswer(retained)}
      aria-label={`Recover same answer for input ${retained.input.inputId}`}
      onClick={event => recover(event.currentTarget)}>Recover same answer</button>}
    <details><summary>Submitted answer and original request</summary>
      <p>Command <code>{retained.input.commandId}</code> · input <code>{retained.input.inputId}</code></p>
      <p>Dispatch <code>{retained.input.dispatchId}</code> · input ledger revision {retained.input.expectedRevision}</p>
      <p>Request digest <code>{retained.input.requestDigest}</code></p>
      {Object.entries(retained.input.answers).map(([id, values]) => <div key={id}><strong>{id}</strong>
        {values.map((value, index) => <pre key={index}>{value}</pre>)}
      </div>)}
    </details>
  </div>;
}

function StopTask({ owner, turn, moveFocus }: {
  owner: WorkerInputOwner; turn: WorkerInputTurnView; moveFocus: (element: HTMLElement) => void;
}) {
  const retained = owner.stops.get(turn.dispatchId);
  return <div className="tool-actions">
    {!retained?.receipt && <button className="button secondary" disabled={!owner.canStop(turn)}
      aria-label={`${retained ? "Retry original Stop" : "Stop original task"} ${turn.actionId}`}
      onClick={event => { moveFocus(event.currentTarget); void owner.stop(turn); }}>
      {retained ? "Retry original Stop" : "Stop original task"}
    </button>}
    {retained && <p role="status">{retained.receipt?.state === "alreadyEnded"
      ? "The original worker reported that its task had already ended."
      : retained.receipt?.state === "reconciliationRequired"
        ? "Stop requires reconciliation with the original worker."
        : retained.receipt ? "Stop requested. This does not confirm that all activity has ended."
          : "Stop response unknown. Refresh status or retry this same Stop."}</p>}
    {retained?.error && <p role="alert">{retained.error}</p>}
  </div>;
}

function InputRequest({ owner, turn, request, moveFocus, focusHeading }: {
  owner: WorkerInputOwner; turn: WorkerInputTurnView; request: WorkerInputRequestView;
  moveFocus: (element: HTMLElement) => void; focusHeading: () => void;
}) {
  const unavailable = unavailableInputReason(request);
  const retained = owner.retained(turn, request);
  const draft = owner.draft(turn, request);
  const available = owner.canAnswer(turn, request);
  const valid = owner.answerValues(turn, request) !== null;
  return <article className="tool-request" aria-label={`Input request ${request.inputId}`}>
    <h4>Input request <code>{request.inputId}</code></h4>
    <p>{request.phase === "awaitingUser" && available ? "Awaiting your answer" : "Answers are unavailable for this request."}</p>
    <p>Original deadline: <time>{deadline(request.deadlineMs)}</time>{request.deadlineMs <= Date.now() && " · Expired"}</p>
    {request.nativeResolved && <p>The provider reported this request resolved. That does not prove an answer was written.</p>}
    {unavailable ? <p>{unavailable}</p> : <form aria-label={`Answer input request ${request.inputId}`} onSubmit={event => {
      event.preventDefault();
      if (!available || !valid) return;
      moveFocus(event.currentTarget);
      void owner.submit(turn, request);
    }}>
      {request.questions!.map(question => <fieldset key={question.id} disabled={!available}>
        <legend>{question.header}</legend>
        <p>{question.question}</p>
        {question.options?.map((option, index) => <label key={option.label} className="tool-option">
          <input type="radio" name={`${request.inputId}-${question.id}`} value={option.label}
            checked={draft.modes[question.id] === "option" && draft.values[question.id] === option.label}
            aria-describedby={`${request.inputId}-${question.id}-${index}`}
            onChange={() => owner.setDraft(turn, request, question.id, option.label, "option")} />
          {option.label}<small id={`${request.inputId}-${question.id}-${index}`}>{option.description}</small>
        </label>)}
        {question.options && question.isOther && <label><input type="radio" name={`${request.inputId}-${question.id}`}
          checked={draft.modes[question.id] === "other"}
          onChange={() => owner.setDraft(turn, request, question.id, "", "other")} />Write another answer</label>}
        {(!question.options || (question.isOther && draft.modes[question.id] === "other")) && <label>
          {question.header} answer
          <textarea value={draft.values[question.id] ?? ""}
            onChange={event => owner.setDraft(turn, request, question.id, event.currentTarget.value, "other")} />
          <small>Up to 2,048 UTF-8 bytes. Do not enter secrets.</small>
        </label>}
      </fieldset>)}
      {!retained && <button className="button primary" type="submit" disabled={!available || !valid}>Send answers</button>}
    </form>}
    {retained && <AnswerResult owner={owner} retained={retained} focusHeading={focusHeading} />}
    <details><summary>Original input identity</summary>
      <p>Request <code>{request.requestDigest}</code> · identity <code>{request.identityDigest}</code></p>
      <p>Profile <code>{request.profileDigest}</code> · request revision {request.revision}</p>
      {request.nativeIdentity && <p>Native request {request.nativeIdentity.requestId.kind} <code>{request.nativeIdentity.requestId.value}</code>
        · session <code>{request.nativeIdentity.nativeSessionId}</code> · turn <code>{request.nativeIdentity.nativeTurnId}</code> · item <code>{request.nativeIdentity.itemId}</code></p>}
    </details>
  </article>;
}

export function WorkerInputRequests({ api }: { api: CoordinatorApi }) {
  const owner = workerInputOwner(api);
  useSyncExternalStore(owner.subscribe, owner.snapshot, owner.snapshot);
  const heading = useRef<HTMLHeadingElement>(null);
  const [, setClock] = useState(0);
  useEffect(() => {
    if (api.transport !== "native") return;
    owner.refresh();
    const timer = setInterval(() => { owner.refresh(); setClock(value => value + 1); }, 750);
    return () => clearInterval(timer);
  }, [api, owner]);
  const moveFocus = (element: HTMLElement) => {
    if (element.contains(document.activeElement)) heading.current?.focus();
  };
  const focusHeading = () => heading.current?.focus();
  const detached = [...owner.answers.values()].filter(answer => !owner.turns.some(turn =>
    turn.dispatchId === answer.input.dispatchId && turn.requests.some(request => request.inputId === answer.input.inputId)));
  return <section className="tool-approvals" aria-labelledby="worker-input-heading">
    <h2 id="worker-input-heading" tabIndex={-1} ref={heading}>Worker input requests</h2>
    {api.transport !== "native" ? <p>Answering original worker input requests is unavailable in browser preview.</p> : <>
      <p>These questions come from the native provider and are untrusted. An answer can approve a provider, app, or MCP action. Review every question and choice before sending.</p>
      <p>Answers use the task’s existing permissions. A saved or written answer does not prove work resumed or an action succeeded.</p>
      <button className="button secondary" disabled={!owner.recoveryAvailable}
        onClick={() => owner.refresh(true)}>Refresh input and Stop status</button>
      {owner.inputError && <p role="alert">{owner.inputError}</p>}
      {owner.workerError && <p role="alert">{owner.workerError}</p>}
      {!owner.inputReady && !owner.inputError && <p role="status">Loading original input requests…</p>}
      {owner.inputReady && owner.turns.every(turn => turn.requests.length === 0) && detached.length === 0
        && <p>No retained input requests. This does not establish an earlier answer’s outcome.</p>}
      {owner.turns.filter(turn => turn.requests.length > 0).map(turn => <section className="tool-turn" key={turn.dispatchId}
        aria-label={`Worker input task ${turn.actionId}`}>
        <h3>Task <code>{turn.actionId}</code></h3>
        <p>Original project <code>{turn.projectId}</code> · {turn.live ? "Live task observation" : "Historical observation; no live owner"}</p>
        {turn.requests.map(request => <InputRequest key={request.inputId} owner={owner} turn={turn} request={request}
          moveFocus={moveFocus} focusHeading={focusHeading} />)}
        <StopTask owner={owner} turn={turn} moveFocus={moveFocus} />
      </section>)}
      {detached.map(answer => <article key={`${answer.input.dispatchId}:${answer.input.commandId}`} aria-label={`Retained answer ${answer.input.commandId}`}>
        <h3>Original answer awaiting review</h3>
        <p>Original project <code>{answer.original.projectId}</code> · task <code>{answer.original.actionId}</code></p>
        <p>The input request is absent from the current live view. Its submitted answer is retained for exact recovery.</p>
        {answer.question?.questions && <details><summary>Original questions</summary>
          {answer.question.questions.map(question => <div key={question.id}><h4>{question.header}</h4><p>{question.question}</p>
            {question.options?.map(option => <p key={option.label}>{option.label} — {option.description}</p>)}
          </div>)}
        </details>}
        <AnswerResult owner={owner} retained={answer} focusHeading={focusHeading} />
        <StopTask owner={owner} turn={answer.original} moveFocus={moveFocus} />
      </article>)}
    </>}
  </section>;
}
