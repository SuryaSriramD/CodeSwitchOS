import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { NativeExperimentHistory, NativeExperimentView } from "@codeswitchos/shared";
import { NativeExperimentControls } from "./NativeExperimentControls";
import { api, deferred, digest, history, id, stage, view } from "./native-experiment-test-fixtures";

const status = () => screen.getByRole("button", { name: "Refresh live experiment status" });
const saved = () => screen.getByRole("button", { name: "Refresh saved experiment history" });
const prepare = () => screen.getByRole("button", { name: "Prepare native experiment" });
const positive = () => screen.getByRole("button", { name: "Run positive control" });
const restricted = () => screen.getByRole("button", { name: "Run restricted control" });
const stop = () => screen.getByRole("button", { name: "Stop experiment" });
async function freshEmpty(user: ReturnType<typeof userEvent.setup>) { await user.click(status()); await user.click(saved()); }
function uuidSequence(...values: string[]) { const spy = vi.spyOn(crypto, "randomUUID"); for (const value of values) spy.mockReturnValueOnce(value as ReturnType<Crypto["randomUUID"]>); return spy; }

describe("native experiment controls", () => {
  it("opens without any request and explains the app-wide retained reservation before explicit preparation", () => {
    const a = api(); render(<NativeExperimentControls api={a} browser={false} />);
    for (const method of Object.values(a)) if (typeof method === "function") expect(method).not.toHaveBeenCalled();
    expect(screen.getByText(/one app-wide experiment with a retained 256 MiB reservation/)).toBeInTheDocument();
    expect(prepare()).toBeDisabled(); expect(positive()).toBeDisabled(); expect(restricted()).toBeDisabled(); expect(stop()).toBeDisabled();
    expect(screen.getByText(/send no model or account requests/)).toBeInTheDocument();
  });
  it("browser mode exposes unavailable controls and makes no native requests", async () => {
    const a = api(), user = userEvent.setup(); render(<NativeExperimentControls api={a} browser />);
    await user.click(prepare()); await user.click(positive()); await user.click(restricted()); await user.click(stop());
    expect(screen.getByText(/Browser preview makes no native requests/)).toBeInTheDocument();
    for (const method of Object.values(a)) if (typeof method === "function") expect(method).not.toHaveBeenCalled();
  });
  it("requires explicit current empty reads and prepares exactly once without chaining stages", async () => {
    const a = api(), user = userEvent.setup(); uuidSequence(id(1)); render(<NativeExperimentControls api={a} browser={false} />);
    await user.click(status()); expect(prepare()).toBeDisabled(); await user.click(saved()); expect(prepare()).toBeEnabled();
    await user.click(prepare()); expect(a.prepareNativeExperiment).toHaveBeenCalledExactlyOnceWith({ commandId: id(1), expectedCapacityRevision: 0 });
    expect(a.runExperimentPositiveControl).not.toHaveBeenCalled(); expect(a.runExperimentRestrictedCanary).not.toHaveBeenCalled();
    expect(screen.getByRole("heading", { name: "Checking preparation prerequisites" })).toBeInTheDocument(); expect(stop()).toBeEnabled();
  });
  it("runs positive then restricted only on separate clicks with the exact observed digests", async () => {
    const a = api(), user = userEvent.setup(); a.getNativeExperimentStatus.mockResolvedValue(view()); uuidSequence(id(3), id(4));
    render(<NativeExperimentControls api={a} browser={false} />); await user.click(status()); expect(positive()).toBeEnabled();
    await user.click(positive()); expect(a.runExperimentPositiveControl).toHaveBeenCalledExactlyOnceWith({ experimentId: id(2), commandId: id(3), expectedIntentRevision: 1, expectedIntentDigest: digest(10) });
    expect(a.runExperimentRestrictedCanary).not.toHaveBeenCalled(); expect(restricted()).toBeDisabled();
    a.getNativeExperimentStatus.mockResolvedValue(view("positiveObserved", 7)); await user.click(status()); expect(restricted()).toBeEnabled();
    await user.click(restricted()); expect(a.runExperimentRestrictedCanary).toHaveBeenCalledExactlyOnceWith({ experimentId: id(2), commandId: id(4), expectedIntentRevision: 1, expectedIntentDigest: digest(10), expectedPositiveRevision: 2, expectedPositiveDigest: digest(12) });
    expect(a.prepareNativeExperiment).not.toHaveBeenCalled();
  });
  it("retains the exact uncertain Prepare across navigation and requires fresh reads before retry", async () => {
    const a = api(), user = userEvent.setup(); uuidSequence(id(1)); a.prepareNativeExperiment.mockRejectedValueOnce("reply lost");
    const mounted = render(<NativeExperimentControls api={a} browser={false} />); await freshEmpty(user); await user.click(prepare());
    expect(screen.getByText(/action reply is uncertain/)).toBeInTheDocument(); mounted.unmount();
    render(<NativeExperimentControls api={a} browser={false} />); const retry = screen.getByRole("button", { name: "Retry original preparation" });
    expect(retry).toBeDisabled(); await freshEmpty(user); expect(retry).toBeEnabled(); await user.click(retry);
    expect(a.prepareNativeExperiment).toHaveBeenCalledTimes(2); expect(a.prepareNativeExperiment.mock.calls[1][0]).toEqual(a.prepareNativeExperiment.mock.calls[0][0]);
    expect(a.runExperimentPositiveControl).not.toHaveBeenCalled();
  });
  it("recovers attempted ID through independent status and allows Stop while Prepare reply remains in flight", async () => {
    const a = api(), user = userEvent.setup(), pending = deferred<NativeExperimentView>(); uuidSequence(id(1)); a.prepareNativeExperiment.mockReturnValue(pending.promise);
    render(<NativeExperimentControls api={a} browser={false} />); await freshEmpty(user); await user.click(prepare()); expect(stop()).toBeDisabled();
    a.getNativeExperimentStatus.mockResolvedValue(view("checking", 1)); await user.click(status()); expect(stop()).toBeEnabled(); await user.click(stop());
    expect(a.stopNativeExperiment).toHaveBeenCalledExactlyOnceWith({ experimentId: id(2) });
    await act(async () => pending.resolve(view("checking", 1))); expect(screen.getByText(/Stop is requested in the live broker/)).toBeInTheDocument();
    expect(positive()).toBeDisabled();
  });
  it("discards an older null status after Prepare has published its live owner", async () => {
    const a = api(), user = userEvent.setup(), preparation = deferred<NativeExperimentView>(), oldStatus = deferred<NativeExperimentView | null>();
    uuidSequence(id(1)); a.prepareNativeExperiment.mockReturnValue(preparation.promise);
    render(<NativeExperimentControls api={a} browser={false} />); await freshEmpty(user); await user.click(prepare());
    a.getNativeExperimentStatus.mockReturnValueOnce(oldStatus.promise); await user.click(status());
    await act(async () => preparation.resolve(view("checking", 1))); expect(stop()).toBeEnabled();
    await act(async () => oldStatus.resolve(null)); expect(stop()).toBeEnabled();
    expect(screen.queryByText(/previous live owner is unavailable/)).not.toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Checking preparation prerequisites" })).toBeInTheDocument();
  });
  it("keeps Stop independent of blocked positive, status and history calls and retries Stop after an API error", async () => {
    const a = api(), user = userEvent.setup(), action = deferred<NativeExperimentView>(), statusRead = deferred<NativeExperimentView | null>(), historyRead = deferred<NativeExperimentHistory>();
    uuidSequence(id(3)); a.getNativeExperimentStatus.mockResolvedValueOnce(view()).mockReturnValue(statusRead.promise); a.runExperimentPositiveControl.mockReturnValue(action.promise); a.getNativeExperimentHistory.mockReturnValue(historyRead.promise);
    a.stopNativeExperiment.mockRejectedValueOnce("stop reply lost").mockResolvedValue({ ...view("positiveRunning", 8), stopRequested: true });
    render(<NativeExperimentControls api={a} browser={false} />); await user.click(status()); await user.click(positive());
    await user.click(status()); await user.click(saved()); expect(stop()).toBeEnabled(); await user.click(stop());
    expect(screen.getByText(/Stop reply is uncertain/)).toBeInTheDocument(); await user.click(screen.getByRole("button", { name: "Retry experiment Stop" }));
    expect(a.stopNativeExperiment).toHaveBeenCalledTimes(2); expect(a.stopNativeExperiment.mock.calls.map(call => call[0])).toEqual([{ experimentId: id(2) }, { experimentId: id(2) }]);
    await act(async () => { action.resolve(view("positiveRunning", 6)); statusRead.resolve(view()); historyRead.resolve(history()); });
    expect(screen.getByText(/Stop is requested in the live broker/)).toBeInTheDocument(); expect(restricted()).toBeDisabled();
  });
  it("status error preserves last facts and Stop but disables a new positive action", async () => {
    const a = api(), user = userEvent.setup(); a.getNativeExperimentStatus.mockResolvedValueOnce(view()).mockRejectedValue("raw native detail");
    render(<NativeExperimentControls api={a} browser={false} />); await user.click(status()); expect(positive()).toBeEnabled(); await user.click(status());
    expect(screen.getByRole("heading", { name: /Preparation observed/ })).toBeInTheDocument(); expect(positive()).toBeDisabled(); expect(stop()).toBeEnabled();
    expect(screen.queryByText("raw native detail")).not.toBeInTheDocument(); expect(screen.getByRole("alert")).toHaveTextContent("Live status could not be verified");
  });
  it("observes a same-revision Stop overlay without losing facts or enabling another stage", async () => {
    const a = api(), user = userEvent.setup(); a.getNativeExperimentStatus.mockResolvedValueOnce(view()).mockResolvedValueOnce({ ...view(), stopRequested: true });
    render(<NativeExperimentControls api={a} browser={false} />); await user.click(status()); expect(positive()).toBeEnabled(); await user.click(status());
    expect(screen.getByText(/Stop is requested in the live broker/)).toBeInTheDocument(); expect(positive()).toBeDisabled(); expect(stop()).toBeEnabled();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });
  it("saved observed history never restores live actions or an owner", async () => {
    const a = api(), user = userEvent.setup(); a.getNativeExperimentHistory.mockResolvedValue(history(view("restrictedObserved", 9)));
    render(<NativeExperimentControls api={a} browser={false} />); await user.click(saved()); await user.click(status());
    expect(prepare()).toBeDisabled(); expect(positive()).toBeDisabled(); expect(restricted()).toBeDisabled(); expect(stop()).toBeDisabled();
    expect(screen.getByText(/Saved history cannot restore an owner/)).toBeInTheDocument(); expect(a.runExperimentPositiveControl).not.toHaveBeenCalled();
  });
  it("rejects cross-experiment, regressing and malformed status without discarding last verified facts", async () => {
    const a = api(), user = userEvent.setup(); a.getNativeExperimentStatus.mockResolvedValueOnce(view("positiveObserved", 7))
      .mockResolvedValueOnce({ ...view("restrictedObserved", 9), experimentId: id(99) }).mockResolvedValueOnce(view("positiveRunning", 6))
      .mockResolvedValueOnce({ ...view("restrictedObserved", 9), executionAvailable: true } as unknown as NativeExperimentView);
    render(<NativeExperimentControls api={a} browser={false} />); await user.click(status());
    for (let i = 0; i < 3; i++) { await user.click(status()); expect(screen.getByRole("heading", { name: /Positive control observed/ })).toBeInTheDocument(); expect(restricted()).toBeDisabled(); expect(stop()).toBeEnabled(); }
    expect(screen.queryByText(id(99))).not.toBeInTheDocument();
  });
  it("retains exact pending positive command and hashes for an explicit acknowledgment retry", async () => {
    const a = api(), user = userEvent.setup(); uuidSequence(id(3));
    const pending = { ...view("positiveRunning", 6), phase: "persistencePending" as const, running: false, activeCommandId: null, persistencePending: true, issue: "persistence" as const };
    a.getNativeExperimentStatus.mockResolvedValueOnce(view()).mockResolvedValueOnce(pending);
    a.runExperimentPositiveControl.mockResolvedValueOnce(pending).mockResolvedValueOnce(view("positiveRunning", 7));
    render(<NativeExperimentControls api={a} browser={false} />); await user.click(status()); await user.click(positive());
    const retry = screen.getByRole("button", { name: "Retry original positive control" }); expect(retry).toBeDisabled(); await user.click(status()); await user.click(retry);
    expect(a.runExperimentPositiveControl).toHaveBeenCalledTimes(2); expect(a.runExperimentPositiveControl.mock.calls[1][0]).toEqual(a.runExperimentPositiveControl.mock.calls[0][0]);
    expect(a.runExperimentRestrictedCanary).not.toHaveBeenCalled();
  });
  it("uncertain restricted retry keeps exact positive and intent hashes across remount", async () => {
    const a = api(), user = userEvent.setup(); uuidSequence(id(4)); a.getNativeExperimentStatus.mockResolvedValue(view("positiveObserved", 7)); a.runExperimentRestrictedCanary.mockRejectedValueOnce("lost");
    const mounted = render(<NativeExperimentControls api={a} browser={false} />); await user.click(status()); await user.click(restricted()); mounted.unmount();
    render(<NativeExperimentControls api={a} browser={false} />); const retry = screen.getByRole("button", { name: "Retry original restricted control" }); expect(retry).toBeDisabled();
    await user.click(status()); await user.click(retry); expect(a.runExperimentRestrictedCanary).toHaveBeenCalledTimes(2);
    expect(a.runExperimentRestrictedCanary.mock.calls[1][0]).toEqual(a.runExperimentRestrictedCanary.mock.calls[0][0]);
  });
  it("late status/history replies after an API switch cannot replace the new API facts", async () => {
    const a = api(), b = api(), user = userEvent.setup(), oldStatus = deferred<NativeExperimentView | null>(), oldHistory = deferred<NativeExperimentHistory>();
    a.getNativeExperimentStatus.mockReturnValue(oldStatus.promise); a.getNativeExperimentHistory.mockReturnValue(oldHistory.promise);
    b.getNativeExperimentStatus.mockResolvedValue(view("checking", 1));
    const mounted = render(<NativeExperimentControls api={a} browser={false} />); await user.click(status()); await user.click(saved());
    mounted.rerender(<NativeExperimentControls api={b} browser={false} />); await user.click(status());
    await act(async () => { oldStatus.resolve(view("restrictedObserved", 9)); oldHistory.resolve(history(view("restrictedObserved", 9))); });
    expect(screen.getByRole("heading", { name: "Checking preparation prerequisites" })).toBeInTheDocument(); expect(screen.queryByText(/Reserved experiment/)).not.toBeInTheDocument();
    mounted.rerender(<NativeExperimentControls api={a} browser={false} />); expect(screen.queryByRole("heading", { name: "Restricted control observed" })).not.toBeInTheDocument();
  });
  it("late action reply after unmount leaves original unresolved request for explicit reconciliation", async () => {
    const a = api(), user = userEvent.setup(), pending = deferred<NativeExperimentView>(); uuidSequence(id(3)); a.getNativeExperimentStatus.mockResolvedValue(view()); a.runExperimentPositiveControl.mockReturnValue(pending.promise);
    const mounted = render(<NativeExperimentControls api={a} browser={false} />); await user.click(status()); await user.click(positive()); mounted.unmount();
    await act(async () => pending.resolve(view("positiveObserved", 7)));
    render(<NativeExperimentControls api={a} browser={false} />); expect(screen.queryByRole("heading", { name: /Positive control observed/ })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Retry original positive control" })).toBeDisabled();
    await user.click(screen.getByText("Retained original requests")); expect(screen.getByText(/outcome unresolved/)).toBeInTheDocument();
  });
  it("confirmed absence after a known owner preserves historical display and never permits revival", async () => {
    const a = api(), user = userEvent.setup(); a.getNativeExperimentStatus.mockResolvedValueOnce(view()).mockResolvedValueOnce(null).mockResolvedValueOnce({ ...view(), revision: 6 });
    render(<NativeExperimentControls api={a} browser={false} />); await user.click(status()); await user.click(status()); expect(positive()).toBeDisabled(); expect(stop()).toBeDisabled();
    await user.click(status()); expect(screen.getByText(/previous live owner is unavailable/)).toBeInTheDocument(); expect(positive()).toBeDisabled();
    expect(screen.getByRole("heading", { name: /Preparation observed/ })).toBeInTheDocument();
  });
  it("a newer saved receipt invalidates older live eligibility and an old live reply cannot restore it", async () => {
    const a = api(), user = userEvent.setup(); const newer = history(view()); newer.evidence.preparation = stage(6, "reconciliationRequired", 15);
    a.getNativeExperimentStatus.mockResolvedValue(view()); a.getNativeExperimentHistory.mockResolvedValue(newer);
    render(<NativeExperimentControls api={a} browser={false} />); await user.click(status()); expect(positive()).toBeEnabled();
    await user.click(saved()); expect(positive()).toBeDisabled(); await user.click(status()); expect(positive()).toBeDisabled(); expect(stop()).toBeEnabled();
    const panel = screen.getByRole("region", { name: "Native experiment controls" }); expect(within(panel).getByText("Reconciliation required · saved revision 6")).toBeInTheDocument();
  });
  it("failed history read preserves the previous authenticated reservation and source digest", async () => {
    const a = api(), user = userEvent.setup(); a.getNativeExperimentHistory.mockResolvedValueOnce(history(view())).mockRejectedValue("private raw failure");
    render(<NativeExperimentControls api={a} browser={false} />); await user.click(saved()); await user.click(saved());
    expect(screen.getByRole("alert")).toHaveTextContent("Saved history could not be verified"); expect(screen.getByText(id(51))).toBeInTheDocument();
    expect(screen.queryByText("private raw failure")).not.toBeInTheDocument(); expect(positive()).toBeDisabled();
  });
  it("an in-flight status read cannot leave eligibility fresh after a later failed mutation reply", async () => {
    const a = api(), user = userEvent.setup(), action = deferred<NativeExperimentView>(); uuidSequence(id(3)); a.getNativeExperimentStatus.mockResolvedValue(view()); a.runExperimentPositiveControl.mockReturnValue(action.promise);
    render(<NativeExperimentControls api={a} browser={false} />); await user.click(status()); await user.click(positive()); await user.click(status());
    await act(async () => action.reject("lost")); expect(screen.getByRole("button", { name: "Retry original positive control" })).toBeDisabled();
    await user.click(status()); expect(screen.getByRole("button", { name: "Retry original positive control" })).toBeEnabled();
  });
  it("current command IDs and requests survive repeated reads without generating another stage request", async () => {
    const a = api(), user = userEvent.setup(); const random = uuidSequence(id(3)); a.getNativeExperimentStatus.mockResolvedValueOnce(view()).mockResolvedValue(view("positiveObserved", 7));
    render(<NativeExperimentControls api={a} browser={false} />); await user.click(status()); await user.click(positive());
    for (let i = 0; i < 8; i++) await user.click(status());
    await waitFor(() => expect(screen.getByRole("heading", { name: /Positive control observed/ })).toBeInTheDocument());
    expect(a.runExperimentPositiveControl).toHaveBeenCalledTimes(1); expect(a.runExperimentRestrictedCanary).not.toHaveBeenCalled(); expect(random).toHaveBeenCalledTimes(1);
  });
});
