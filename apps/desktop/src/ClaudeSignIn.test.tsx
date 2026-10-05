import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ClaudeSignIn } from "./ClaudeSignIn";
import type { ClaudeLoginApi, ClaudeLoginStatus } from "./direct-chat-api";
import { claudeLoginState, isClaudeAuthenticationBlocked, useClaudeAuthenticationBlocked } from "./claude-login-state";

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
function ExecutionControl({ api }: { api: ClaudeLoginApi }) { const blocked = useClaudeAuthenticationBlocked(api); return <button disabled={blocked}>Send healthy signed-in draft</button>; }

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

  it("blocks healthy signed-in execution synchronously through renewal, cancellation and fresh connection confirmation", async () => {
    const api = apiFor(), refresh = deferred<boolean>(), changed = vi.fn().mockReturnValue(refresh.promise);
    const view = render(<><ExecutionControl api={api} /><ClaudeSignIn api={api} active reauthenticate onCompleted={vi.fn()} onConnectionChanged={changed} /></>);
    await waitFor(() => expect(screen.getByRole("button", { name: "Send healthy signed-in draft" })).toBeEnabled());
    await userEvent.click(screen.getByRole("button", { name: "Sign in with Claude" }));
    expect(screen.getByRole("button", { name: "Send healthy signed-in draft" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Cancel sign-in" })).toBeEnabled();
    api.status.mockResolvedValue(waiting);
    view.rerender(<ExecutionControl api={api} />);
    expect(isClaudeAuthenticationBlocked(api)).toBe(true);
    view.rerender(<><ExecutionControl api={api} /><ClaudeSignIn api={api} active reauthenticate onCompleted={vi.fn()} onConnectionChanged={changed} /></>);
    await userEvent.click(await screen.findByRole("button", { name: "Cancel sign-in" }));
    await waitFor(() => expect(changed).toHaveBeenCalledOnce());
    expect(api.status).toHaveBeenLastCalledWith({ commandId: api.start.mock.calls[0][0].commandId });
    expect(screen.getByRole("button", { name: "Send healthy signed-in draft" })).toBeDisabled();
    await act(async () => refresh.resolve(true));
    expect(screen.getByRole("button", { name: "Send healthy signed-in draft" })).toBeEnabled();
    expect(api.start).toHaveBeenCalledOnce();
  });

  it("recovers the original unresolved start across remount and ignores its late reply", async () => {
    const api = apiFor(), original = deferred<ClaudeLoginStatus>(); api.start.mockReturnValue(original.promise);
    const first = render(<ClaudeSignIn api={api} active reauthenticate onCompleted={vi.fn()} />);
    await userEvent.click(await screen.findByRole("button", { name: "Sign in with Claude" }));
    const command = api.start.mock.calls[0][0]; first.unmount();
    api.status.mockResolvedValue(waiting);
    render(<ClaudeSignIn api={api} active reauthenticate onCompleted={vi.fn()} />);
    const cancel = await screen.findByRole("button", { name: "Cancel sign-in" });
    expect(cancel).toBeEnabled(); expect(api.status).toHaveBeenLastCalledWith({ commandId: command.commandId });
    await act(async () => original.resolve({ ...waiting, phase: "completed" }));
    expect(screen.getByRole("button", { name: "Cancel sign-in" })).toBeEnabled();
    expect(isClaudeAuthenticationBlocked(api)).toBe(true); expect(api.start).toHaveBeenCalledOnce();
  });

  it.each(["failed", "cancelled", "completed"] as const)("keeps %s settlement gated after rejected fresh inspection and allows explicit refresh", async phase => {
    const api = apiFor(), completed = vi.fn(), changed = vi.fn().mockResolvedValueOnce(false).mockResolvedValue(true);
    api.status.mockResolvedValue({ ...waiting, phase, canOpenBrowser: false });
    render(<ClaudeSignIn api={api} active onCompleted={completed} onConnectionChanged={changed} />);
    await screen.findByText("Sign-in has settled, but the current connection is not confirmed. Refresh connection before continuing.");
    expect(isClaudeAuthenticationBlocked(api)).toBe(true); expect(changed).toHaveBeenCalledOnce(); expect(completed).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Refresh connection" }));
    await waitFor(() => expect(isClaudeAuthenticationBlocked(api)).toBe(false));
    expect(changed).toHaveBeenCalledTimes(2); expect(api.start).not.toHaveBeenCalled();
  });

  it("retains the block when fresh connection inspection throws", async () => {
    const api = apiFor(), changed = vi.fn().mockRejectedValue(new Error("Lost connection read"));
    api.status.mockResolvedValue({ ...waiting, phase: "completed" });
    render(<ClaudeSignIn api={api} active onCompleted={vi.fn()} onConnectionChanged={changed} />);
    await screen.findByText("Sign-in has settled, but the current connection is not confirmed. Refresh connection before continuing.");
    expect(isClaudeAuthenticationBlocked(api)).toBe(true); expect(changed).toHaveBeenCalledOnce();
  });

  it("does not release a remounted view from an old connection refresh completion", async () => {
    const api = apiFor(), old = deferred<boolean>(), next = deferred<boolean>();
    api.status.mockResolvedValue({ ...waiting, phase: "completed" });
    const firstChanged = vi.fn().mockReturnValue(old.promise), nextChanged = vi.fn().mockReturnValue(next.promise);
    const first = render(<ClaudeSignIn api={api} active onCompleted={vi.fn()} onConnectionChanged={firstChanged} />);
    await waitFor(() => expect(firstChanged).toHaveBeenCalledOnce()); first.unmount();
    render(<ClaudeSignIn api={api} active onCompleted={vi.fn()} onConnectionChanged={nextChanged} />);
    await waitFor(() => expect(nextChanged).toHaveBeenCalledOnce());
    await act(async () => old.resolve(true)); expect(isClaudeAuthenticationBlocked(api)).toBe(true);
    await act(async () => next.resolve(true)); expect(isClaudeAuthenticationBlocked(api)).toBe(false);
  });

  it("fences a hidden-to-visible ABA transition while connection refresh is pending", async () => {
    const api = apiFor(), first = deferred<boolean>(), second = deferred<boolean>();
    api.status.mockResolvedValue({ ...waiting, phase: "completed" });
    const changed = vi.fn().mockReturnValueOnce(first.promise).mockReturnValue(second.promise);
    const view = render(<ClaudeSignIn api={api} active onCompleted={vi.fn()} onConnectionChanged={changed} />);
    await waitFor(() => expect(changed).toHaveBeenCalledOnce());
    view.rerender(<ClaudeSignIn api={api} active={false} onCompleted={vi.fn()} onConnectionChanged={changed} />);
    view.rerender(<ClaudeSignIn api={api} active onCompleted={vi.fn()} onConnectionChanged={changed} />);
    await waitFor(() => expect(changed).toHaveBeenCalledTimes(2));
    await act(async () => first.resolve(true)); expect(isClaudeAuthenticationBlocked(api)).toBe(true);
    await act(async () => second.resolve(true)); expect(isClaudeAuthenticationBlocked(api)).toBe(false);
  });

  it("refuses duplicate start from another mounted card and keeps status recovery usable", async () => {
    const api = apiFor(), original = deferred<ClaudeLoginStatus>(); api.start.mockReturnValue(original.promise);
    render(<><ClaudeSignIn api={api} active onCompleted={vi.fn()} /><ClaudeSignIn api={api} active onCompleted={vi.fn()} /></>);
    const buttons = await screen.findAllByRole("button", { name: "Sign in with Claude" });
    fireEvent.click(buttons[0]); fireEvent.click(buttons[1]);
    expect(api.start).toHaveBeenCalledOnce();
    api.status.mockResolvedValue(waiting);
    await userEvent.click(screen.getAllByRole("button", { name: "Check sign-in status" })[0]);
    expect(screen.getAllByRole("button", { name: "Cancel sign-in" })[0]).toBeEnabled();
    expect(api.start).toHaveBeenCalledOnce();
  });

  it("does not clear authentication uncertainty when an exact original request disappears", async () => {
    const api = apiFor(); render(<ClaudeSignIn api={api} active onCompleted={vi.fn()} />);
    await userEvent.click(await screen.findByRole("button", { name: "Sign in with Claude" }));
    api.status.mockRejectedValue(new Error("Original request not retained"));
    await act(async () => { await claudeLoginState(api).check(); });
    expect(isClaudeAuthenticationBlocked(api)).toBe(true);
    expect(screen.queryByRole("button", { name: "Sign in with Claude" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Check sign-in status" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Cancel sign-in" })).toBeEnabled();
  });

  it("recovers a never-returning cancel across remount without issuing another cancel", async () => {
    const api = apiFor(), reply = deferred<ClaudeLoginStatus>(); api.cancel.mockReturnValue(reply.promise);
    const first = render(<ClaudeSignIn api={api} active onCompleted={vi.fn()} />);
    await userEvent.click(await screen.findByRole("button", { name: "Sign in with Claude" }));
    await userEvent.click(screen.getByRole("button", { name: "Cancel sign-in" }));
    expect(screen.getByRole("button", { name: "Check sign-in status" })).toBeEnabled(); first.unmount();
    api.status.mockResolvedValue({ ...waiting, phase: "cancelled", canOpenBrowser: false });
    const changed = vi.fn().mockResolvedValue(true);
    render(<ClaudeSignIn api={api} active onCompleted={vi.fn()} onConnectionChanged={changed} />);
    await waitFor(() => expect(isClaudeAuthenticationBlocked(api)).toBe(false));
    expect(api.status).toHaveBeenLastCalledWith({ commandId: api.start.mock.calls[0][0].commandId });
    await act(async () => reply.resolve(waiting));
    expect(screen.queryByRole("button", { name: "Cancel sign-in" })).not.toBeInTheDocument();
    expect(isClaudeAuthenticationBlocked(api)).toBe(false); expect(api.cancel).toHaveBeenCalledOnce(); expect(api.start).toHaveBeenCalledOnce();
  });
});
