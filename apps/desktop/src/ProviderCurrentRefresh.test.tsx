import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import type { CoordinatorApi, ProviderCurrentApi, ProviderCurrentInspectionView } from "@codeswitchos/shared";
import { createDemoApi } from "./demo";
import { ProviderCurrentRefresh } from "./ProviderCurrentRefresh";
import { ProviderInspectionOwner } from "./provider-current-owner";
const pending = (requestId: string): ProviderCurrentInspectionView => ({ requestId, returned: false, joined: false, stopped: false, revision: null, error: null, publication: null });
const joined = (requestId: string): ProviderCurrentInspectionView => ({ ...pending(requestId), returned: true, joined: true, revision: 7, publication: "native-publication" });
function fixture() {
  const api: ProviderCurrentApi = { submit: vi.fn(async id => pending(id)), status: vi.fn(async id => joined(id)), list: vi.fn(async () => []), stop: vi.fn(async () => {}), acknowledge: vi.fn(async () => {}) };
  const coordinator: CoordinatorApi = { ...createDemoApi(), transport: "native", providerCurrent: api };
  return { api, coordinator, ready: vi.fn(async () => {}) };
}
it("runs only explicit metadata inspection and refreshes current bindings after the real join reply", async () => {
  const { api, coordinator, ready } = fixture(); const user = userEvent.setup();
  render(<ProviderCurrentRefresh api={coordinator} onReady={ready} />);
  await waitFor(() => expect(api.list).toHaveBeenCalledOnce()); expect(api.submit).not.toHaveBeenCalled();
  await user.click(screen.getByRole("button", { name: "Inspect current provider state" }));
  await waitFor(() => expect(ready).toHaveBeenCalledOnce());
  const id = vi.mocked(api.submit).mock.calls[0][0];
  expect(api.status).toHaveBeenCalledWith(id);
  await user.click(screen.getByRole("button", { name: "Dismiss completed inspection" }));
  expect(api.acknowledge).toHaveBeenCalledWith(id, "native-publication"); expect(api.submit).toHaveBeenCalledOnce();
});
it("keeps the original UUID after a lost submit reply and supports independent Stop", async () => {
  const { api, coordinator, ready } = fixture(); const user = userEvent.setup();
  api.submit = vi.fn(async () => { throw new Error("lost reply"); });
  api.status = vi.fn(async id => pending(id));
  render(<ProviderCurrentRefresh api={coordinator} onReady={ready} />);
  await user.click(screen.getByRole("button", { name: "Inspect current provider state" }));
  const id = vi.mocked(api.submit).mock.calls[0][0];
  await user.click(screen.getByRole("button", { name: "Stop metadata inspection" }));
  expect(api.stop).toHaveBeenCalledWith(id);
  await waitFor(() => expect(api.status).toHaveBeenCalledWith(id));
  expect(api.submit).toHaveBeenCalledOnce(); expect(ready).not.toHaveBeenCalled();
});
it("retains original recovery ports through replacement and capability removal while submit never resolves", async () => {
  const first = fixture(); const second = fixture(); const user = userEvent.setup();
  first.api.submit = vi.fn(() => new Promise<ProviderCurrentInspectionView>(() => {}));
  first.api.status = vi.fn(async id => pending(id));
  const rendered = render(<ProviderCurrentRefresh api={first.coordinator} onReady={first.ready} />);
  await user.click(screen.getByRole("button", { name: "Inspect current provider state" }));
  const id = vi.mocked(first.api.submit).mock.calls[0][0];
  await waitFor(() => expect(first.api.status).toHaveBeenCalledWith(id));
  rendered.rerender(<ProviderCurrentRefresh api={second.coordinator} onReady={second.ready} />);
  await user.click(screen.getByRole("button", { name: "Stop metadata inspection" }));
  expect(first.api.stop).toHaveBeenCalledWith(id); expect(second.api.stop).not.toHaveBeenCalled();
  second.coordinator.providerCurrent = undefined;
  rendered.rerender(<ProviderCurrentRefresh api={second.coordinator} onReady={second.ready} />);
  rendered.unmount();
  render(<ProviderCurrentRefresh api={second.coordinator} onReady={second.ready} />);
  await user.click(screen.getByRole("button", { name: "Stop metadata inspection" }));
  expect(first.api.stop).toHaveBeenCalledTimes(2); expect(second.api.submit).not.toHaveBeenCalled();
  expect(first.ready).not.toHaveBeenCalled(); expect(second.ready).not.toHaveBeenCalled();
});
it("independent status completes an original even if its submit promise never resolves", async () => {
  const { api, coordinator, ready } = fixture(); const user = userEvent.setup();
  api.submit = vi.fn(() => new Promise<ProviderCurrentInspectionView>(() => {}));
  render(<ProviderCurrentRefresh api={coordinator} onReady={ready} />);
  await user.click(screen.getByRole("button", { name: "Inspect current provider state" }));
  await waitFor(() => expect(ready).toHaveBeenCalledOnce());
  const id = vi.mocked(api.submit).mock.calls[0][0];
  await user.click(screen.getByRole("button", { name: "Dismiss completed inspection" }));
  expect(api.acknowledge).toHaveBeenCalledWith(id, "native-publication"); expect(api.submit).toHaveBeenCalledOnce();
});
it("rejects crossed original replies without accepting current readiness", async () => {
  const { api, coordinator, ready } = fixture(); const user = userEvent.setup();
  api.submit = vi.fn(async () => joined("another-original")); api.status = vi.fn(async () => joined("another-original"));
  render(<ProviderCurrentRefresh api={coordinator} onReady={ready} />);
  await user.click(screen.getByRole("button", { name: "Inspect current provider state" }));
  await screen.findByText("Native inspection reply does not match its original request."); expect(ready).not.toHaveBeenCalled();
});
it("retains a completed original across lost acknowledgment and never reruns it", async () => {
  const { api, coordinator, ready } = fixture(); const user = userEvent.setup();
  api.list = vi.fn(async () => [joined("retained-original")]);
  api.acknowledge = vi.fn().mockRejectedValueOnce(new Error("lost acknowledgment")).mockResolvedValue(undefined);
  render(<ProviderCurrentRefresh api={coordinator} onReady={ready} />);
  await user.click(await screen.findByRole("button", { name: "Inspect retained request retained-original" }));
  await user.click(await screen.findByRole("button", { name: "Dismiss completed inspection" }));
  await screen.findByText("lost acknowledgment");
  await user.click(screen.getByRole("button", { name: "Dismiss completed inspection" }));
  expect(api.acknowledge).toHaveBeenNthCalledWith(1, "retained-original", "native-publication");
  expect(api.acknowledge).toHaveBeenNthCalledWith(2, "retained-original", "native-publication");
  expect(api.submit).not.toHaveBeenCalled();
});

it.each(["submit", "status"] as const)("replays an early requested Stop only for the same original after %s proves admission", async proof => {
  const { api, coordinator } = fixture();
  let submitReply!: (value: ProviderCurrentInspectionView) => void;
  let statusReply!: (value: ProviderCurrentInspectionView) => void;
  api.submit = vi.fn(() => new Promise<ProviderCurrentInspectionView>(resolve => { submitReply = resolve; }));
  api.status = vi.fn(() => new Promise<ProviderCurrentInspectionView>(resolve => { statusReply = resolve; }));
  api.stop = vi.fn().mockRejectedValueOnce(new Error("original not yet admitted")).mockResolvedValue(undefined);
  const owner = new ProviderInspectionOwner(coordinator);
  owner.start(coordinator);
  const id = owner.task!.id;
  // start retains the UUID synchronously; submit has not reached native yet.
  const stopped = owner.stop();
  expect(api.submit).not.toHaveBeenCalled();
  await stopped;
  expect(api.stop).toHaveBeenCalledTimes(1);
  (proof === "submit" ? submitReply : statusReply)(pending(id));
  await waitFor(() => expect(api.stop).toHaveBeenCalledTimes(2));
  expect(api.stop).toHaveBeenNthCalledWith(1, id);
  expect(api.stop).toHaveBeenNthCalledWith(2, id);
  expect(api.submit).toHaveBeenCalledOnce();
  expect(owner.task!.view?.stopped).toBe(true);
  submitReply(joined(id)); statusReply(joined(id));
  await waitFor(() => expect(owner.task!.view?.joined).toBe(true));
  expect(api.stop).toHaveBeenCalledTimes(2);
  expect(owner.task!.view?.stopped).toBe(true);
});
