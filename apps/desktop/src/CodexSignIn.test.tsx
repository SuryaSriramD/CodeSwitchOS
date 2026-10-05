import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { CodexSignIn } from "./CodexSignIn";
import type { CodexLoginApi, CodexLoginFlow, CodexLoginStatus } from "./direct-chat-api";

const retainedId = "11111111-1111-4111-8111-111111111111";
const otherId = "22222222-2222-4222-8222-222222222222";
const idle: CodexLoginStatus = { id: null, flow: null, phase: "idle", message: "Ready", canOpenBrowser: false, deviceCode: null };
function status(id = retainedId, flow: CodexLoginFlow = "browser", phase: CodexLoginStatus["phase"] = "waiting"): CodexLoginStatus {
  return { id, flow, phase, message: `${flow} sign-in ${phase}.`, canOpenBrowser: phase === "waiting",
    deviceCode: phase === "waiting" && flow === "deviceCode" ? "ABCD-EFGH" : null };
}
function apiFor() {
  const api = {
    start: vi.fn<CodexLoginApi["start"]>(),
    status: vi.fn<CodexLoginApi["status"]>().mockResolvedValue(idle),
    cancel: vi.fn<CodexLoginApi["cancel"]>(),
    openBrowser: vi.fn<CodexLoginApi["openBrowser"]>().mockResolvedValue(undefined),
  };
  api.start.mockImplementation(async request => {
    const value = status(request.commandId, request.flow);
    api.status.mockResolvedValue(value); return value;
  });
  api.cancel.mockImplementation(async request => {
    const value = status(request.id, api.start.mock.calls.at(-1)?.[0].flow ?? "browser", "cancelled");
    api.status.mockResolvedValue(value); return value;
  });
  return api;
}
function deferred<T>() {
  let resolve!: (value: T) => void; let reject!: (cause: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
async function choose(flow: "Browser" | "Device code" = "Browser") {
  await userEvent.click(await screen.findByRole("radio", { name: flow }));
}
const check = () => screen.getByRole("button", { name: "Check sign-in status" });
afterEach(() => vi.useRealTimers());

describe("official Codex sign-in", () => {
  it("reads status only, requires an explicit method, and admits a double-clicked start once", async () => {
    const api = apiFor(); const pending = deferred<CodexLoginStatus>(); api.start.mockReturnValue(pending.promise);
    render(<CodexSignIn api={api} active onConnectionChanged={vi.fn()} />);
    const start = await screen.findByRole("button", { name: "Start Codex sign-in" });
    expect(start).toBeDisabled(); expect(api.start).not.toHaveBeenCalled();
    expect(screen.getByRole("radio", { name: "Browser" })).not.toBeChecked();
    expect(screen.getByRole("radio", { name: "Device code" })).not.toBeChecked();
    await choose(); await userEvent.dblClick(start);
    expect(api.start).toHaveBeenCalledExactlyOnceWith({ commandId: expect.any(String), flow: "browser" });
    expect(screen.getByRole("button", { name: "Cancel sign-in" })).toBeEnabled();
    await act(async () => pending.resolve(status(api.start.mock.calls[0][0].commandId)));
    expect(screen.getByRole("button", { name: "Open browser" })).toBeEnabled();
    expect(api.openBrowser).not.toHaveBeenCalled();
  });

  it("shows a provider-issued device code only while waiting and opens the native URL by exact id", async () => {
    const api = apiFor(); const callback = vi.fn();
    render(<CodexSignIn api={api} active onConnectionChanged={callback} />);
    await choose("Device code"); await userEvent.click(screen.getByRole("button", { name: "Start Codex sign-in" }));
    expect(await screen.findByLabelText("Device sign-in code")).toHaveTextContent("ABCD-EFGH");
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
    expect(screen.queryByRole("link")).not.toBeInTheDocument();
    const id = api.start.mock.calls[0][0].commandId;
    await userEvent.click(screen.getByRole("button", { name: "Open browser" }));
    expect(api.openBrowser).toHaveBeenCalledExactlyOnceWith({ id });
    await userEvent.click(screen.getByRole("button", { name: "Cancel sign-in" }));
    expect(api.cancel).toHaveBeenCalledExactlyOnceWith({ id });
    expect(screen.queryByLabelText("Device sign-in code")).not.toBeInTheDocument();
    await waitFor(() => expect(callback).toHaveBeenCalledOnce());
    expect(await screen.findByRole("button", { name: "Start a new sign-in" })).toBeEnabled();
  });

  it("reopens a retained attempt without starting again and states cancellation accurately", async () => {
    const api = apiFor(); api.status.mockResolvedValue(status());
    render(<CodexSignIn api={api} active onConnectionChanged={vi.fn()} />);
    const cancel = await screen.findByRole("button", { name: "Cancel sign-in" });
    expect(screen.getByText("Cancelling this sign-in does not sign out an existing Codex account.")).toBeInTheDocument();
    await userEvent.click(cancel);
    expect(api.cancel).toHaveBeenCalledExactlyOnceWith({ id: retainedId });
    expect(api.start).not.toHaveBeenCalled();
  });

  it("reconciles a lost start reply using the exact original id and never resubmits start", async () => {
    const api = apiFor(); api.start.mockRejectedValueOnce(new Error("lost reply"));
    api.status.mockImplementation(async () => api.start.mock.calls.length ? status(api.start.mock.calls[0][0].commandId) : idle);
    render(<CodexSignIn api={api} active onConnectionChanged={vi.fn()} />);
    await choose(); await userEvent.click(screen.getByRole("button", { name: "Start Codex sign-in" }));
    await screen.findByRole("button", { name: "Open browser" });
    expect(api.status).toHaveBeenCalledTimes(2); expect(api.start).toHaveBeenCalledOnce();
    expect(screen.queryByRole("button", { name: "Start a new sign-in" })).not.toBeInTheDocument();
  });

  it.each(["idle", "foreign", "wrong-flow"])("does not treat %s status as settlement of an ambiguous original start, including remount", async reply => {
    const api = apiFor(); api.start.mockRejectedValueOnce(new Error("lost reply"));
    api.status.mockImplementation(async () => {
      const started = api.start.mock.calls[0]?.[0];
      if (!started || reply === "idle") return idle;
      return status(reply === "foreign" ? otherId : started.commandId, reply === "wrong-flow" ? "deviceCode" : "browser");
    });
    const callback = vi.fn(); const view = render(<CodexSignIn api={api} active onConnectionChanged={callback} />);
    await choose(); await userEvent.click(screen.getByRole("button", { name: "Start Codex sign-in" }));
    await screen.findByText(/did not confirm the original attempt/);
    expect(screen.queryByRole("button", { name: /Start.*sign-in/ })).not.toBeInTheDocument();
    view.unmount(); render(<CodexSignIn api={api} active onConnectionChanged={callback} />);
    await screen.findByText(/did not confirm the original attempt/);
    await userEvent.click(check());
    expect(api.start).toHaveBeenCalledOnce();
    expect(api.openBrowser).not.toHaveBeenCalled();
    expect(screen.queryByLabelText("Device sign-in code")).not.toBeInTheDocument();
  });

  it("keeps Cancel responsive during a pending poll and discards the poll's stale completion", async () => {
    vi.useFakeTimers(); const api = apiFor(); const pending = deferred<CodexLoginStatus>(); const callback = vi.fn();
    api.status.mockResolvedValueOnce(status()).mockReturnValue(pending.promise);
    render(<CodexSignIn api={api} active onConnectionChanged={callback} />);
    await act(async () => {});
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
    expect(api.status).toHaveBeenCalledTimes(2);
    expect(check()).toBeDisabled();
    const cancel = screen.getByRole("button", { name: "Cancel sign-in" }); expect(cancel).toBeEnabled();
    await act(async () => fireEvent.click(cancel));
    expect(screen.getByText("browser sign-in cancelled.")).toBeInTheDocument();
    expect(callback).toHaveBeenCalledOnce();
    await act(async () => pending.resolve(status(retainedId, "browser", "completed")));
    expect(screen.getByText("browser sign-in cancelled.")).toBeInTheDocument();
    expect(callback).toHaveBeenCalledOnce();
  });

  it("cancels the claimed original while start is pending and ignores its late waiting reply", async () => {
    const api = apiFor(); const pending = deferred<CodexLoginStatus>(); api.start.mockReturnValueOnce(pending.promise);
    render(<CodexSignIn api={api} active onConnectionChanged={vi.fn()} />);
    await choose(); await userEvent.click(screen.getByRole("button", { name: "Start Codex sign-in" }));
    const id = api.start.mock.calls[0][0].commandId;
    await userEvent.click(screen.getByRole("button", { name: "Cancel sign-in" }));
    expect(api.cancel).toHaveBeenCalledExactlyOnceWith({ id });
    await act(async () => pending.resolve(status(id)));
    expect(screen.getByText("browser sign-in cancelled.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Open browser" })).not.toBeInTheDocument();
  });

  it("recovers waiting through status while start remains pending and ignores the retired start reply", async () => {
    vi.useFakeTimers(); const api = apiFor(); const pending = deferred<CodexLoginStatus>(); api.start.mockReturnValueOnce(pending.promise);
    render(<CodexSignIn api={api} active onConnectionChanged={vi.fn()} />); await act(async () => {});
    fireEvent.click(screen.getByRole("radio", { name: "Browser" }));
    fireEvent.click(screen.getByRole("button", { name: "Start Codex sign-in" }));
    const id = api.start.mock.calls[0][0].commandId; api.status.mockResolvedValue(status(id));
    await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
    const open = screen.getByRole("button", { name: "Open browser" }); expect(open).toBeEnabled();
    await act(async () => fireEvent.click(open));
    expect(api.openBrowser).toHaveBeenCalledExactlyOnceWith({ id });
    await act(async () => pending.resolve(status(id, "browser", "starting")));
    expect(screen.getByText("browser sign-in waiting.")).toBeInTheDocument();
    expect(api.start).toHaveBeenCalledOnce();
  });

  it("does not turn an unconfirmed cancellation into browser access or auto retry it", async () => {
    const api = apiFor(); api.status.mockResolvedValue(status()); api.cancel.mockRejectedValueOnce(new Error("lost cancel"));
    render(<CodexSignIn api={api} active onConnectionChanged={vi.fn()} />);
    await userEvent.click(await screen.findByRole("button", { name: "Cancel sign-in" }));
    await screen.findByText(/cancellation is not confirmed/);
    expect(api.cancel).toHaveBeenCalledOnce();
    await userEvent.click(check());
    await screen.findByText(/Cancellation has not been confirmed/);
    expect(screen.queryByRole("button", { name: "Open browser" })).not.toBeInTheDocument();
    expect(api.start).not.toHaveBeenCalled(); expect(api.cancel).toHaveBeenCalledOnce();
  });

  it.each(["completed", "failed", "cancelled"] as const)("refreshes the connection at most once for %s across checks, hiding and remount", async phase => {
    const api = apiFor(); api.status.mockResolvedValue(status(retainedId, "browser", phase)); const callback = vi.fn();
    const view = render(<CodexSignIn api={api} active onConnectionChanged={callback} />);
    await waitFor(() => expect(callback).toHaveBeenCalledOnce());
    await userEvent.click(check());
    view.rerender(<CodexSignIn api={api} active={false} onConnectionChanged={callback} />);
    view.rerender(<CodexSignIn api={api} active onConnectionChanged={callback} />);
    await waitFor(() => expect(check()).toBeEnabled());
    view.unmount(); render(<CodexSignIn api={api} active onConnectionChanged={callback} />);
    await waitFor(() => expect(check()).toBeEnabled());
    expect(callback).toHaveBeenCalledOnce(); expect(api.start).not.toHaveBeenCalled();
  });

  it.each(["hidden", "api", "disabled"])("ignores an old status response after a %s A→B→A view transition", async change => {
    const api = apiFor(); const pending = deferred<CodexLoginStatus>(); api.status.mockReturnValueOnce(pending.promise).mockResolvedValue(idle);
    const callback = vi.fn(); const view = render(<CodexSignIn api={api} active onConnectionChanged={callback} />);
    if (change === "hidden") view.rerender(<CodexSignIn api={api} active={false} onConnectionChanged={callback} />);
    if (change === "api") view.rerender(<CodexSignIn api={apiFor()} active onConnectionChanged={callback} />);
    if (change === "disabled") view.rerender(<CodexSignIn api={api} active disabled onConnectionChanged={callback} />);
    view.rerender(<CodexSignIn api={api} active onConnectionChanged={callback} />);
    await screen.findByRole("button", { name: "Start Codex sign-in" });
    await act(async () => pending.resolve(status(retainedId, "deviceCode", "completed")));
    expect(screen.queryByLabelText("Device sign-in code")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Start Codex sign-in" })).toBeInTheDocument();
    expect(callback).not.toHaveBeenCalled();
  });

  it("clears device display on hide and waits for a fresh read before showing it again", async () => {
    const api = apiFor(); api.status.mockResolvedValueOnce(status(retainedId, "deviceCode")); const pending = deferred<CodexLoginStatus>();
    const callback = vi.fn(); const view = render(<CodexSignIn api={api} active onConnectionChanged={callback} />);
    await screen.findByLabelText("Device sign-in code");
    view.rerender(<CodexSignIn api={api} active={false} onConnectionChanged={callback} />);
    expect(screen.queryByLabelText("Device sign-in code")).not.toBeInTheDocument();
    api.status.mockReturnValueOnce(pending.promise);
    view.rerender(<CodexSignIn api={api} active onConnectionChanged={callback} />);
    expect(screen.queryByLabelText("Device sign-in code")).not.toBeInTheDocument();
    await act(async () => pending.resolve(status(retainedId, "deviceCode", "cancelled")));
    expect(screen.queryByLabelText("Device sign-in code")).not.toBeInTheDocument();
  });

  it("ignores a late start completion after unmount and reconciles the retained id on reopen", async () => {
    const api = apiFor(); const pending = deferred<CodexLoginStatus>(); api.start.mockReturnValueOnce(pending.promise);
    const callback = vi.fn(); const view = render(<CodexSignIn api={api} active onConnectionChanged={callback} />);
    await choose(); await userEvent.click(screen.getByRole("button", { name: "Start Codex sign-in" }));
    const id = api.start.mock.calls[0][0].commandId;
    view.unmount(); await act(async () => pending.resolve(status(id, "browser", "completed")));
    expect(callback).not.toHaveBeenCalled();
    api.status.mockResolvedValue(status(id, "browser", "completed"));
    render(<CodexSignIn api={api} active onConnectionChanged={callback} />);
    await waitFor(() => expect(callback).toHaveBeenCalledOnce());
    expect(api.start).toHaveBeenCalledOnce();
  });

  it("does not poll or retry an unconfirmed phase automatically", async () => {
    vi.useFakeTimers(); const api = apiFor(); api.status.mockResolvedValue(status(retainedId, "browser", "unconfirmed"));
    render(<CodexSignIn api={api} active onConnectionChanged={vi.fn()} />); await act(async () => {});
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    expect(api.status).toHaveBeenCalledOnce(); expect(api.start).not.toHaveBeenCalled(); expect(api.cancel).not.toHaveBeenCalled();
  });

  it("keeps existing terminal proof when a later read returns an earlier or contradictory phase", async () => {
    const api = apiFor(); api.status.mockResolvedValueOnce(status(retainedId, "browser", "completed"))
      .mockResolvedValueOnce(status()).mockResolvedValueOnce(status(retainedId, "browser", "failed"));
    const callback = vi.fn(); render(<CodexSignIn api={api} active onConnectionChanged={callback} />);
    await waitFor(() => expect(callback).toHaveBeenCalledOnce());
    await userEvent.click(check()); await screen.findByText(/changed unexpectedly/);
    await userEvent.click(check());
    expect(screen.queryByText("browser sign-in failed.")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Start a new sign-in" })).not.toBeInTheDocument();
    expect(api.start).not.toHaveBeenCalled();
  });

  it("requires status recovery after an initial read failure and never shows raw transport error text", async () => {
    const api = apiFor(); api.status.mockRejectedValueOnce(new Error("private provider response"));
    render(<CodexSignIn api={api} active onConnectionChanged={vi.fn()} />);
    await screen.findByText(/Could not check Codex sign-in/);
    expect(screen.queryByText(/private provider/)).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Start Codex sign-in" })).not.toBeInTheDocument();
    await userEvent.click(check()); await screen.findByRole("button", { name: "Start Codex sign-in" });
    expect(api.start).not.toHaveBeenCalled();
  });

  it("revokes a previously checked idle state after a malformed status response", async () => {
    const api = apiFor(); render(<CodexSignIn api={api} active onConnectionChanged={vi.fn()} />);
    await choose(); expect(screen.getByRole("button", { name: "Start Codex sign-in" })).toBeEnabled();
    api.status.mockResolvedValueOnce({ ...idle, deviceCode: "UNEXPECTED" });
    await userEvent.click(check()); await screen.findByText(/did not confirm the original attempt/);
    expect(screen.getByRole("button", { name: "Start Codex sign-in" })).toBeDisabled();
    expect(screen.queryByText("UNEXPECTED")).not.toBeInTheDocument();
    expect(api.start).not.toHaveBeenCalled();
    await userEvent.click(check()); expect(screen.getByRole("button", { name: "Start Codex sign-in" })).toBeEnabled();
  });

  it("rejects misplaced device secrets and does no work while hidden or disabled", async () => {
    const api = apiFor(); const callback = vi.fn();
    const view = render(<CodexSignIn api={api} active={false} onConnectionChanged={callback} />);
    expect(api.status).not.toHaveBeenCalled(); expect(api.start).not.toHaveBeenCalled();
    view.rerender(<CodexSignIn api={api} active disabled onConnectionChanged={callback} />);
    expect(await screen.findByRole("radio", { name: "Browser" })).toBeDisabled();
    api.status.mockResolvedValueOnce({ ...status(retainedId, "deviceCode", "completed"), deviceCode: "NEVER-SHOW" });
    await userEvent.click(check());
    expect(screen.queryByText("NEVER-SHOW")).not.toBeInTheDocument();
    expect(callback).not.toHaveBeenCalled(); expect(api.start).not.toHaveBeenCalled();
  });
});
