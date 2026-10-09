import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ReleaseDownloadPanel } from "./ReleaseDownloadPanel";
import type { ReleaseDownloadApi, ReleaseDownloadStatus } from "./release-download-api";
const id = "10000000-0000-4000-8000-000000000001";
const verification = "20000000-0000-4000-8000-000000000002";
function status(stage: ReleaseDownloadStatus["stage"] = "not_started"): ReleaseDownloadStatus {
  return { requestId: id, stage, originalThreadJoined: false, acknowledgedBytes: null };
}
function api(): ReleaseDownloadApi { return {
  status: vi.fn().mockResolvedValue(status()), plan: vi.fn().mockResolvedValue({ requestId: verification, eligible: true, version: "1.2.3" }),
  begin: vi.fn().mockResolvedValue(status("downloading")), stop: vi.fn().mockResolvedValue(status("stop_requested")),
  recover: vi.fn().mockResolvedValue(status("recovery_required")),
}; }
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(complete => { resolve = complete; });
  return { promise, resolve };
}
async function ready() { await waitFor(() => expect(screen.getByRole("button", { name: "Download update files" })).toBeEnabled()); }
describe("ReleaseDownloadPanel", () => {
  it("mounts with reads only and explicitly starts one original with no install action", async () => {
    const a = api(); render(<ReleaseDownloadPanel verificationId={verification} api={a} />); await ready();
    expect(a.status).toHaveBeenCalledTimes(1); expect(a.plan).toHaveBeenCalledExactlyOnceWith(verification);
    expect(a.begin).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Download update files" }));
    await screen.findByText(/Downloading update files/);
    expect(a.begin).toHaveBeenCalledExactlyOnceWith(id);
    expect(screen.queryByRole("button", { name: "Download update files" })).toBeNull();
    expect(screen.queryByRole("button", { name: /^(Install|Save)/i })).toBeNull();
  });
  it("missing verification or unavailable eligibility cannot expose a fresh download", async () => {
    const a = api(); render(<ReleaseDownloadPanel verificationId={null} api={a} />);
    await screen.findByText(/not available for this app/);
    expect(a.plan).not.toHaveBeenCalled(); expect(a.begin).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Download update files" })).toBeNull();
  });
  it("keeps lost begin and absent-looking refresh fenced without another transfer", async () => {
    const a = api(); a.begin = vi.fn().mockRejectedValue(new Error("private path"));
    render(<ReleaseDownloadPanel verificationId={verification} api={a} />); await ready();
    fireEvent.click(screen.getByRole("button", { name: "Download update files" })); await screen.findByRole("alert");
    fireEvent.click(screen.getByRole("button", { name: "Refresh download status" })); await screen.findByRole("alert");
    expect(screen.queryByText("private path")).toBeNull();
    expect(screen.queryByRole("button", { name: "Download update files" })).toBeNull();
    expect(a.begin).toHaveBeenCalledExactlyOnceWith(id);
    expect(a.recover).not.toHaveBeenCalled();
  });
  it("Stop is available while begin is pending and fences its late successful reply", async () => {
    const a = api(); const pending = deferred<ReleaseDownloadStatus>(); a.begin = vi.fn(() => pending.promise);
    render(<ReleaseDownloadPanel verificationId={verification} api={a} />); await ready();
    fireEvent.click(screen.getByRole("button", { name: "Download update files" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel download" }));
    await screen.findByText(/cancellation was requested/);
    expect(a.stop).toHaveBeenCalledExactlyOnceWith(id);
    await act(async () => { pending.resolve({ ...status("staged_awaiting_verification"), acknowledgedBytes: 64 }); await pending.promise; });
    expect(screen.queryByText(/files were downloaded/)).toBeNull();
    expect(a.begin).toHaveBeenCalledTimes(1);
  });
  it("a fresh status allows manual same-original Stop retry after lost delivery", async () => {
    const a = api(); a.stop = vi.fn().mockRejectedValueOnce(new Error("lost reply")).mockResolvedValueOnce(status("stop_requested"));
    render(<ReleaseDownloadPanel verificationId={verification} api={a} />); await ready();
    fireEvent.click(screen.getByRole("button", { name: "Download update files" }));
    await screen.findByText(/Downloading update files/);
    fireEvent.click(screen.getByRole("button", { name: "Cancel download" })); await screen.findByRole("alert");
    expect(screen.queryByRole("button", { name: "Cancel download" })).toBeNull();
    vi.mocked(a.status).mockResolvedValue(status("downloading"));
    fireEvent.click(screen.getByRole("button", { name: "Refresh download status" }));
    fireEvent.click(await screen.findByRole("button", { name: "Cancel download" }));
    await screen.findByText(/cancellation was requested/);
    expect(a.stop).toHaveBeenNthCalledWith(2, id); expect(a.begin).toHaveBeenCalledTimes(1);
  });
  it("remount and result recovery never resubmit a transfer", async () => {
    const a = api(); vi.mocked(a.status).mockResolvedValue(status("recovery_required"));
    const first = render(<ReleaseDownloadPanel verificationId={verification} api={a} />);
    await screen.findByText(/original download needs attention/); first.unmount();
    render(<ReleaseDownloadPanel verificationId={verification} api={a} />);
    fireEvent.click(await screen.findByRole("button", { name: "Check saved download result" }));
    await waitFor(() => expect(a.recover).toHaveBeenCalledExactlyOnceWith(id));
    expect(a.begin).not.toHaveBeenCalled(); expect(a.status).toHaveBeenCalledTimes(2); expect(a.plan).not.toHaveBeenCalled();
  });
  it("does not accept another original or stale result from a replaced reader", async () => {
    const a = api(); const pending = deferred<ReleaseDownloadStatus>(); a.status = vi.fn(() => pending.promise);
    const b = api(); vi.mocked(b.status).mockResolvedValue(status("recovery_required"));
    const view = render(<ReleaseDownloadPanel verificationId={verification} api={a} />);
    view.rerender(<ReleaseDownloadPanel verificationId={verification} api={b} />);
    await screen.findByText(/original download needs attention/);
    await act(async () => { pending.resolve(status()); await pending.promise; });
    expect(a.plan).not.toHaveBeenCalled(); expect(screen.queryByRole("button", { name: "Download update files" })).toBeNull();
    vi.mocked(b.status).mockResolvedValue({ ...status("downloading"), requestId: verification });
    fireEvent.click(screen.getByRole("button", { name: "Refresh download status" })); await screen.findByRole("alert");
    fireEvent.click(screen.getByRole("button", { name: "Cancel download" }));
    await waitFor(() => expect(b.stop).toHaveBeenCalledExactlyOnceWith(id));
    expect(b.begin).not.toHaveBeenCalled();
  });
  it("a late plan for the previous verification cannot enable a download", async () => {
    const a = api(); const pending = deferred<{ requestId: string; eligible: boolean; version: string }>(); a.plan = vi.fn(() => pending.promise);
    const view = render(<ReleaseDownloadPanel verificationId={verification} api={a} />);
    await waitFor(() => expect(a.plan).toHaveBeenCalledTimes(1));
    view.rerender(<ReleaseDownloadPanel verificationId={null} api={a} />);
    await act(async () => { pending.resolve({ requestId: verification, eligible: true, version: "1.2.3" }); await pending.promise; });
    expect(screen.queryByRole("button", { name: "Download update files" })).toBeNull();
    expect(a.begin).not.toHaveBeenCalled();
  });
});
