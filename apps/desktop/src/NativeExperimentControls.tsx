import { useEffect, useId, useRef, useSyncExternalStore } from "react";
import type { CoordinatorApi, NativeExperimentEvidence, NativeExperimentHistory, NativeExperimentIssue, NativeExperimentPhase, NativeExperimentView, PrepareNativeExperimentRequest, RunExperimentPositiveRequest, RunExperimentRestrictedRequest } from "@codeswitchos/shared";
import { evidenceSlots, retainExperimentEvidence, retainNativeExperimentView, validateNativeExperimentHistory, validateNativeExperimentView } from "./native-experiment-validation";

type Api = Pick<CoordinatorApi, "transport" | "prepareNativeExperiment" | "runExperimentPositiveControl" | "runExperimentRestrictedCanary" | "getNativeExperimentStatus" | "getNativeExperimentHistory" | "stopNativeExperiment">;
type Kind = "prepare" | "positive" | "restricted";
type Request = PrepareNativeExperimentRequest | RunExperimentPositiveRequest | RunExperimentRestrictedRequest;
type Command = { kind: Kind; request: Request; inFlight: boolean; uncertain: boolean };
type Read = { serial: number; inFlight: boolean; checkedFor: string | null; failed: boolean };
type Memory = {
  version: number; listeners: Set<() => void>; epoch: number; view: NativeExperimentView | null;
  history: NativeExperimentHistory | null; live: "unknown" | "present" | "absent"; ownerLost: boolean;
  commands: Partial<Record<Kind, Command>>; actionFailed: Kind | null;
  stop: { experimentId: string; inFlight: boolean; uncertain: boolean } | null;
  statusRead: Read; historyRead: Read;
};
// Exactly one attempted experiment, three original commands, two snapshots and
// one Stop control per API. Navigation owns none of the native resources.
const retained = new WeakMap<Api, Memory>();
function memoryFor(api: Api) {
  let memory = retained.get(api);
  if (!memory) {
    const read = (): Read => ({ serial: 0, inFlight: false, checkedFor: null, failed: false });
    memory = { version: 0, listeners: new Set(), epoch: 0, view: null, history: null, live: "unknown", ownerLost: false,
      commands: {}, actionFailed: null, stop: null, statusRead: read(), historyRead: read() };
    retained.set(api, memory);
  }
  return memory;
}
function changed(memory: Memory) { memory.version++; memory.listeners.forEach(listener => listener()); }
function invalidate(memory: Memory) { memory.epoch++; memory.statusRead.checkedFor = null; memory.historyRead.checkedFor = null; }
const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
function commandMatches(command: Command, view: NativeExperimentView) {
  if (command.kind === "prepare") return same(command.request, view.prepare);
  return (command.request as RunExperimentPositiveRequest).experimentId === view.experimentId
    && (command.kind === "positive" ? view.positiveCommandId : view.restrictedCommandId) === command.request.commandId;
}
function remember(memory: Memory, value: unknown) {
  const next = validateNativeExperimentView(value);
  if (memory.ownerLost) throw new Error("Original owner unavailable");
  const prepare = memory.commands.prepare;
  if (prepare && !same(prepare.request, next.prepare)) throw new Error("Different original preparation");
  for (const kind of ["positive", "restricted"] as const) {
    const command = memory.commands[kind]; const incoming = kind === "positive" ? next.positiveCommandId : next.restrictedCommandId;
    if (command && incoming && !commandMatches(command, next)) throw new Error("Different original command");
  }
  if (memory.history?.experimentId === next.experimentId) retainExperimentEvidence(memory.history.evidence, next.evidence);
  const accepted = retainNativeExperimentView(memory.view, next); memory.view = accepted; memory.live = "present";
  for (const command of Object.values(memory.commands)) if (commandMatches(command, accepted)) { command.uncertain = false; if (memory.actionFailed === command.kind) memory.actionFailed = null; }
  if (memory.stop?.experimentId === accepted.experimentId && accepted.stopRequested) memory.stop.uncertain = false;
  return accepted;
}
const phaseLabels: Record<NativeExperimentPhase, string> = {
  checking: "Checking preparation prerequisites", preparing: "Preparing the experiment workspace", prepared: "Preparation observed; positive control has not started",
  positiveRunning: "Positive control is running", positiveObserved: "Positive control observed; restricted control has not started",
  restrictedRunning: "Restricted control is running", restrictedObserved: "Restricted control observed",
  persistencePending: "Waiting for a saved acknowledgment", stopped: "Stop requested", preflightUnavailable: "Preparation prerequisites unavailable",
  reservationUncertain: "Reservation outcome uncertain", historyOnly: "Original owner unavailable", reconciliationRequired: "Native outcome requires reconciliation",
};
const issueLabels: Record<NativeExperimentIssue, string> = {
  signingUnavailable: "The app signing prerequisites are unavailable", candidateUnavailable: "The fixed runtime candidate is unavailable",
  candidateMismatch: "The runtime candidate changed", stopped: "Stop was requested", persistence: "A saved acknowledgment is pending",
  reservationUncertain: "The reservation outcome is uncertain", historicalReservation: "A saved reservation already occupies the experiment slot",
  ownerLost: "The original native owner is unavailable", nativeUncertain: "Native effects need reconciliation", sourceUnavailable: "The saved source could not be verified",
};
const evidenceLabels = { reserved: "Reservation recorded", intent: "Intent recorded", allocationStarted: "Allocation may have started", allocationObserved: "Allocation observed",
  preparationStarted: "Preparation may have started", prepared: "Preparation observed", stagingStarted: "Configuration staging may have started", staged: "Configuration observed",
  claimed: "Launch or input claimed", observed: "Observation recorded", stopped: "Stop recorded", reconciliationRequired: "Reconciliation required" };
const stageLabels = { reservation: "Reservation", preparation: "Workspace preparation", configuration: "Configuration", intent: "Fixed execution input", positive: "Positive control", restricted: "Restricted control" };
function Evidence({ evidence }: { evidence: NativeExperimentEvidence }) {
  return <dl className="account-facts">{evidenceSlots.map(key => <div key={key}>
    <dt>{stageLabels[key]}</dt><dd>{evidence[key] ? <>
      <span>{evidenceLabels[evidence[key]!.phase]} · saved revision {evidence[key]!.revision}</span>
      <details><summary>Saved source</summary><p>Command <code>{evidence[key]!.commandId}</code></p>
        <p>Event <code>{evidence[key]!.eventId}</code> · sequence {evidence[key]!.eventSequence}</p>
        <p>Record digest <code>{evidence[key]!.recordDigest}</code></p></details>
    </> : "Not recorded in this read"}</dd>
  </div>)}</dl>;
}

export function NativeExperimentControls({ api, browser }: { api: Api; browser: boolean }) {
  const memory = memoryFor(api), instance = useId();
  useSyncExternalStore(listener => { memory.listeners.add(listener); return () => { memory.listeners.delete(listener); }; }, () => memory.version);
  const navigation = useRef({ api, browser, generation: 0 });
  if (navigation.current.api !== api || navigation.current.browser !== browser) navigation.current = { api, browser, generation: navigation.current.generation + 1 };
  const scope = `${instance}:${navigation.current.generation}`;
  const current = useRef({ scope, memory, mounted: false }); current.current.scope = scope; current.current.memory = memory;
  useEffect(() => { current.current.mounted = true; return () => { current.current.mounted = false; }; }, [api, browser]);
  const active = () => current.current.mounted && current.current.scope === scope && current.current.memory === memory;
  const unavailable = browser || api.transport !== "native";
  const checked = memory.statusRead.checkedFor === scope && !memory.statusRead.inFlight;
  const historyChecked = memory.historyRead.checkedFor === scope && !memory.historyRead.inFlight;
  const view = memory.view;
  const live = memory.live === "present" && !memory.ownerLost;
  const busy = Object.values(memory.commands).some(command => command.inFlight);
  const localStop = memory.stop !== null;

  const readStatus = async () => {
    if (unavailable || memory.statusRead.inFlight) return;
    const lane = memory.statusRead, serial = ++lane.serial, epoch = memory.epoch;
    lane.inFlight = true; lane.checkedFor = null; lane.failed = false; changed(memory);
    try {
      const value = await api.getNativeExperimentStatus();
      if (!active() || lane.serial !== serial || memory.epoch !== epoch) return;
      if (value === null) {
        memory.live = "absent";
        if (memory.view) memory.ownerLost = true; // keep earlier facts, never revive this lane
      } else remember(memory, value);
      if (memory.epoch === epoch) lane.checkedFor = scope;
    } catch { if (active() && lane.serial === serial) lane.failed = true; }
    finally { if (lane.serial === serial) lane.inFlight = false; changed(memory); }
  };
  const readHistory = async () => {
    if (unavailable || memory.historyRead.inFlight) return;
    const lane = memory.historyRead, serial = ++lane.serial, epoch = memory.epoch;
    lane.inFlight = true; lane.checkedFor = null; lane.failed = false; changed(memory);
    try {
      const value = await api.getNativeExperimentHistory();
      if (!active() || lane.serial !== serial || memory.epoch !== epoch) return;
      const next = validateNativeExperimentHistory(value, memory.history);
      if (memory.view?.experimentId === next.experimentId) retainExperimentEvidence(memory.view.evidence, next.evidence);
      memory.history = next;
      // Newer saved evidence can make a previously read live snapshot too old
      // for a new action. It never creates a live owner or updates live phase.
      if (memory.view?.experimentId === next.experimentId) {
        try { retainExperimentEvidence(next.evidence, memory.view.evidence); } catch { memory.statusRead.checkedFor = null; }
      }
      if (memory.epoch === epoch) lane.checkedFor = scope;
    } catch { if (active() && lane.serial === serial) lane.failed = true; }
    finally { if (lane.serial === serial) lane.inFlight = false; changed(memory); }
  };
  const canAct = (kind: Kind) => {
    if (unavailable || !checked || busy || memory.ownerLost) return false;
    const original = memory.commands[kind];
    const pendingKind = view?.restrictedCommandId ? "restricted" : view?.positiveCommandId ? "positive" : "prepare";
    if (original && live && view?.ownerRetained && !view.running && view.phase === "persistencePending" && pendingKind === kind) return true;
    if (localStop || view?.stopRequested || view?.running || view?.persistencePending) return false;
    if (kind === "prepare") return memory.live === "absent" && memory.view === null && historyChecked && memory.history?.experimentId === null && (!original || original.uncertain);
    if (!live || !view?.ownerRetained || view.evidence.intent?.revision !== 1 || view.evidence.intent.phase !== "intent") return false;
    if (original && !original.uncertain) return false;
    if (original && (original.request as RunExperimentPositiveRequest).expectedIntentDigest !== view.evidence.intent.recordDigest) return false;
    if (kind === "positive") return view.phase === "prepared" && view.positiveCommandId === null;
    return view.phase === "positiveObserved" && view.restrictedCommandId === null && view.evidence.positive?.revision === 2 && view.evidence.positive.phase === "observed"
      && (!original || (original.request as RunExperimentRestrictedRequest).expectedPositiveDigest === view.evidence.positive.recordDigest);
  };
  const act = async (kind: Kind) => {
    if (!canAct(kind)) return;
    let command = memory.commands[kind];
    if (!command) {
      const commandId = crypto.randomUUID();
      const request: Request = kind === "prepare" ? { commandId, expectedCapacityRevision: 0 }
        : kind === "positive" ? { experimentId: view!.experimentId, commandId, expectedIntentRevision: 1, expectedIntentDigest: view!.evidence.intent!.recordDigest }
        : { experimentId: view!.experimentId, commandId, expectedIntentRevision: 1, expectedIntentDigest: view!.evidence.intent!.recordDigest, expectedPositiveRevision: 2, expectedPositiveDigest: view!.evidence.positive!.recordDigest };
      command = { kind, request, inFlight: false, uncertain: true }; memory.commands[kind] = command;
    }
    command.inFlight = true; command.uncertain = true; memory.actionFailed = null; invalidate(memory); changed(memory);
    try {
      const value = kind === "prepare" ? await api.prepareNativeExperiment(command.request as PrepareNativeExperimentRequest)
        : kind === "positive" ? await api.runExperimentPositiveControl(command.request as RunExperimentPositiveRequest)
        : await api.runExperimentRestrictedCanary(command.request as RunExperimentRestrictedRequest);
      if (!active()) return;
      const next = validateNativeExperimentView(value); if (!commandMatches(command, next)) throw new Error("Different original request");
      // A status/Stop reply can overtake an action reply. An older matching reply
      // acknowledges the same command but may not replace newer verified facts.
      if (!memory.view || next.revision >= memory.view.revision) remember(memory, next);
      else if (memory.view.experimentId !== next.experimentId || !same(memory.view.prepare, next.prepare)) throw new Error("Different original owner");
      command.uncertain = false;
    } catch { if (active() && command.uncertain) memory.actionFailed = kind; }
    finally { command.inFlight = false; invalidate(memory); changed(memory); }
  };
  const stop = async () => {
    const id = memory.view?.experimentId;
    if (unavailable || !id || memory.ownerLost || memory.live !== "present" || memory.view?.phase === "historyOnly" || memory.stop?.inFlight) return;
    const operation = memory.stop ?? { experimentId: id, inFlight: false, uncertain: true };
    if (operation.experimentId !== id) return;
    memory.stop = operation; operation.inFlight = true; operation.uncertain = true; invalidate(memory); changed(memory);
    try {
      const value = await api.stopNativeExperiment({ experimentId: operation.experimentId });
      if (!active()) return;
      const next = validateNativeExperimentView(value); if (next.experimentId !== operation.experimentId || !next.stopRequested) throw new Error("Stop is unconfirmed");
      if (!memory.view || next.revision >= memory.view.revision) remember(memory, next);
      else if (!memory.view.stopRequested) throw new Error("Stop state changed");
      operation.uncertain = false;
    } catch { /* Keep exact experiment and independent Stop retry available. */ }
    finally { operation.inFlight = false; invalidate(memory); changed(memory); }
  };
  const actionLabel = (kind: Kind) => {
    const command = memory.commands[kind];
    if (command?.inFlight) return kind === "prepare" ? "Requesting preparation…" : kind === "positive" ? "Requesting positive control…" : "Requesting restricted control…";
    if (command && (command.uncertain || view?.phase === "persistencePending")) return kind === "prepare" ? "Retry original preparation" : kind === "positive" ? "Retry original positive control" : "Retry original restricted control";
    return kind === "prepare" ? "Prepare native experiment" : kind === "positive" ? "Run positive control" : "Run restricted control";
  };
  const stopAvailable = !unavailable && live && Boolean(view) && view?.phase !== "historyOnly" && !memory.stop?.inFlight;
  return <section className="card" aria-label="Native experiment controls">
    <h2>Native experiment controls</h2>
    <p>Explicitly prepare one app-wide experiment with a retained 256 MiB reservation, then run each control separately. Preparation uses native encrypted storage and a fixed synthetic fixture. These stages send no model or account requests.</p>
    <p>The reservation remains occupied after completion or failure. Stop and terminal observations do not prove cleanup, resource release, or native qualification.</p>
    {unavailable ? <p>Native experiment controls are available only in the desktop app. Browser preview makes no native requests.</p> : <>
      <div className="button-row">
        <button className="button secondary" disabled={memory.statusRead.inFlight} onClick={() => void readStatus()}>{memory.statusRead.inFlight ? "Reading live experiment status…" : "Refresh live experiment status"}</button>
        <button className="button secondary" disabled={memory.historyRead.inFlight} onClick={() => void readHistory()}>{memory.historyRead.inFlight ? "Reading saved experiment history…" : "Refresh saved experiment history"}</button>
      </div>
      {memory.statusRead.failed && <p role="alert">Live status could not be verified. Last verified facts and original requests are retained. Stop remains available for the known original experiment.</p>}
      {memory.historyRead.failed && <p role="alert">Saved history could not be verified. Last verified history is retained; it cannot enable a live action.</p>}
      {memory.actionFailed && <p role="alert">The action reply is uncertain. Refresh live status before retrying the exact original request. No replacement command will be created.</p>}
      {memory.stop?.uncertain && !memory.stop.inFlight && <p role="alert">The Stop reply is uncertain. Retry Stop for the same experiment or refresh live status. No durable Stop receipt is implied.</p>}
      {!view && <p>Read live status and saved history before preparing. A lost preparation reply may require a status read to recover the experiment ID before Stop is available.</p>}
      {view && <>
        <h3>{phaseLabels[view.phase]}</h3>
        <p>{live && checked ? "Latest verified live status" : "Last verified status; refresh to check the current owner"} · control revision {view.revision}.</p>
        <p>Attempted experiment <code>{view.experimentId}</code> · preparation command <code>{view.prepare.commandId}</code>.</p>
        {view.issue && <p>{issueLabels[view.issue]}. This does not authorize another reservation or reconstruct the original owner.</p>}
        {view.stopRequested && <p>Stop is requested in the live broker. Native exit, cleanup and release remain separate.</p>}
        {view.persistencePending && <p>The original owner retains an unacknowledged record. An explicit retry uses its original command and hashes; it cannot repeat native effects.</p>}
        <details><summary>Last verified live evidence</summary><Evidence evidence={view.evidence} /></details>
      </>}
      {memory.ownerLost && <p>The previous live owner is unavailable. Saved observations and commands cannot recreate it.</p>}
      <div className="button-row">{(["prepare", "positive", "restricted"] as const).map(kind => <button key={kind} className="button secondary" disabled={!canAct(kind)} onClick={() => void act(kind)}>{actionLabel(kind)}</button>)}
        <button className="button secondary" disabled={!stopAvailable} onClick={() => void stop()}>{memory.stop?.inFlight ? "Requesting experiment Stop…" : memory.stop?.uncertain ? "Retry experiment Stop" : "Stop experiment"}</button>
      </div>
      <p>Positive control runs the fixed helper. Restricted control starts Codex App Server for the fixed command test. Neither stage starts automatically.</p>
      {Object.values(memory.commands).length > 0 && <details><summary>Retained original requests</summary>{Object.values(memory.commands).map(command => <div key={command.kind}>
        <p>{stageLabels[command.kind === "prepare" ? "preparation" : command.kind]} command <code>{command.request.commandId}</code>{command.uncertain ? " · outcome unresolved" : " · command observed"}.</p>
        {"expectedIntentDigest" in command.request && <p>Expected fixed-input digest <code>{command.request.expectedIntentDigest}</code></p>}
        {"expectedPositiveDigest" in command.request && <p>Expected positive-control digest <code>{command.request.expectedPositiveDigest}</code></p>}
      </div>)}</details>}
      {memory.history && <details open><summary>Verified saved history — read only</summary>
        {memory.history.experimentId ? <>
          <p>Reserved experiment <code>{memory.history.experimentId}</code> · volume <code>{memory.history.volumeId}</code> · workspace <code>{memory.history.workspaceId}</code>.</p>
          <p>Original core <code>{memory.history.originatingCore}</code>, generation {memory.history.originatingGeneration}.</p>
          <Evidence evidence={memory.history.evidence} />
        </> : <p>No reservation was present in this saved-history read. This does not prove native readiness.</p>}
        <p>Reader core <code>{memory.history.readCore}</code>, generation {memory.history.readGeneration}. Saved history cannot restore an owner or enable a control.</p>
      </details>}
    </>}
    {unavailable && <div className="button-row"><button className="button secondary" disabled>Prepare native experiment</button><button className="button secondary" disabled>Run positive control</button><button className="button secondary" disabled>Run restricted control</button><button className="button secondary" disabled>Stop experiment</button></div>}
    <p className="fine-print">No model execution, qualification, workspace adoption, or cleanup is enabled by these observations.</p>
  </section>;
}
