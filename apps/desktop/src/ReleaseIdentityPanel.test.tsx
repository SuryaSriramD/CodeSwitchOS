import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ReleaseIdentityPanel } from "./ReleaseIdentityPanel";
import type { ReleaseDownloadApi } from "./release-download-api";
import type { ReleaseIdentityApi, ReleaseIdentityStatus } from "./release-identity-api";

const id = "10000000-0000-4000-8000-000000000001";
function status(stage: ReleaseIdentityStatus["stage"] = "not_started"): ReleaseIdentityStatus {
  return { requestId: id, stage, originalThreadJoined: ["publisher_unprovisioned", "verified_awaiting_rollout"].includes(stage), version: stage === "verified_awaiting_rollout" ? "1.2.3" : null };
}
function api(): ReleaseIdentityApi { return {
  status: vi.fn().mockResolvedValue(status()), begin: vi.fn().mockResolvedValue(status("verifying")),
  stop: vi.fn().mockResolvedValue(status("stopped_recovery_required")),
}; }
// Identity tests keep the separate download reader explicit and unavailable.
const downloadApi: ReleaseDownloadApi = {
  status: async () => ({ requestId: "30000000-0000-4000-8000-000000000003", stage: "not_started", originalThreadJoined: false, acknowledgedBytes: null }),
  plan: async requestId => ({ requestId, eligible: false, version: null }),
  begin: async () => { throw new Error("unused"); },
  stop: async () => { throw new Error("unused"); },
  recover: async () => { throw new Error("unused"); },
};
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(complete => { resolve = complete; });
  return { promise, resolve };
}
async function ready() { await waitFor(() => expect(screen.getByRole("button", { name: "Verify app" })).toBeEnabled()); }

describe("ReleaseIdentityPanel", () => {
  it("mounts with a status read and starts only on an explicit one-time click", async () => {
    const a = api(); render(<ReleaseIdentityPanel api={a} downloadApi={downloadApi} />);
    await ready(); expect(a.status).toHaveBeenCalledTimes(1); expect(a.begin).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Verify app" }));
    fireEvent.click(screen.getByRole("button", { name: "Verify app" }));
    await screen.findByText("Verifying this app. Refresh its status to see the result.");
    expect(a.begin).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "Verify app" })).toBeDisabled();
    expect(screen.queryByRole("button", { name: /^(Install|Download update files)$/i })).toBeNull();
  });
  it("keeps a lost begin fenced and recovers with status only", async () => {
    const a = api(); a.begin = vi.fn().mockRejectedValue(new Error("private filesystem detail"));
    render(<ReleaseIdentityPanel api={a} downloadApi={downloadApi} />); await ready();
    fireEvent.click(screen.getByRole("button", { name: "Verify app" }));
    await screen.findByRole("alert");
    expect(screen.queryByText("private filesystem detail")).toBeNull();
    expect(screen.getByRole("button", { name: "Verify app" })).toBeDisabled();
    vi.mocked(a.status).mockResolvedValue(status("publisher_unprovisioned"));
    fireEvent.click(screen.getByRole("button", { name: "Refresh verification status" }));
    await screen.findByText("App verification is not available in this build.");
    expect(a.begin).toHaveBeenCalledTimes(1);
  });
  it("does not reinterpret an absent-looking status after a lost begin as fresh", async () => {
    const a = api(); a.begin = vi.fn().mockRejectedValue(new Error("lost reply"));
    render(<ReleaseIdentityPanel api={a} downloadApi={downloadApi} />); await ready();
    fireEvent.click(screen.getByRole("button", { name: "Verify app" })); await screen.findByRole("alert");
    fireEvent.click(screen.getByRole("button", { name: "Refresh verification status" }));
    await screen.findByRole("alert");
    expect(screen.getByRole("button", { name: "Verify app" })).toBeDisabled();
    expect(a.begin).toHaveBeenCalledTimes(1);
  });
  it("cancels by the original UUID while begin is pending and ignores its late reply", async () => {
    const a = api(); const pending = deferred<ReleaseIdentityStatus>(); a.begin = vi.fn(() => pending.promise);
    render(<ReleaseIdentityPanel api={a} downloadApi={downloadApi} />); await ready();
    fireEvent.click(screen.getByRole("button", { name: "Verify app" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel verification" }));
    await screen.findByText(/Cancellation was requested/);
    expect(a.stop).toHaveBeenCalledExactlyOnceWith(id);
    await act(async () => { pending.resolve(status("verified_awaiting_rollout")); await pending.promise; });
    expect(screen.queryByText(/App version 1.2.3 was verified/)).toBeNull();
    expect(screen.getByText(/Cancellation was requested/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Verify app" })).toBeDisabled();
  });
  it.each(["verifying", "recovery_required"] as const)("retains cancellation uncertainty from %s without displaying raw errors or retrying start", async stage => {
    const a = api(); a.status = vi.fn().mockResolvedValue(status(stage));
    a.stop = vi.fn().mockRejectedValue(new Error("secret native failure"));
    render(<ReleaseIdentityPanel api={a} downloadApi={downloadApi} />);
    fireEvent.click(await screen.findByRole("button", { name: "Cancel verification" }));
    await screen.findByRole("alert");
    expect(screen.queryByText("secret native failure")).toBeNull();
    expect(screen.getByRole("button", { name: "Verify app" })).toBeDisabled();
    expect(a.begin).not.toHaveBeenCalled(); expect(a.stop).toHaveBeenCalledExactlyOnceWith(id);
  });
  it.each(["verifying", "recovery_required"] as const)("allows manual same-original cancellation after a lost Stop and fresh %s status", async stage => {
    const a = api();
    a.stop = vi.fn().mockRejectedValueOnce(new Error("lost cancellation reply"))
      .mockResolvedValueOnce(status("stopped_recovery_required"));
    render(<ReleaseIdentityPanel api={a} downloadApi={downloadApi} />); await ready();
    fireEvent.click(screen.getByRole("button", { name: "Verify app" }));
    fireEvent.click(await screen.findByRole("button", { name: "Cancel verification" }));
    await screen.findByRole("alert");
    expect(screen.queryByRole("button", { name: "Cancel verification" })).toBeNull();
    expect(a.stop).toHaveBeenCalledExactlyOnceWith(id);
    vi.mocked(a.status).mockResolvedValue(status(stage));
    fireEvent.click(screen.getByRole("button", { name: "Refresh verification status" }));
    const cancel = await screen.findByRole("button", { name: "Cancel verification" });
    expect(a.stop).toHaveBeenCalledTimes(1); // status never retries an effect
    expect(screen.getByRole("button", { name: "Verify app" })).toBeDisabled();
    fireEvent.click(cancel);
    await screen.findByText(/Cancellation was requested/);
    expect(a.stop).toHaveBeenNthCalledWith(2, id);
    expect(a.begin).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "Verify app" })).toBeDisabled();
  });
  it("refuses a status for a different original request", async () => {
    const a = api(); render(<ReleaseIdentityPanel api={a} downloadApi={downloadApi} />); await ready();
    vi.mocked(a.status).mockResolvedValue({ ...status("verified_awaiting_rollout"), requestId: "20000000-0000-4000-8000-000000000002" });
    fireEvent.click(screen.getByRole("button", { name: "Refresh verification status" }));
    await screen.findByRole("alert");
    expect(screen.queryByText(/App version/)).toBeNull(); expect(a.begin).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Verify app" })).toBeDisabled();
    vi.mocked(a.status).mockResolvedValue(status());
    fireEvent.click(screen.getByRole("button", { name: "Refresh verification status" }));
    await ready();
    expect(a.begin).not.toHaveBeenCalled();
  });
  it("an unavailable initial status creates no verification handle or start action", async () => {
    const a = api(); a.status = vi.fn().mockRejectedValue(new Error("unknown reply"));
    render(<ReleaseIdentityPanel api={a} downloadApi={downloadApi} />);
    await screen.findByRole("alert");
    expect(screen.getByRole("button", { name: "Verify app" })).toBeDisabled();
    expect(screen.queryByRole("button", { name: "Cancel verification" })).toBeNull();
    expect(a.begin).not.toHaveBeenCalled(); expect(a.stop).not.toHaveBeenCalled();
  });
  it("remounts with read-only recovery and never repeats an interrupted begin", async () => {
    const a = api(); const pending = deferred<ReleaseIdentityStatus>(); a.begin = vi.fn(() => pending.promise);
    const first = render(<ReleaseIdentityPanel api={a} downloadApi={downloadApi} />); await ready();
    fireEvent.click(screen.getByRole("button", { name: "Verify app" })); first.unmount();
    vi.mocked(a.status).mockResolvedValue(status("verifying"));
    render(<ReleaseIdentityPanel api={a} downloadApi={downloadApi} />);
    await screen.findByText("Verifying this app. Refresh its status to see the result.");
    expect(a.begin).toHaveBeenCalledTimes(1); expect(a.status).toHaveBeenCalledTimes(2);
    await act(async () => { pending.resolve(status("verified_awaiting_rollout")); await pending.promise; });
    expect(screen.queryByText(/App version/)).toBeNull();
  });
  it("displays a verified historical result without an install action", async () => {
    const a = api(); a.status = vi.fn().mockResolvedValue(status("verified_awaiting_rollout"));
    render(<ReleaseIdentityPanel api={a} downloadApi={downloadApi} />);
    await screen.findByText("App version 1.2.3 was verified. Check update availability below.");
    expect(a.begin).not.toHaveBeenCalled(); expect(a.stop).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: /^(Install|Download update files|Cancel verification)$/i })).toBeNull();
  });
  it("connects the verified app to the separately owned download without re-verification", async () => {
    const a = api(); a.status = vi.fn().mockResolvedValue(status("verified_awaiting_rollout"));
    const candidate: ReleaseDownloadApi = { ...downloadApi,
      plan: vi.fn().mockResolvedValue({ requestId: id, eligible: true, version: "1.2.4" }),
      begin: vi.fn().mockResolvedValue({ requestId: "30000000-0000-4000-8000-000000000003", stage: "downloading", originalThreadJoined: false, acknowledgedBytes: null }),
    };
    render(<ReleaseIdentityPanel api={a} downloadApi={candidate} />);
    fireEvent.click(await screen.findByRole("button", { name: "Download update files" }));
    await screen.findByText(/Downloading update files/);
    expect(candidate.plan).toHaveBeenCalledExactlyOnceWith(id);
    expect(candidate.begin).toHaveBeenCalledExactlyOnceWith("30000000-0000-4000-8000-000000000003");
    expect(a.begin).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: /^(Install|Save)/i })).toBeNull();
  });

});
