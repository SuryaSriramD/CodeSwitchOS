import { useEffect, useMemo, useRef, useState } from "react";
import type { CoordinatorApi, ExperimentSigningPreflight, ExperimentSigningReason } from "@codeswitchos/shared";

type Api = Pick<CoordinatorApi, "transport" | "inspectExperimentSigning">;
const reasons: Record<ExperimentSigningReason, string> = {
  unsupportedPlatform: "This platform does not support the required signing inspection.",
  metadataReadUnavailable: "The app's signing metadata could not be read.",
  applicationIdentifierMissing: "The app's signed application identifier is missing.",
  applicationIdentifierMalformed: "The app's signed application identifier does not match the required app identity.",
  accessGroupsMissing: "The app's signed Keychain access groups are missing.",
  accessGroupsMalformed: "The app's signed Keychain access groups have an unsupported format.",
  exactPrivateAccessGroupMissing: "The app's exact private Keychain access group is missing.",
};
const reasonNames = Object.keys(reasons) as ExperimentSigningReason[];
const fields = ["state", "reasons", "readOnly", "keychainAcceptanceObserved", "executionAvailable"];
function valid(ok: unknown): asserts ok { if (!ok) throw new Error("Signing inspection could not be verified"); }

/** Retain only the fixed, bounded presentation schema; raw entitlements never enter state. */
export function validateSigningInspection(value: unknown): ExperimentSigningPreflight {
  valid(value !== null && typeof value === "object" && !Array.isArray(value));
  const v = value as Record<string, unknown>;
  valid(Object.keys(v).length === fields.length && fields.every(field => Object.hasOwn(v, field)));
  valid(v.readOnly === true && v.keychainAcceptanceObserved === false && v.executionAvailable === false);
  valid(Array.isArray(v.reasons) && v.reasons.length <= reasonNames.length);
  valid(v.reasons.every(reason => typeof reason === "string" && reasonNames.includes(reason as ExperimentSigningReason)));
  valid(new Set(v.reasons).size === v.reasons.length);
  valid((v.state === "knownUnavailable" && v.reasons.length > 0)
    || (v.state === "metadataCompatibleUnverified" && v.reasons.length === 0));
  const incomingReasons = v.reasons;
  return { state: v.state, reasons: reasonNames.filter(reason => incomingReasons.includes(reason)),
    readOnly: true, keychainAcceptanceObserved: false, executionAvailable: false };
}

type Saved = { view: ExperimentSigningPreflight; inspectedAt: string };
const savedByApi = new WeakMap<Api, Saved>();

export function SigningSetup({ api, browser }: { api: Api; browser: boolean }) {
  const scope = useMemo(() => ({ api, browser, transport: api.transport }), [api, browser, api.transport]);
  const current = useRef(scope); current.current = scope;
  const serial = useRef(0); const mounted = useRef(false); const inFlight = useRef(false);
  const [state, setState] = useState<{ scope: typeof scope; saved: Saved | null; loading: boolean; failed: boolean } | null>(null);
  useEffect(() => {
    mounted.current = true; serial.current += 1; inFlight.current = false;
    setState({ scope, saved: savedByApi.get(api) ?? null, loading: false, failed: false });
    return () => { mounted.current = false; serial.current += 1; inFlight.current = false; };
  }, [scope, api]);
  const visible = state?.scope === scope ? state : null;
  const disabled = browser || api.transport !== "native";
  const inspect = async () => {
    if (disabled || inFlight.current) return;
    const ticket = ++serial.current; inFlight.current = true;
    const saved = savedByApi.get(api) ?? null;
    const active = () => mounted.current && current.current === scope && ticket === serial.current;
    setState({ scope, saved, loading: true, failed: false });
    try {
      const incoming = await api.inspectExperimentSigning();
      if (!active()) return;
      const next = { view: validateSigningInspection(incoming), inspectedAt: new Date().toISOString() };
      savedByApi.set(api, next);
      setState({ scope, saved: next, loading: false, failed: false });
    } catch {
      if (active()) setState({ scope, saved, loading: false, failed: true });
    } finally { if (active()) inFlight.current = false; }
  };
  return <section className="card" aria-label="Signing setup inspection">
    <h2>Signing setup</h2>
    <p>Inspect this app's signing metadata before an experiment. This read does not access Keychain items.</p>
    <button className="button secondary" disabled={disabled || visible?.loading} onClick={() => void inspect()}>
      {visible?.loading ? "Inspecting signing setup…" : "Inspect signing setup"}
    </button>
    {disabled ? <p>Signing inspection is available in the desktop app.</p> : <>
      {!visible?.saved && !visible?.loading && !visible?.failed && <p>No signing inspection has been requested.</p>}
      {visible?.failed && <p role="alert">Signing inspection could not be verified. Any last verified result is retained.</p>}
      {visible?.saved && <>
        <p>Last inspected <time dateTime={visible.saved.inspectedAt}>{new Date(visible.saved.inspectedAt).toLocaleString()}</time>.</p>
        {(visible.loading || visible.failed) && <p>Showing the last verified metadata result.</p>}
        {visible.saved.view.state === "knownUnavailable" ? <>
          <h3>Signing requirements unavailable</h3>
          <ul>{visible.saved.view.reasons.map(reason => <li key={reason}>{reasons[reason]}</li>)}</ul>
        </> : <h3>Metadata compatible; Keychain access unverified</h3>}
      </>}
    </>}
    <p className="fine-print">Keychain acceptance is unverified. Inspection grants no qualification or execution authority.</p>
  </section>;
}
