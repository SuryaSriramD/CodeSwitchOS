import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { ExperimentWorkspacePhase, ExperimentWorkspaceView } from "@codeswitchos/shared";
import { ExperimentWorkspaceHistory } from "./ExperimentWorkspaceHistory";
import { validateExperimentWorkspace } from "./experiment-workspace-validation";

const id = (n: number) => `00000000-0000-4000-8000-${n.toString(16).padStart(12, "0")}`;
const empty = (): ExperimentWorkspaceView => ({ state: "empty", readCoreInstance: id(6), readCoreGeneration: 1,
  reservationRevision: 0, reserved: null, journal: null, executionAvailable: false });
const reservation = (): ExperimentWorkspaceView => ({ ...empty(), state: "reservedWithoutJournal", reservationRevision: 1,
  reserved: { commandId: id(2), identity: { experimentId: id(1), volumeId: id(3), workspaceId: id(4),
    reservationDigest: "a".repeat(64), candidateTemplateDigest: "b".repeat(64), fixtureManifestDigest: "c".repeat(64),
    reservedDiskMib: 256, coreInstance: id(6), coreGeneration: 1 },
    source: { commandId: "qualification-experiment-capacity-reserved-v1", eventId: id(5), eventSequence: 10, revision: 1 } } });
function history(phase: ExperimentWorkspacePhase = "preparedEvidence"): ExperimentWorkspaceView {
  const revision = { intent: 1, allocationStarted: 2, allocationObserved: 3, preparationStarted: 4, preparedEvidence: 5,
    reconciliationRequired: 6, stoppedBeforeEffects: 2 }[phase];
  const stoppedBefore = phase === "stoppedBeforeEffects";
  const allocation = !stoppedBefore && revision >= 3; const preparation = revision >= 5;
  return { ...reservation(), state: "savedJournal", journal: { revision, phase,
    allocationMayHaveStarted: !stoppedBefore && revision >= 2, preparationMayHaveStarted: revision >= 4,
    allocationDigest: allocation ? "d".repeat(64) : null, preparationDigest: preparation ? "e".repeat(64) : null,
    preparationFixtureManifestDigest: preparation ? "c".repeat(64) : null, stopRequested: stoppedBefore || phase === "reconciliationRequired",
    source: { commandId: `experiment-workspace:${id(1)}:${revision}`, eventId: id(10 + revision), eventSequence: 10 + revision, revision } } };
}
const api = () => ({ transport: "native" as const, getExperimentWorkspace: vi.fn().mockResolvedValue(empty()) });
const refresh = () => userEvent.click(screen.getByRole("button", { name: "Refresh workspace history" }));
function deferred<T>() { let resolve!: (v: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }

describe("experiment workspace history panel", () => {
  it("reads only on explicit refresh and offers no effect commands", async () => {
    const native = api(); const start = vi.fn(); const stop = vi.fn(); const inspected = { ...native, startManagedRuntimeProbe: start, stopManagedRuntimeProbe: stop };
    render(<ExperimentWorkspaceHistory api={inspected} browser={false} />);
    expect(native.getExperimentWorkspace).not.toHaveBeenCalled(); expect(screen.queryByText("No saved reservation or workspace journal")).not.toBeInTheDocument();
    await refresh(); expect(native.getExperimentWorkspace).toHaveBeenCalledExactlyOnceWith();
    expect(screen.getByText("No saved reservation or workspace journal")).toBeInTheDocument();
    expect(screen.getAllByRole("button")).toHaveLength(1); expect(start).not.toHaveBeenCalled(); expect(stop).not.toHaveBeenCalled();
  });
  it("distinguishes no journal from owner, effect, or safe reuse claims", async () => {
    const native = api(); native.getExperimentWorkspace.mockResolvedValue(reservation());
    render(<ExperimentWorkspaceHistory api={native} browser={false} />); await refresh();
    expect(screen.getByText("Reservation saved; no workspace journal")).toBeInTheDocument();
    expect(screen.getByText(/A missing journal does not establish whether an owner exists/)).toBeInTheDocument();
    expect(screen.getByText(/not a measurement of allocated disk space/)).toBeInTheDocument();
    expect(screen.getByText(/Execution and qualification remain unavailable/)).toBeInTheDocument();
  });
  it("shows bounded original IDs, saved digests, and separate reader provenance after restart", async () => {
    const native = api(); const view = history("reconciliationRequired"); view.readCoreInstance = id(99); view.readCoreGeneration = 2;
    native.getExperimentWorkspace.mockResolvedValue(view); render(<ExperimentWorkspaceHistory api={native} browser={false} />); await refresh();
    expect(screen.getByText("Reconciliation required")).toBeInTheDocument(); expect(screen.getByText(/Journal revision 6. Stop recorded/)).toBeInTheDocument();
    for (const n of [1, 2, 3, 4, 6, 99]) expect(screen.getByText(id(n))).toBeInTheDocument();
    expect(screen.getByText("e".repeat(64))).toBeInTheDocument(); expect(screen.getByText(/do not prove that native work has finished/)).toBeInTheDocument();
  });
  it.each(["error", "empty", "regressed", "changed identity", "same revision conflict"])("preserves verified history after %s", async kind => {
    const native = api(); native.getExperimentWorkspace.mockResolvedValueOnce(history());
    if (kind === "error") native.getExperimentWorkspace.mockRejectedValueOnce("/private/secret credential");
    else {
      const incoming = kind === "empty" ? empty() : kind === "regressed" ? history("intent") : history();
      if (kind === "changed identity") incoming.reserved!.identity.experimentId = id(99);
      if (kind === "same revision conflict") incoming.journal!.allocationDigest = "f".repeat(64);
      native.getExperimentWorkspace.mockResolvedValueOnce(incoming);
    }
    render(<ExperimentWorkspaceHistory api={native} browser={false} />); await refresh(); await refresh();
    expect(screen.getByRole("alert")).toHaveTextContent(/original IDs are retained/);
    expect(screen.getByText("Preparation evidence saved")).toBeInTheDocument(); expect(screen.getByText(id(1))).toBeInTheDocument();
    expect(screen.queryByText(/private\/secret/)).not.toBeInTheDocument(); expect(screen.queryByText("No saved reservation or workspace journal")).not.toBeInTheDocument();
  });
  it("retains one latest journal snapshot through repeated reads and navigation", async () => {
    const native = api(); native.getExperimentWorkspace.mockResolvedValueOnce(history("intent")).mockResolvedValue(history());
    const first = render(<ExperimentWorkspaceHistory api={native} browser={false} />); await refresh(); await refresh(); await refresh();
    expect(screen.queryByText(`experiment-workspace:${id(1)}:1`)).not.toBeInTheDocument();
    expect(screen.getAllByText(`experiment-workspace:${id(1)}:5`)).toHaveLength(1); first.unmount();
    const reads = native.getExperimentWorkspace.mock.calls.length; render(<ExperimentWorkspaceHistory api={native} browser={false} />);
    expect(native.getExperimentWorkspace).toHaveBeenCalledTimes(reads); expect(screen.getByText("Preparation evidence saved")).toBeInTheDocument();
    native.getExperimentWorkspace.mockResolvedValue(empty()); await refresh(); expect(screen.getByRole("alert")).toBeInTheDocument();
    expect(screen.getByText("Preparation evidence saved")).toBeInTheDocument();
  });
  it("ignores a late reply for the old API and keeps the new read pending", async () => {
    const old = api(); const oldReply = deferred<ExperimentWorkspaceView>(); old.getExperimentWorkspace.mockReturnValue(oldReply.promise);
    const current = api(); const currentReply = deferred<ExperimentWorkspaceView>(); current.getExperimentWorkspace.mockReturnValue(currentReply.promise);
    const page = render(<ExperimentWorkspaceHistory api={old} browser={false} />); await refresh();
    page.rerender(<ExperimentWorkspaceHistory api={current} browser={false} />); await refresh();
    await act(async () => oldReply.resolve(history())); expect(screen.queryByText(id(1))).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Reading workspace history…" })).toBeDisabled();
    await act(async () => currentReply.resolve(empty())); expect(screen.getByText("No saved reservation or workspace journal")).toBeInTheDocument();
  });
  it("does not retain a late unmounted reply or automatically reread after remount", async () => {
    const native = api(); const reply = deferred<ExperimentWorkspaceView>(); native.getExperimentWorkspace.mockReturnValue(reply.promise);
    const page = render(<ExperimentWorkspaceHistory api={native} browser={false} />); await refresh(); page.unmount();
    await act(async () => reply.resolve(history())); render(<ExperimentWorkspaceHistory api={native} browser={false} />);
    expect(native.getExperimentWorkspace).toHaveBeenCalledTimes(1); expect(screen.queryByText(id(1))).not.toBeInTheDocument();
  });
  it("rejects initial malformed empty history without suggesting the slot is empty", async () => {
    const native = api(); native.getExperimentWorkspace.mockResolvedValue({ ...empty(), reservationRevision: 1 });
    render(<ExperimentWorkspaceHistory api={native} browser={false} />); await refresh();
    expect(screen.getByRole("alert")).toBeInTheDocument(); expect(screen.queryByText("No saved reservation or workspace journal")).not.toBeInTheDocument();
  });
  it("discards an in-flight read on browser mode change", async () => {
    const native = api(); const reply = deferred<ExperimentWorkspaceView>(); native.getExperimentWorkspace.mockReturnValue(reply.promise);
    const page = render(<ExperimentWorkspaceHistory api={native} browser={false} />); await refresh();
    page.rerender(<ExperimentWorkspaceHistory api={native} browser />); await act(async () => reply.resolve(history()));
    expect(screen.queryByText(id(1))).not.toBeInTheDocument(); expect(screen.getByRole("button", { name: "Refresh workspace history" })).toBeDisabled();
  });
  it.each([true, false])("prevents browser calls through mode or transport (%s)", async browser => {
    const native = api(); const browserApi = { ...native, transport: browser ? "native" as const : "browser-preview" as const };
    render(<ExperimentWorkspaceHistory api={browserApi} browser={browser} />);
    expect(screen.getByRole("button", { name: "Refresh workspace history" })).toBeDisabled(); expect(native.getExperimentWorkspace).not.toHaveBeenCalled();
  });
});

describe("bounded workspace history validation", () => {
  it.each<ExperimentWorkspacePhase>(["intent", "allocationStarted", "allocationObserved", "preparationStarted", "preparedEvidence", "reconciliationRequired", "stoppedBeforeEffects"])("accepts saved %s without enabling execution", phase => {
    expect(validateExperimentWorkspace(history(phase), null)).toEqual(history(phase));
  });
  it.each(["revision bound", "phase", "state pairing", "nil ID", "duplicate IDs", "policy", "huge digest", "reservation source", "journal source", "source revision", "source sequence", "duplicate event", "fixture mismatch", "missing allocation", "missing preparation", "false progress", "premature preparation", "impossible revision", "false stop", "execution", "unsafe integer", "future original core"])("rejects %s", kind => {
    const value = history(); const j = value.journal!; const r = value.reserved!;
    switch (kind) {
      case "revision bound": j.revision = 9; break;
      case "phase": Object.assign(j, { phase: "executing" }); break;
      case "state pairing": value.state = "reservedWithoutJournal"; break;
      case "nil ID": r.identity.volumeId = "00000000-0000-0000-0000-000000000000"; break;
      case "duplicate IDs": r.identity.workspaceId = r.commandId; break;
      case "policy": Object.assign(r.identity, { reservedDiskMib: 257 }); break;
      case "huge digest": r.identity.reservationDigest = "x".repeat(100_000); break;
      case "reservation source": r.source.commandId = r.commandId; break;
      case "journal source": j.source.commandId = `experiment-workspace:${id(99)}:5`; break;
      case "source revision": j.source.revision = 4; break;
      case "source sequence": j.source.eventSequence = r.source.eventSequence; break;
      case "duplicate event": j.source.eventId = r.source.eventId; break;
      case "fixture mismatch": j.preparationFixtureManifestDigest = "f".repeat(64); break;
      case "missing allocation": j.allocationDigest = null; break;
      case "missing preparation": j.preparationDigest = null; j.preparationFixtureManifestDigest = null; break;
      case "false progress": j.preparationMayHaveStarted = false; break;
      case "premature preparation": j.phase = "reconciliationRequired"; j.revision = 3; j.stopRequested = true; j.source.revision = 3; j.source.commandId = `experiment-workspace:${id(1)}:3`; break;
      case "impossible revision": j.phase = "intent"; break;
      case "false stop": j.stopRequested = true; break;
      case "execution": Object.assign(value, { executionAvailable: true }); break;
      case "unsafe integer": value.readCoreGeneration = Number.MAX_SAFE_INTEGER + 1; break;
      case "future original core": r.identity.coreGeneration = 2; break;
    }
    expect(() => validateExperimentWorkspace(value, null)).toThrow();
  });
  it("accepts skipped progress and later Stop while preserving successful observations", () => {
    const first = validateExperimentWorkspace(history("intent"), null);
    const prepared = validateExperimentWorkspace(history(), first);
    const stopped = validateExperimentWorkspace(history("reconciliationRequired"), prepared);
    expect(stopped.journal!.preparationDigest).toEqual(prepared.journal!.preparationDigest);
    const restart = { ...stopped, readCoreInstance: id(99), readCoreGeneration: 2 };
    expect(validateExperimentWorkspace(restart, stopped).reserved!.identity.coreInstance).toBe(id(6));
  });
  it("rejects changed original digests, cleared Stop, or advancing a stopped journal", () => {
    const previous = history(); const next = history("reconciliationRequired"); next.journal!.allocationDigest = "f".repeat(64);
    expect(() => validateExperimentWorkspace(next, previous)).toThrow();
    const stopped = history("reconciliationRequired"); const cleared = structuredClone(stopped); cleared.journal!.stopRequested = false;
    expect(() => validateExperimentWorkspace(cleared, stopped)).toThrow();
    expect(() => validateExperimentWorkspace(history(), history("stoppedBeforeEffects"))).toThrow();
  });
  it("rejects old reader generations and same-generation foreign reader cores", () => {
    const latest = { ...history(), readCoreInstance: id(99), readCoreGeneration: 2 };
    expect(() => validateExperimentWorkspace(history(), latest)).toThrow();
    expect(() => validateExperimentWorkspace({ ...latest, readCoreInstance: id(98) }, latest)).toThrow();
  });
  it("does not retain arbitrary untrusted payloads, paths, or nested authority flags", () => {
    const raw = Object.assign(history(), { raw: "secret" }); Object.assign(raw.reserved!.identity, { path: "/private/path" });
    Object.assign(raw.journal!, { executionAvailable: true }); Object.assign(raw.journal!.source, { detail: "x".repeat(100_000) });
    const clean = validateExperimentWorkspace(raw, null);
    expect(clean).toEqual(history()); expect(JSON.stringify(clean)).not.toContain("secret"); expect(JSON.stringify(clean).length).toBeLessThan(2_000);
  });
});
