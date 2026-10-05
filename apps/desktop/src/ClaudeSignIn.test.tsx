import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ClaudeSignIn } from "./ClaudeSignIn";
import type { ClaudeLoginApi, ClaudeLoginStatus } from "./direct-chat-api";

const idle: ClaudeLoginStatus = { id: null, phase: "idle", message: "Ready", canOpenBrowser: false };
const waiting: ClaudeLoginStatus = { id: "login-1", phase: "waiting", message: "Continue in your browser.", canOpenBrowser: true, canSubmitCode: true };
const apiFor = () => ({
  start: vi.fn<ClaudeLoginApi["start"]>().mockResolvedValue(waiting),
  status: vi.fn<ClaudeLoginApi["status"]>().mockResolvedValue(idle),
  cancel: vi.fn<ClaudeLoginApi["cancel"]>().mockResolvedValue({ ...waiting, phase: "cancelled", message: "Sign-in cancelled.", canOpenBrowser: false }),
  openBrowser: vi.fn<ClaudeLoginApi["openBrowser"]>().mockResolvedValue(undefined),
  submitCode: vi.fn<NonNullable<ClaudeLoginApi["submitCode"]>>().mockResolvedValue({ ...waiting, canSubmitCode: false }),
});
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }

describe("Claude sign-in", () => {
  it("only reads retained status on mount and starts once from an explicit click", async () => {
    const api = apiFor(); const request = deferred<ClaudeLoginStatus>(); api.start.mockReturnValue(request.promise);
    render(<ClaudeSignIn api={api} active onCompleted={vi.fn()} />);
    const start = await screen.findByRole("button", { name: "Sign in with Claude" });
    expect(api.start).not.toHaveBeenCalled();
    await userEvent.dblClick(start);
    expect(api.start).toHaveBeenCalledExactlyOnceWith({ commandId: expect.any(String) });
    expect(start).not.toBeInTheDocument();
    await act(async () => request.resolve(waiting));
    expect(await screen.findByRole("button", { name: "Cancel sign-in" })).toBeEnabled();
  });

  it("requires an explicit click before requesting reauthentication", async () => {
    const api = apiFor();
    render(<ClaudeSignIn api={api} active reauthenticate onCompleted={vi.fn()} />);
    const start = await screen.findByRole("button", { name: "Sign in with Claude" });
    expect(api.start).not.toHaveBeenCalled();
    await userEvent.click(start);
    expect(api.start).toHaveBeenCalledExactlyOnceWith({ commandId: expect.any(String), reauthenticate: true });
  });

  it("starts a real reauthentication attempt from the completed sign-in control", async () => {
    const api = apiFor(); api.status.mockResolvedValue({ ...waiting, phase: "completed", canOpenBrowser: false });
    render(<ClaudeSignIn api={api} active onCompleted={vi.fn()} />);
    await userEvent.click(await screen.findByRole("button", { name: "Sign in again" }));
    expect(api.start).toHaveBeenCalledExactlyOnceWith({ commandId: expect.any(String), reauthenticate: true });
  });

  it("reopens a retained login without launching another and cancels its exact id", async () => {
    const api = apiFor(); api.status.mockResolvedValue(waiting);
    render(<ClaudeSignIn api={api} active onCompleted={vi.fn()} />);
    await userEvent.click(await screen.findByRole("button", { name: "Open browser" }));
    expect(api.openBrowser).toHaveBeenCalledExactlyOnceWith({ id: "login-1" });
    await userEvent.click(screen.getByRole("button", { name: "Cancel sign-in" }));
    expect(api.cancel).toHaveBeenCalledExactlyOnceWith({ id: "login-1" });
    expect(await screen.findByRole("button", { name: "Try sign-in again" })).toBeEnabled();
    expect(api.start).not.toHaveBeenCalled();
  });

  it("reconciles a lost start response without retrying admission", async () => {
    const api = apiFor(); api.start.mockRejectedValueOnce(new Error("transport interrupted")); api.status.mockResolvedValueOnce(idle).mockResolvedValue(waiting);
    render(<ClaudeSignIn api={api} active onCompleted={vi.fn()} />);
    await userEvent.click(await screen.findByRole("button", { name: "Sign in with Claude" }));
    await screen.findByRole("button", { name: "Cancel sign-in" });
    expect(api.status).toHaveBeenCalledTimes(2); expect(api.start).toHaveBeenCalledOnce();
    expect(screen.queryByRole("button", { name: "Try sign-in again" })).not.toBeInTheDocument();
  });

  it("does not treat idle status as permission to replay an ambiguous start", async () => {
    const api = apiFor(); api.start.mockRejectedValueOnce(new Error("transport interrupted"));
    render(<ClaudeSignIn api={api} active onCompleted={vi.fn()} />);
    await userEvent.click(await screen.findByRole("button", { name: "Sign in with Claude" }));
    await screen.findByText("Checking the existing sign-in. It will not be started again.");
    expect(screen.queryByRole("button", { name: "Sign in with Claude" })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Check sign-in status" }));
    expect(api.start).toHaveBeenCalledOnce();
  });

  it("retains genuine status errors and only offers reconciliation", async () => {
    const api = apiFor(); api.status.mockRejectedValueOnce(new Error("unavailable"));
    render(<ClaudeSignIn api={api} active onCompleted={vi.fn()} />);
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not check Claude sign-in");
    expect(screen.queryByRole("button", { name: "Sign in with Claude" })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Check sign-in status" }));
    expect(await screen.findByRole("button", { name: "Sign in with Claude" })).toBeEnabled();
    expect(api.start).not.toHaveBeenCalled();
  });

  it("notifies completion once and ignores stale results after navigation", async () => {
    const api = apiFor(); const request = deferred<ClaudeLoginStatus>(); const oldCompleted = vi.fn(), nextCompleted = vi.fn(); api.start.mockReturnValue(request.promise);
    const view = render(<ClaudeSignIn api={api} active onCompleted={oldCompleted} />);
    await userEvent.click(await screen.findByRole("button", { name: "Sign in with Claude" }));
    const nextApi = apiFor();
    view.rerender(<ClaudeSignIn api={nextApi} active onCompleted={nextCompleted} />);
    await screen.findByRole("button", { name: "Sign in with Claude" });
    await act(async () => request.resolve({ ...waiting, phase: "completed" }));
    expect(oldCompleted).not.toHaveBeenCalled(); expect(nextCompleted).not.toHaveBeenCalled();
    nextApi.start.mockResolvedValue({ ...waiting, phase: "completed" });
    await userEvent.click(screen.getByRole("button", { name: "Sign in with Claude" }));
    expect(nextCompleted).toHaveBeenCalledOnce();
  });

  it("receives completion at the next status boundary", async () => {
    const api = apiFor(); api.status.mockResolvedValueOnce(waiting).mockResolvedValue({ ...waiting, phase: "completed" });
    const completed = vi.fn(); render(<ClaudeSignIn api={api} active onCompleted={completed} />);
    await waitFor(() => expect(completed).toHaveBeenCalledOnce(), { timeout: 2000 });
    expect(api.start).not.toHaveBeenCalled();
  });

  it("allows explicit sign-in when an old completed login no longer authenticates Claude", async () => {
    const api = apiFor(); api.status.mockResolvedValue({ ...waiting, phase: "completed" });
    const completed = vi.fn(); render(<ClaudeSignIn api={api} active onCompleted={completed} />);
    const signIn = await screen.findByRole("button", { name: "Sign in again" });
    expect(completed).toHaveBeenCalledOnce(); expect(api.start).not.toHaveBeenCalled();
    await userEvent.click(signIn);
    expect(await screen.findByRole("button", { name: "Cancel sign-in" })).toBeEnabled();
    expect(api.start).toHaveBeenCalledOnce();
  });

  it("keeps the code field and Cancel usable during a pending poll and ignores its stale reply", async () => {
    const api = apiFor(); const poll = deferred<ClaudeLoginStatus>();
    api.status.mockResolvedValueOnce(waiting).mockReturnValue(poll.promise);
    const completed = vi.fn(); render(<ClaudeSignIn api={api} active onCompleted={completed} />);
    await userEvent.click(await screen.findByText("Use a sign-in code"));
    const field = screen.getByLabelText("Sign-in code");
    fireEvent.change(field, { target: { value: "test-code#test-state" } });
    await waitFor(() => expect(api.status).toHaveBeenCalledTimes(2), { timeout: 2000 });
    expect(field).toBeEnabled(); expect(field).toHaveValue("test-code#test-state");
    await userEvent.click(screen.getByRole("button", { name: "Cancel sign-in" }));
    await screen.findByRole("button", { name: "Try sign-in again" });
    await act(async () => poll.resolve({ ...waiting, phase: "completed" }));
    expect(completed).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Try sign-in again" })).toBeEnabled();
  });

  it("keeps the optional code private, clears it on submission, and uses its retained login id", async () => {
    const api = apiFor(); api.status.mockResolvedValue(waiting);
    render(<ClaudeSignIn api={api} active onCompleted={vi.fn()} />);
    await userEvent.click(await screen.findByText("Use a sign-in code"));
    const field = screen.getByLabelText("Sign-in code");
    expect(field).toHaveAttribute("type", "password"); expect(field).toHaveAttribute("autocomplete", "off");
    fireEvent.change(field, { target: { value: "test-code#test-state" } });
    await userEvent.click(screen.getByRole("button", { name: "Submit sign-in code" }));
    expect(api.submitCode).toHaveBeenCalledExactlyOnceWith({ id: "login-1", code: "test-code#test-state" });
    expect(screen.queryByLabelText("Sign-in code")).not.toBeInTheDocument();
    expect(localStorage.getItem("test-code#test-state")).toBeNull();
  });

  it("never shows browser/code actions without native capability and never auto-starts while hidden", async () => {
    const api = apiFor(); api.status.mockResolvedValue({ ...waiting, canOpenBrowser: false, canSubmitCode: false });
    const view = render(<ClaudeSignIn api={api} active={false} onCompleted={vi.fn()} />);
    expect(api.status).not.toHaveBeenCalled(); expect(api.start).not.toHaveBeenCalled();
    view.rerender(<ClaudeSignIn api={api} active onCompleted={vi.fn()} />);
    await screen.findByRole("button", { name: "Cancel sign-in" });
    expect(screen.queryByRole("button", { name: "Open browser" })).not.toBeInTheDocument();
    expect(screen.queryByText("Use a sign-in code")).not.toBeInTheDocument();
  });
});
