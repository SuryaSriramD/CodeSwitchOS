import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ReleaseDownloadPanel } from "./ReleaseDownloadPanel";
import { createReleaseDownloadApi } from "./release-download-api";
const id = "10000000-0000-4000-8000-000000000001";
const verification = "20000000-0000-4000-8000-000000000002";
function wire(preparation?: "preparing" | "verified" | "recovery_required") {
  return { requestId: id, stage: "staged_awaiting_verification", originalThreadJoined: false,
    observationIsHistorical: true, activitySettled: false, installationAvailable: false,
    receipt: { requestId: id, revision: 2, intentDigest: "a".repeat(64), expectedArtifactSha256: "b".repeat(64),
      expectedArtifactBytes: 64, bytesAcknowledged: 64, observedSha256: "b".repeat(64), status: "verified",
      executionAvailable: false, observedAtMs: 1, file: { device: 1, inode: 2, bytes: 64 } },
    ...(preparation ? { preparation: { stage: preparation, originalClaimed: true, executionAvailable: false,
      receipt: preparation === "verified" ? { requestId: id, revision: 2, intentDigest: "c".repeat(64),
        status: "verified", completedChecks: 6, failure: null, observedAtMs: 2, executionAvailable: false,
        tree: { device: 1, inode: 3, entries: 8, bytes: 128, inventorySha256: "d".repeat(64) } } : null } } : {}),
  };
}
function stopped() { return { requestId: id, stage: "stop_requested", receipt: null, originalThreadJoined: false,
  observationIsHistorical: true, activitySettled: false, installationAvailable: false }; }
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(done => { resolve = done; }); return { promise, resolve }; }
function fixture() {
  const invoke = vi.fn().mockImplementation(async (command: string) => {
    if (command === "prepare_release_candidate_bundle") return wire("verified");
    if (command === "stop_release_candidate_download") return stopped();
    if (command === "recover_release_candidate_download") return wire("recovery_required");
    return wire();
  });
  return { invoke, api: createReleaseDownloadApi(invoke) };
}
const verify = () => screen.getByRole("button", { name: "Verify downloaded update" });
const count = (f: ReturnType<typeof fixture>, command: string) => f.invoke.mock.calls.filter(c => c[0] === command);
function mount(f: ReturnType<typeof fixture>) { return render(<ReleaseDownloadPanel api={f.api} verificationId={verification} />); }
describe("original downloaded bundle verification", () => {
  it("reads on mount then verifies only the explicit same-original action without installation", async () => {
    const f = fixture(); mount(f);
    await waitFor(() => expect(verify()).toBeEnabled());
    expect(count(f, "prepare_release_candidate_bundle")).toHaveLength(0);
    fireEvent.click(verify()); await screen.findByText(/passed verification/);
    expect(f.invoke).toHaveBeenCalledWith("prepare_release_candidate_bundle", { requestId: id });
    expect(count(f, "prepare_release_candidate_bundle")).toHaveLength(1);
    expect(screen.queryByRole("button", { name: "Verify downloaded update" })).toBeNull();
    expect(screen.queryByRole("button", { name: /^(Install|Relaunch|Save)/i })).toBeNull();
  });
  it("lost preparation and absent-looking refresh/remount retain one spent original", async () => {
    const f = fixture(); f.invoke.mockImplementation(async command => {
      if (command === "prepare_release_candidate_bundle") throw new Error("private staging path");
      return wire();
    });
    const view = mount(f); await waitFor(() => expect(verify()).toBeEnabled());
    fireEvent.click(verify()); await screen.findByRole("alert");
    fireEvent.click(screen.getByRole("button", { name: "Refresh download status" }));
    await screen.findByRole("alert"); view.unmount(); mount(f); await screen.findByRole("alert");
    expect(screen.queryByRole("button", { name: "Verify downloaded update" })).toBeNull();
    expect(screen.queryByText("private staging path")).toBeNull();
    expect(screen.getByRole("button", { name: "Cancel update verification" })).toBeEnabled();
    expect(count(f, "prepare_release_candidate_bundle")).toHaveLength(1);
  });
  it("Cancel passes a pending preparation and fences its late successful result", async () => {
    const f = fixture(), pending = deferred<ReturnType<typeof wire>>();
    f.invoke.mockImplementation(async command => command === "prepare_release_candidate_bundle" ? pending.promise
      : command === "stop_release_candidate_download" ? stopped() : wire());
    mount(f); await waitFor(() => expect(verify()).toBeEnabled()); fireEvent.click(verify());
    fireEvent.click(screen.getByRole("button", { name: "Cancel update verification" }));
    await screen.findByText(/cancellation was requested/);
    expect(f.invoke).toHaveBeenCalledWith("stop_release_candidate_download", { requestId: id });
    await act(async () => { pending.resolve(wire("verified")); await pending.promise; });
    expect(screen.queryByText(/passed verification/)).toBeNull();
    expect(count(f, "prepare_release_candidate_bundle")).toHaveLength(1);
  });
  it("fresh live status permits explicit same-original negative retry after lost Stop", async () => {
    const f = fixture(); let attempts = 0;
    f.invoke.mockImplementation(async command => {
      if (command === "stop_release_candidate_download") {
        if (++attempts === 1) throw new Error("lost Stop");
        return stopped();
      }
      return wire("preparing");
    });
    mount(f); fireEvent.click(await screen.findByRole("button", { name: "Cancel update verification" }));
    await screen.findByRole("alert");
    fireEvent.click(screen.getByRole("button", { name: "Refresh download status" }));
    fireEvent.click(await screen.findByRole("button", { name: "Cancel update verification" }));
    await screen.findByText(/cancellation was requested/);
    expect(count(f, "stop_release_candidate_download")).toEqual([
      ["stop_release_candidate_download", { requestId: id }], ["stop_release_candidate_download", { requestId: id }],
    ]);
    expect(count(f, "prepare_release_candidate_bundle")).toHaveLength(0);
  });
  it("retained preparation recovery uses the existing original command without transfer or re-extraction", async () => {
    const f = fixture(); f.invoke.mockResolvedValue(wire("recovery_required")); mount(f);
    fireEvent.click(await screen.findByRole("button", { name: "Check saved verification result" }));
    await waitFor(() => expect(f.invoke).toHaveBeenCalledWith("recover_release_candidate_download", { requestId: id }));
    expect(count(f, "prepare_release_candidate_bundle")).toHaveLength(0);
    expect(count(f, "begin_release_candidate_download")).toHaveLength(0);
    expect(screen.queryByRole("button", { name: "Verify downloaded update" })).toBeNull();
  });
  it("unknown or foreign preparation results cannot become another verification opportunity", async () => {
    const f = fixture(); f.invoke.mockImplementation(async command => command === "prepare_release_candidate_bundle"
      ? { ...wire("verified"), requestId: verification } : wire()); mount(f);
    await waitFor(() => expect(verify()).toBeEnabled()); fireEvent.click(verify()); await screen.findByRole("alert");
    expect(screen.queryByText(/passed verification/)).toBeNull();
    expect(screen.queryByRole("button", { name: "Verify downloaded update" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Cancel update verification" }));
    await waitFor(() => expect(f.invoke).toHaveBeenCalledWith("stop_release_candidate_download", { requestId: id }));
  });
  it("replacing the reader while preparation waits cannot display its old success", async () => {
    const f = fixture(), pending = deferred<ReturnType<typeof wire>>();
    f.invoke.mockImplementation(async command => command === "prepare_release_candidate_bundle" ? pending.promise : wire());
    const view = mount(f); await waitFor(() => expect(verify()).toBeEnabled()); fireEvent.click(verify());
    const next = fixture(); next.invoke.mockResolvedValue(wire("recovery_required"));
    view.rerender(<ReleaseDownloadPanel api={next.api} verificationId={verification} />);
    await screen.findByText(/verification needs attention/);
    await act(async () => { pending.resolve(wire("verified")); await pending.promise; });
    expect(screen.queryByText(/passed verification/)).toBeNull();
    expect(count(next, "prepare_release_candidate_bundle")).toHaveLength(0);
  });
});
