import { useEffect, useRef, useState } from "react";
import type { CoordinatorApi, QualificationExperimentReservation, QualificationExperimentView } from "@codeswitchos/shared";

type Api = Pick<CoordinatorApi, "transport" | "getQualificationExperiments">;
const uuid = (value: unknown): value is string => typeof value === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value) && value !== "00000000-0000-0000-0000-000000000000";
const hash = (value: unknown) => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
const integer = (value: unknown) => Number.isSafeInteger(value) && Number(value) >= 0;
function valid(ok: unknown): asserts ok { if (!ok) throw new Error("Invalid reservation status"); }

/** Whitelist the bounded receipt rather than retaining arbitrary native payloads. */
export function validateExperimentView(value: QualificationExperimentView, previous: QualificationExperimentView | null): QualificationExperimentView {
  valid(value && value.maxActiveOrUnresolved === 1 && value.diskPolicyCapMib === 256
    && ((value.revision === 0 && value.reserved === null) || (value.revision === 1 && value.reserved !== null)));
  let reserved: QualificationExperimentReservation | null = null;
  if (value.reserved !== null) {
    const r = value.reserved;
    valid(r && [r.experimentId, r.commandId, r.volumeId, r.workspaceId].every(uuid)
      && new Set([r.experimentId, r.commandId, r.volumeId, r.workspaceId]).size === 4
      && r.phase === "reserved" && r.reservedDiskMib === 256 && r.provider === "codex"
      && integer(r.reservedAtMs) && r.reservedAtMs > 0 && r.reservedAtMs <= 8_640_000_000_000_000
      && typeof r.runtimeVersion === "string" && r.runtimeVersion.length > 0 && r.runtimeVersion.length <= 128 && new TextEncoder().encode(r.runtimeVersion).length <= 128
      && r.runtimeVersion === r.runtimeVersion.trim() && !/[\u0000-\u001f\u007f]/.test(r.runtimeVersion)
      && hash(r.candidateTemplateDigest) && hash(r.fixtureManifestDigest)
      && r.executionAvailable === false && r.nativeEffectsStarted === false && r.capacityPhysicallyAllocated === false
      && r.source && r.source.commandId === "qualification-experiment-capacity-reserved-v1" && uuid(r.source.eventId)
      && integer(r.source.eventSequence) && r.source.eventSequence > 0 && r.source.revision === 1 && value.revision > 0);
    reserved = { experimentId: r.experimentId, commandId: r.commandId, volumeId: r.volumeId, workspaceId: r.workspaceId,
      phase: "reserved", reservedAtMs: r.reservedAtMs, reservedDiskMib: 256, provider: "codex", runtimeVersion: r.runtimeVersion,
      candidateTemplateDigest: r.candidateTemplateDigest, fixtureManifestDigest: r.fixtureManifestDigest,
      executionAvailable: false, nativeEffectsStarted: false, capacityPhysicallyAllocated: false,
      source: { commandId: r.source.commandId, eventId: r.source.eventId, eventSequence: r.source.eventSequence, revision: 1 } };
  }
  if (previous) {
    valid(value.revision >= previous.revision);
    // This read-only contract has no release/reset transition. A failed or
    // inconsistent read cannot replace immutable original IDs or empty a slot.
    if (previous.reserved) valid(JSON.stringify(reserved) === JSON.stringify(previous.reserved));
    if (value.revision === previous.revision) valid(JSON.stringify(reserved) === JSON.stringify(previous.reserved));
  }
  return { revision: value.revision, maxActiveOrUnresolved: 1, diskPolicyCapMib: 256, reserved };
}

/** Explicit metadata read only; no reservation, probe or native effects. */
export function QualificationExperiments({ api, browser }: { api: Api; browser: boolean }) {
  const owner = { api, browser };
  const current = useRef(owner); current.current = owner;
  const serial = useRef(0);
  const inFlight = useRef(false);
  const [state, setState] = useState<{ owner: typeof owner; view: QualificationExperimentView | null; readAt: string | null; loading: boolean; failed: boolean } | null>(null);
  const matches = (candidate: typeof owner) => candidate.api === current.current.api && candidate.browser === current.current.browser;
  useEffect(() => {
    serial.current += 1; inFlight.current = false; setState(null);
    return () => { serial.current += 1; inFlight.current = false; };
  }, [api, browser]);
  const visible = state && matches(state.owner) ? state : null;
  const refresh = async () => {
    if (browser || api.transport !== "native" || inFlight.current) return;
    const ticket = ++serial.current; inFlight.current = true;
    const previous = visible?.view ?? null; const readAt = visible?.readAt ?? null;
    setState({ owner, view: previous, readAt, loading: true, failed: false });
    try {
      const incoming = await api.getQualificationExperiments();
      if (ticket !== serial.current || !matches(owner)) return;
      const view = validateExperimentView(incoming, previous);
      setState({ owner, view, readAt: new Date().toISOString(), loading: false, failed: false });
    } catch {
      if (ticket === serial.current && matches(owner)) setState({ owner, view: previous, readAt, loading: false, failed: true });
    } finally { if (ticket === serial.current && matches(owner)) inFlight.current = false; }
  };
  const disabled = browser || api.transport !== "native";
  const r = visible?.view?.reserved;
  return <section className="card" aria-label="Qualification experiment status">
    <h2>Qualification experiments</h2>
    <p>One active or unresolved experiment across the app. Disk policy cap: 256 MiB.</p>
    <button className="button secondary" disabled={disabled || visible?.loading} onClick={() => void refresh()}>
      {visible?.loading ? "Reading experiment status…" : "Refresh experiment status"}
    </button>
    {disabled ? <p>Experiment status is available in the desktop app.</p> : <>
      {!visible && <p>Refresh to read the saved reservation status.</p>}
      {visible?.failed && <p role="alert">Experiment status could not be verified. Any previously shown reservation and its original IDs are retained; the slot has not been reset.</p>}
      {visible?.view && <>
        <p>Reservation metadata revision {visible.view.revision}. Last read <time dateTime={visible.readAt!}>{new Date(visible.readAt!).toLocaleString()}</time>.</p>
        {visible.loading || visible.failed ? <p>Showing the last verified reservation facts.</p> : null}
        {r ? <>
          <h3>Slot reserved / unresolved</h3>
          <p>Original reservation for Codex {r.runtimeVersion}, recorded <time dateTime={new Date(r.reservedAtMs).toISOString()}>{new Date(r.reservedAtMs).toLocaleString()}</time>.</p>
          <p>The reservation records a 256 MiB policy budget. At reservation, physical capacity was not allocated and native effects had not started. These facts do not describe later workspace progress.</p>
          <dl className="account-facts">
            <div><dt>Experiment</dt><dd><code>{r.experimentId}</code></dd></div>
            <div><dt>Original command</dt><dd><code>{r.commandId}</code></dd></div>
            <div><dt>Volume</dt><dd><code>{r.volumeId}</code></dd></div>
            <div><dt>Workspace</dt><dd><code>{r.workspaceId}</code></dd></div>
          </dl>
          <details><summary>Original reservation source</summary>
            <p>Event <code>{r.source.eventId}</code> · sequence {r.source.eventSequence} · source revision {r.source.revision}.</p>
            <p>Candidate digest: <code>{r.candidateTemplateDigest}</code></p>
            <p>Fixture digest: <code>{r.fixtureManifestDigest}</code></p>
          </details>
        </> : <h3>Reservation slot empty</h3>}
      </>}
    </>}
    <p className="fine-print">Read-only reservation facts. This panel starts no experiment and grants no qualification or execution authority.</p>
  </section>;
}
