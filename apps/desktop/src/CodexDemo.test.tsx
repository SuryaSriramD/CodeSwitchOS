import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { CodexDemo } from "./CodexDemo";
import type { CodexDemoApi, CodexDemoRun, CodexDemoStatus } from "./codex-demo-api";

const run = (fields: Partial<CodexDemoRun> = {}): CodexDemoRun => ({
  id: "original-demo-run",
  phase: "running",
  directory: "/tmp/codeswitch-demo/fieldnotes",
  events: [{ sequence: 1, kind: "message", text: "I am reading the task filter implementation." }],
  usage: null,
  diff: null,
  error: null,
  check: null,
  ...fields,
});
const status = (fields: Partial<CodexDemoStatus> = {}): CodexDemoStatus => ({
  runtimeAvailable: true,
  signedIn: true,
  runtimeVersion: "codex-cli fixture-version",
  error: null,
  run: null,
  ...fields,
});
const apiFor = (initial = status()) => ({
  status: vi.fn<CodexDemoApi["status"]>().mockResolvedValue(initial),
  start: vi.fn<CodexDemoApi["start"]>().mockResolvedValue(status({ run: run() })),
  stop: vi.fn<CodexDemoApi["stop"]>().mockResolvedValue(status({ run: run({ phase: "stopped" }) })),
});
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
const ready = () => waitFor(() => expect(screen.getByRole("button", { name: "Run demo with Codex" })).toBeEnabled());

afterEach(() => vi.useRealTimers());

describe("live Codex demo", () => {
  it("inspects the existing login without starting work or requesting credentials", async () => {
    const api = apiFor();
    render(<CodexDemo api={api} active onBack={vi.fn()} />);
    await ready();

    expect(api.status).toHaveBeenCalledOnce();
    expect(api.start).not.toHaveBeenCalled();
    expect(api.stop).not.toHaveBeenCalled();
    expect(screen.getByText("Signed in with ChatGPT")).toBeInTheDocument();
    expect(screen.getByText("Installed runtime: codex-cli fixture-version")).toBeInTheDocument();
    expect(screen.getByText("One Codex session")).toBeInTheDocument();
    expect(screen.getByText("Disposable sample")).toBeInTheDocument();
    expect(screen.getByText(/The task uses your Codex allowance\. Credentials stay with Codex\./)).toBeInTheDocument();
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
    expect(screen.queryByLabelText(/password|access token|api key/i)).not.toBeInTheDocument();
  });

  it.each([
    { value: status({ signedIn: false }), message: "Sign in to Codex" },
    { value: status({ runtimeAvailable: false, signedIn: false }), message: "Codex unavailable" },
  ])("disables starting when the connection reports $message", async ({ value, message }) => {
    const api = apiFor(value);
    render(<CodexDemo api={api} active onBack={vi.fn()} />);
    await screen.findByText(message);
    const start = screen.getByRole("button", { name: "Run demo with Codex" });
    expect(start).toBeDisabled();
    await userEvent.click(start);
    expect(api.start).not.toHaveBeenCalled();
    if (value.runtimeAvailable) expect(screen.getByText("codex login")).toBeInTheDocument();
  });

  it("starts exactly one turn after an explicit double click and refreshes only status", async () => {
    const api = apiFor();
    const pending = deferred<CodexDemoStatus>();
    api.start.mockReturnValueOnce(pending.promise);
    render(<CodexDemo api={api} active onBack={vi.fn()} />);
    await ready();
    await userEvent.dblClick(screen.getByRole("button", { name: "Run demo with Codex" }));
    expect(api.start).toHaveBeenCalledExactlyOnceWith(expect.any(String));
    expect(api.start.mock.calls[0][0]).not.toBe("");
    expect(screen.getByRole("button", { name: "Starting…" })).toBeDisabled();

    const running = status({ run: run() });
    api.status.mockResolvedValue(running);
    await act(async () => pending.resolve(running));
    await screen.findByRole("heading", { name: "Codex is working" });
    await userEvent.click(screen.getByRole("button", { name: "Refresh demo" }));
    expect(api.status).toHaveBeenCalledTimes(2);
    expect(api.start).toHaveBeenCalledOnce();
    expect(screen.getByRole("button", { name: "Stop demo" })).toBeEnabled();
  });

  it("permits a new explicit start after native preflight confirms no run and login is restored", async () => {
    const api = apiFor();
    api.start.mockResolvedValueOnce(status({ signedIn: false, error: "Your Codex login expired. Sign in and try again." }));
    render(<CodexDemo api={api} active onBack={vi.fn()} />);
    await ready();
    await userEvent.click(screen.getByRole("button", { name: "Run demo with Codex" }));
    await screen.findByText("Sign in to Codex");
    expect(screen.getByRole("alert")).toHaveTextContent("Your Codex login expired.");
    expect(screen.getByRole("button", { name: "Run demo with Codex" })).toBeDisabled();
    expect(screen.queryByText(/Start outcome is unknown\./)).not.toBeInTheDocument();
    const declinedCommand = api.start.mock.calls[0][0];

    await userEvent.click(screen.getByRole("button", { name: "Refresh demo" }));
    await ready();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(api.start).toHaveBeenCalledExactlyOnceWith(declinedCommand);
    await userEvent.click(screen.getByRole("button", { name: "Run demo with Codex" }));
    await screen.findByRole("heading", { name: "Codex is working" });
    expect(api.start).toHaveBeenCalledTimes(2);
    expect(api.start.mock.calls[1][0]).not.toBe(declinedCommand);
    expect(api.stop).not.toHaveBeenCalled();
  });

  it("presents actual progress, changes, reported checks and token counts from the saved run", async () => {
    const completed = run({
      phase: "completed",
      events: [
        { sequence: 1, kind: "message", text: "The filter now preserves the order of matching tasks." },
        { sequence: 2, kind: "command", text: "node --test task-filter.test.mjs\n6 tests passed" },
        { sequence: 3, kind: "file", text: "Updated task-filter.mjs" },
      ],
      diff: "diff --git a/task-filter.mjs b/task-filter.mjs\n--- a/task-filter.mjs\n+++ b/task-filter.mjs\n-return tasks;\n+return tasks.filter(matchesFilter);",
      check: { success: true, output: "fixture check output: pass 6, fail 0" },
      usage: { inputTokens: 12345, cachedInputTokens: 2000, outputTokens: 678 },
    });
    const api = apiFor(status({ run: completed }));
    render(<CodexDemo api={api} active onBack={vi.fn()} />);

    await screen.findByRole("heading", { name: "Run completed" });
    const progress = within(screen.getByRole("log", { name: "Demo progress" }));
    expect(progress.getByText(completed.events[0].text)).toBeInTheDocument();
    expect(progress.getByText(/node --test task-filter\.test\.mjs/)).toBeInTheDocument();
    expect(progress.getByText("Command reported by Codex")).toBeInTheDocument();
    expect(progress.getByText("File update reported by Codex")).toBeInTheDocument();
    expect(progress.getByText("Updated task-filter.mjs")).toBeInTheDocument();
    const checks = within(screen.getByRole("region", { name: "Tests reported by Codex" }));
    expect(checks.getByText(completed.check!.output)).toBeInTheDocument();
    expect(checks.getByText(/The reported test command passed\. Tests run inside Codex’s sandbox\./)).toBeInTheDocument();
    const diff = within(screen.getByRole("region", { name: "Demo changes" }));
    expect(diff.getByText("+return tasks.filter(matchesFilter);")).toBeInTheDocument();
    expect(diff.getByText("-return tasks;")).toBeInTheDocument();
    const usage = within(screen.getByRole("region", { name: "Reported token usage" }));
    expect(usage.getByText((12345).toLocaleString())).toBeInTheDocument();
    expect(usage.getByText((2000).toLocaleString())).toBeInTheDocument();
    expect(usage.getByText((678).toLocaleString())).toBeInTheDocument();
    expect(screen.getByText(completed.directory)).toBeInTheDocument();
    expect(api.start).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Run demo with Codex" })).not.toBeInTheDocument();
  });

  it("labels failed reported checks honestly and does not manufacture usage or changes", async () => {
    const api = apiFor(status({ run: run({
      phase: "failed", events: [], diff: "", error: "The demo task did not complete.",
      check: { success: false, output: "fixture check output: pass 3, fail 3" },
    }) }));
    render(<CodexDemo api={api} active onBack={vi.fn()} />);
    await screen.findByRole("heading", { name: "Run failed" });
    expect(screen.getByRole("alert")).toHaveTextContent("The demo task did not complete.");
    expect(screen.getByText(/The reported test command failed\./)).toBeInTheDocument();
    expect(screen.getByText("fixture check output: pass 3, fail 3")).toBeInTheDocument();
    expect(screen.getByText("No tracked changes were observed.")).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Reported token usage" })).not.toBeInTheDocument();
    expect(api.start).not.toHaveBeenCalled();
  });

  it.each([
    { phase: "failed" as const, label: "Run failed" },
    { phase: "interrupted" as const, label: "Run needs attention" },
    { phase: "stopped" as const, label: "Run stopped" },
  ])("retains a $phase run for review without offering or performing another turn", async ({ phase, label }) => {
    const api = apiFor(status({ run: run({ phase }) }));
    const onBack = vi.fn();
    render(<CodexDemo api={api} active onBack={onBack} />);
    await screen.findByRole("heading", { name: label });
    await userEvent.click(screen.getByRole("button", { name: "Refresh demo" }));
    expect(api.start).not.toHaveBeenCalled();
    expect(api.stop).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Run demo with Codex" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Stop demo" })).not.toBeInTheDocument();
    await userEvent.click(screen.getAllByRole("button", { name: "Back to conversation" })[0]);
    expect(onBack).toHaveBeenCalledOnce();
  });

  it("keeps an uncertain start blocked across navigation and empty status until the original run is recovered", async () => {
    const api = apiFor();
    api.start.mockRejectedValueOnce(new Error("lost IPC reply"));
    const first = render(<CodexDemo api={api} active onBack={vi.fn()} />);
    await ready();
    await userEvent.click(screen.getByRole("button", { name: "Run demo with Codex" }));
    await screen.findByText(/Start outcome is unknown\./);
    expect(screen.getByRole("button", { name: "Run demo with Codex" })).toBeDisabled();
    const command = api.start.mock.calls[0][0];
    first.unmount();
    render(<CodexDemo api={api} active onBack={vi.fn()} />);
    await waitFor(() => expect(api.status).toHaveBeenCalledTimes(2));
    await userEvent.click(screen.getByRole("button", { name: "Refresh demo" }));
    expect(screen.getByRole("button", { name: "Run demo with Codex" })).toBeDisabled();
    expect(screen.getByText(/Start outcome is unknown\./)).toBeInTheDocument();
    expect(api.start).toHaveBeenCalledExactlyOnceWith(command);

    api.status.mockResolvedValue(status({ run: run({ id: "recovered-original-run" }) }));
    await userEvent.click(screen.getByRole("button", { name: "Refresh demo" }));
    await screen.findByRole("heading", { name: "Codex is working" });
    expect(screen.queryByText(/Start outcome is unknown\./)).not.toBeInTheDocument();
    expect(api.start).toHaveBeenCalledExactlyOnceWith(command);
  });

  it("retains a pending start across remount without creating another command", async () => {
    const api = apiFor();
    const pending = deferred<CodexDemoStatus>();
    api.start.mockReturnValueOnce(pending.promise);
    const first = render(<CodexDemo api={api} active onBack={vi.fn()} />);
    await ready();
    await userEvent.click(screen.getByRole("button", { name: "Run demo with Codex" }));
    first.unmount();
    render(<CodexDemo api={api} active onBack={vi.fn()} />);
    expect(screen.getByRole("button", { name: "Starting…" })).toBeDisabled();
    expect(api.start).toHaveBeenCalledOnce();
    await act(async () => pending.resolve(status({ run: run() })));
    await screen.findByRole("heading", { name: "Codex is working" });
    expect(api.start).toHaveBeenCalledOnce();
  });

  it("stops the displayed run exactly once while the stop reply is pending", async () => {
    const api = apiFor(status({ run: run({ id: "run-to-stop" }) }));
    const pending = deferred<CodexDemoStatus>();
    api.stop.mockReturnValueOnce(pending.promise);
    render(<CodexDemo api={api} active onBack={vi.fn()} />);
    await screen.findByRole("button", { name: "Stop demo" });
    await userEvent.dblClick(screen.getByRole("button", { name: "Stop demo" }));
    expect(api.stop).toHaveBeenCalledExactlyOnceWith("run-to-stop");
    expect(screen.getByRole("button", { name: "Stop demo" })).toBeDisabled();
    await act(async () => pending.resolve(status({ run: run({ id: "run-to-stop", phase: "stopped" }) })));
    await screen.findByRole("heading", { name: "Run stopped" });
    expect(api.start).not.toHaveBeenCalled();
  });

  it("shows an uncertain Stop as unconfirmed and recovers with status instead of starting another run", async () => {
    const api = apiFor(status({ run: run({ id: "uncertain-stop-run" }) }));
    api.stop.mockRejectedValueOnce(new Error("stop reply lost"));
    render(<CodexDemo api={api} active onBack={vi.fn()} />);
    await screen.findByRole("button", { name: "Stop demo" });
    await userEvent.click(screen.getByRole("button", { name: "Stop demo" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Stopping has not been confirmed.");
    expect(screen.queryByRole("heading", { name: "Run stopped" })).not.toBeInTheDocument();
    api.status.mockResolvedValue(status({ run: run({ id: "uncertain-stop-run", phase: "stopped" }) }));
    await userEvent.click(screen.getByRole("button", { name: "Refresh demo" }));
    await screen.findByRole("heading", { name: "Run stopped" });
    expect(api.stop).toHaveBeenCalledExactlyOnceWith("uncertain-stop-run");
    expect(api.start).not.toHaveBeenCalled();
  });

  it("ignores a stale status response after an explicit start result", async () => {
    const api = apiFor();
    render(<CodexDemo api={api} active onBack={vi.fn()} />);
    await ready();
    const oldStatus = deferred<CodexDemoStatus>();
    api.status.mockReturnValueOnce(oldStatus.promise);
    await userEvent.click(screen.getByRole("button", { name: "Refresh demo" }));
    await userEvent.click(screen.getByRole("button", { name: "Run demo with Codex" }));
    await screen.findByRole("heading", { name: "Codex is working" });
    await act(async () => oldStatus.resolve(status({ signedIn: false })));
    expect(screen.getByRole("heading", { name: "Codex is working" })).toBeInTheDocument();
    expect(screen.getByText("Signed in with ChatGPT")).toBeInTheDocument();
    expect(api.start).toHaveBeenCalledOnce();
  });

  it("polls only status for a live run and stops polling when the demo is hidden", async () => {
    vi.useFakeTimers();
    const api = apiFor(status({ run: run() }));
    const view = render(<CodexDemo api={api} active={false} onBack={vi.fn()} />);
    await act(async () => { await vi.advanceTimersByTimeAsync(4500); });
    expect(api.status).not.toHaveBeenCalled();
    view.rerender(<CodexDemo api={api} active onBack={vi.fn()} />);
    await act(async () => {});
    await act(async () => { await vi.advanceTimersByTimeAsync(4500); });
    expect(api.status).toHaveBeenCalledTimes(4);
    expect(api.start).not.toHaveBeenCalled();
    expect(api.stop).not.toHaveBeenCalled();
    view.rerender(<CodexDemo api={api} active={false} onBack={vi.fn()} />);
    await act(async () => { await vi.advanceTimersByTimeAsync(4500); });
    expect(api.status).toHaveBeenCalledTimes(4);
  });

  it("does not keep inspecting the Codex connection while the ready demo is idle", async () => {
    vi.useFakeTimers();
    const api = apiFor();
    render(<CodexDemo api={api} active onBack={vi.fn()} />);
    await act(async () => {});
    await act(async () => { await vi.advanceTimersByTimeAsync(6000); });
    expect(api.status).toHaveBeenCalledOnce();
    expect(api.start).not.toHaveBeenCalled();
    expect(api.stop).not.toHaveBeenCalled();
  });
});
