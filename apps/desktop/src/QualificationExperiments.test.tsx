import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { QualificationExperimentView } from "@codeswitchos/shared";
import { QualificationExperiments, validateExperimentView } from "./QualificationExperiments";

const id = (n: number) => `00000000-0000-4000-8000-${n.toString(16).padStart(12, "0")}`;
const empty = (): QualificationExperimentView => ({ revision: 0, maxActiveOrUnresolved: 1, diskPolicyCapMib: 256, reserved: null });
const reserved = (): QualificationExperimentView => ({ revision: 1, maxActiveOrUnresolved: 1, diskPolicyCapMib: 256,
  reserved: { experimentId: id(1), commandId: id(2), volumeId: id(3), workspaceId: id(4), phase: "reserved", reservedAtMs: 1_789_560_000_000,
    reservedDiskMib: 256, provider: "codex", runtimeVersion: "0.153.4", candidateTemplateDigest: "a".repeat(64), fixtureManifestDigest: "b".repeat(64),
    executionAvailable: false, nativeEffectsStarted: false, capacityPhysicallyAllocated: false,
    source: { commandId: "qualification-experiment-capacity-reserved-v1", eventId: id(5), eventSequence: 24, revision: 1 } } });
const api = () => ({ transport: "native" as const, getQualificationExperiments: vi.fn().mockResolvedValue(empty()) });
const refresh = () => userEvent.click(screen.getByRole("button", { name: "Refresh experiment status" }));
function deferred<T>() { let resolve!: (v: T) => void; let reject!: (v: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }

describe("qualification experiment reservation status", () => {
  it("reads only on explicit refresh and describes an empty policy slot without reserving it", async () => {
    const native = api(); const reserve = vi.fn(); const probe = vi.fn(); const inspected = { ...native, reserveQualificationExperiment: reserve, startManagedRuntimeProbe: probe };
    render(<QualificationExperiments api={inspected} browser={false} />);
    expect(native.getQualificationExperiments).not.toHaveBeenCalled(); expect(screen.queryByText("Reservation slot empty")).not.toBeInTheDocument();
    await refresh(); expect(native.getQualificationExperiments).toHaveBeenCalledExactlyOnceWith();
    expect(screen.getByText("Reservation slot empty")).toBeInTheDocument(); expect(screen.getByText(/Disk policy cap: 256 MiB/)).toBeInTheDocument();
    expect(reserve).not.toHaveBeenCalled(); expect(probe).not.toHaveBeenCalled(); expect(screen.getAllByRole("button")).toHaveLength(1);
  });
  it("shows original reserved identities and distinguishes historical reservation from physical progress", async () => {
    const native = api(); native.getQualificationExperiments.mockResolvedValue(reserved()); render(<QualificationExperiments api={native} browser={false} />); await refresh();
    expect(screen.getByText("Slot reserved / unresolved")).toBeInTheDocument();
    for (const n of [1, 2, 3, 4]) expect(screen.getByText(id(n))).toBeInTheDocument();
    expect(screen.getByText(/At reservation, physical capacity was not allocated and native effects had not started/)).toBeInTheDocument();
    expect(screen.getByText(/do not describe later workspace progress/)).toBeInTheDocument();
  });
  it("retains original reservation facts and IDs on read errors without showing raw errors", async () => {
    const native = api(); native.getQualificationExperiments.mockResolvedValueOnce(reserved()).mockRejectedValueOnce("/private/secret/config token");
    render(<QualificationExperiments api={native} browser={false} />); await refresh(); await refresh();
    expect(screen.getByRole("alert")).toHaveTextContent(/slot has not been reset/); expect(screen.getByText(id(1))).toBeInTheDocument();
    expect(screen.queryByText(/private\/secret/)).not.toBeInTheDocument(); expect(screen.queryByText("Reservation slot empty")).not.toBeInTheDocument();
  });
  it.each(["empty", "changed identity", "changed reservation", "regressed revision"])("never resets known reservation from %s response", async kind => {
    const native = api(); const changed = reserved();
    if (kind === "empty") { changed.revision = 2; changed.reserved = null; }
    else if (kind === "changed identity") { changed.revision = 2; changed.reserved!.experimentId = id(99); }
    else if (kind === "changed reservation") { changed.revision = 2; changed.reserved!.runtimeVersion = "changed"; }
    else changed.revision = 0;
    native.getQualificationExperiments.mockResolvedValueOnce(reserved()).mockResolvedValueOnce(changed);
    render(<QualificationExperiments api={native} browser={false} />); await refresh(); await refresh();
    expect(screen.getByRole("alert")).toBeInTheDocument(); expect(screen.getByText(id(1))).toBeInTheDocument(); expect(screen.queryByText(id(99))).not.toBeInTheDocument();
  });
  it.each([1, 2])("rejects an initial malformed empty slot at revision %s", async revision => {
    const native = api(); native.getQualificationExperiments.mockResolvedValueOnce({ ...empty(), revision });
    render(<QualificationExperiments api={native} browser={false} />); await refresh();
    expect(screen.getByRole("alert")).toBeInTheDocument(); expect(screen.queryByText("Reservation slot empty")).not.toBeInTheDocument();
    expect(screen.queryByText("Slot reserved / unresolved")).not.toBeInTheDocument();
  });
  it("rejects an initial reservation above immutable ledger revision one", async () => {
    const native = api(); native.getQualificationExperiments.mockResolvedValueOnce({ ...reserved(), revision: 2 });
    render(<QualificationExperiments api={native} browser={false} />); await refresh();
    expect(screen.getByRole("alert")).toBeInTheDocument(); expect(screen.queryByText(id(1))).not.toBeInTheDocument();
  });
  it("discards late responses after API replacement and does not reuse the old read", async () => {
    const first = api(); const old = deferred<QualificationExperimentView>(); first.getQualificationExperiments.mockReturnValue(old.promise);
    const second = api(); const current = deferred<QualificationExperimentView>(); second.getQualificationExperiments.mockReturnValue(current.promise);
    const rendered = render(<QualificationExperiments api={first} browser={false} />); await refresh();
    rendered.rerender(<QualificationExperiments api={second} browser={false} />); await refresh();
    await act(async () => old.resolve(reserved())); expect(screen.queryByText(id(1))).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Reading experiment status…" })).toBeDisabled();
    await act(async () => current.resolve(empty())); expect(screen.getByText("Reservation slot empty")).toBeInTheDocument();
  });
  it("discards a late read after browser mode changes", async () => {
    const native = api(); const pending = deferred<QualificationExperimentView>(); native.getQualificationExperiments.mockReturnValue(pending.promise);
    const rendered = render(<QualificationExperiments api={native} browser={false} />); await refresh();
    rendered.rerender(<QualificationExperiments api={native} browser />); await act(async () => pending.resolve(reserved()));
    expect(screen.queryByText(id(1))).not.toBeInTheDocument(); expect(screen.getByRole("button", { name: "Refresh experiment status" })).toBeDisabled();
  });
  it.each([true, false])("rejects browser use through the explicit mode or transport, mode=%s", async mode => {
    const native = api(); const browserApi = { ...native, transport: mode ? "native" as const : "browser-preview" as const };
    render(<QualificationExperiments api={browserApi} browser={mode} />); expect(screen.getByRole("button", { name: "Refresh experiment status" })).toBeDisabled();
    expect(native.getQualificationExperiments).not.toHaveBeenCalled();
  });
});

describe("bounded experiment reservation validation", () => {
  it.each(["policy", "nil ID", "duplicate IDs", "digest", "runtime bytes", "source command", "source revision", "effects", "allocation", "execution", "timestamp", "revision"])("rejects invalid %s", kind => {
    const value = reserved(); const r = value.reserved!;
    if (kind === "policy") Object.assign(value, { maxActiveOrUnresolved: 2 });
    else if (kind === "nil ID") r.volumeId = "00000000-0000-0000-0000-000000000000";
    else if (kind === "duplicate IDs") r.workspaceId = r.volumeId;
    else if (kind === "digest") r.fixtureManifestDigest = "a".repeat(65);
    else if (kind === "runtime bytes") r.runtimeVersion = "界".repeat(43);
    else if (kind === "source command") Object.assign(r.source, { commandId: id(2) });
    else if (kind === "source revision") Object.assign(r.source, { revision: 2 });
    else if (kind === "effects") Object.assign(r, { nativeEffectsStarted: true });
    else if (kind === "allocation") Object.assign(r, { capacityPhysicallyAllocated: true });
    else if (kind === "execution") Object.assign(r, { executionAvailable: true });
    else if (kind === "timestamp") r.reservedAtMs = Number.MAX_SAFE_INTEGER;
    else value.revision = Number.NaN;
    expect(() => validateExperimentView(value, null)).toThrow();
  });
  it("keeps only fixed bounded fields and accepts only the same immutable reservation revision", () => {
    const raw = Object.assign(reserved(), { raw: "untrusted payload" }); Object.assign(raw.reserved!, { arbitraryPaths: ["/private"] });
    const clean = validateExperimentView(raw, null); expect(clean).not.toHaveProperty("raw"); expect(clean.reserved).not.toHaveProperty("arbitraryPaths");
    expect(validateExperimentView(clean, clean).reserved).toEqual(clean.reserved);
    expect(() => validateExperimentView({ ...clean, revision: 2 }, clean)).toThrow();
    expect(() => validateExperimentView({ ...clean, revision: 0 }, null)).toThrow();
  });
});
