import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import { ConversationFailover } from "./ConversationFailover";
import type { FailoverPolicy } from "./direct-chat-api";

const policy: FailoverPolicy = { enabled: false, revision: 0, maxAutomaticAttempts: 1 };
const apiFor = () => ({ status: vi.fn(), prepare: vi.fn(), send: vi.fn(), stop: vi.fn(), setFailoverPolicy: vi.fn().mockResolvedValue({ ...policy, enabled: true, revision: 1 }) });

it("saves an explicit project policy with a revision and never enables it optimistically", async () => {
  const api = apiFor(), onChanged = vi.fn(); let resolve!: (value: FailoverPolicy) => void;
  api.setFailoverPolicy.mockReturnValue(new Promise<FailoverPolicy>(yes => { resolve = yes; }));
  render(<ConversationFailover api={api} projectId="project-a" policy={policy} disabled={false} onChanged={onChanged} />);
  const checkbox = screen.getByRole("checkbox", { name: "Automatic provider fallback" }); expect(checkbox).not.toBeChecked();
  await userEvent.click(checkbox); expect(checkbox).not.toBeChecked(); expect(checkbox).toBeDisabled();
  expect(api.setFailoverPolicy).toHaveBeenCalledExactlyOnceWith({ projectId: "project-a", enabled: true, expectedRevision: 0, commandId: expect.any(String) });
  await act(async () => resolve({ ...policy, enabled: true, revision: 1 })); expect(checkbox).toBeChecked(); expect(onChanged).toHaveBeenCalledOnce();
});

it("retries the identical mutation after a lost reply", async () => {
  const api = apiFor(); api.setFailoverPolicy.mockRejectedValueOnce(new Error("Policy reply lost"));
  render(<ConversationFailover api={api} projectId="project-a" policy={policy} disabled={false} onChanged={vi.fn()} />);
  await userEvent.click(screen.getByRole("checkbox")); await screen.findByText("Policy reply lost");
  expect(screen.getByRole("checkbox")).toBeDisabled(); await userEvent.click(screen.getByRole("button", { name: "Retry policy update" }));
  await waitFor(() => expect(screen.getByRole("checkbox")).toBeChecked());
  expect(api.setFailoverPolicy.mock.calls[1]).toEqual(api.setFailoverPolicy.mock.calls[0]);
});

it("does not expose a control without a saved native policy", () => {
  const api = apiFor(); render(<ConversationFailover api={api} projectId="project-a" disabled={false} onChanged={vi.fn()} />);
  expect(screen.queryByRole("checkbox")).not.toBeInTheDocument(); expect(api.setFailoverPolicy).not.toHaveBeenCalled();
});

it("does not replace a confirmed policy with a late older status snapshot", async () => {
  const api = apiFor(), props = { api, projectId: "project-a", disabled: false, onChanged: vi.fn() };
  const view = render(<ConversationFailover {...props} policy={policy} />);
  await userEvent.click(screen.getByRole("checkbox")); await waitFor(() => expect(screen.getByRole("checkbox")).toBeChecked());
  view.rerender(<ConversationFailover {...props} policy={{ ...policy }} />);
  expect(screen.getByRole("checkbox")).toBeChecked();
  view.rerender(<ConversationFailover {...props} policy={{ ...policy, revision: 2 }} />);
  expect(screen.getByRole("checkbox")).not.toBeChecked();
});

it("cannot enable unavailable fallback but can disable a previously enabled policy", async () => {
  const api = apiFor(), props = { api, projectId: "project-a", disabled: false, onChanged: vi.fn() };
  const unavailable = { ...policy, unavailableReason: "Automatic fallback is unavailable in this build." };
  const view = render(<ConversationFailover {...props} policy={unavailable} />);
  expect(screen.getByRole("checkbox")).toBeDisabled(); expect(screen.getByRole("status")).toHaveTextContent(unavailable.unavailableReason);
  view.rerender(<ConversationFailover {...props} policy={{ ...unavailable, enabled: true, revision: 1 }} />);
  expect(screen.getByRole("checkbox")).toBeEnabled();
  api.setFailoverPolicy.mockResolvedValue({ ...unavailable, revision: 2 });
  await userEvent.click(screen.getByRole("checkbox")); await waitFor(() => expect(screen.getByRole("checkbox")).not.toBeChecked());
  expect(api.setFailoverPolicy).toHaveBeenCalledWith(expect.objectContaining({ enabled: false, expectedRevision: 1 }));
});

it("refreshes a confirmed revision conflict before accepting an explicit new policy request", async () => {
  const api = apiFor(), onChanged = vi.fn(), props = { api, projectId: "project-a", disabled: false, onChanged };
  api.setFailoverPolicy.mockRejectedValueOnce("The project failover policy changed. Refresh it before saving.");
  const view = render(<ConversationFailover {...props} policy={policy} />);
  await userEvent.click(screen.getByRole("checkbox")); await screen.findByRole("button", { name: "Refresh policy" });
  expect(onChanged).toHaveBeenCalledOnce(); expect(screen.getByRole("checkbox")).toBeDisabled();
  await userEvent.click(screen.getByRole("button", { name: "Refresh policy" }));
  expect(api.setFailoverPolicy).toHaveBeenCalledOnce();
  view.rerender(<ConversationFailover {...props} policy={{ ...policy, revision: 2 }} />);
  await waitFor(() => expect(screen.getByRole("checkbox")).toBeEnabled());
  api.setFailoverPolicy.mockResolvedValue({ ...policy, enabled: true, revision: 3 });
  await userEvent.click(screen.getByRole("checkbox")); await waitFor(() => expect(screen.getByRole("checkbox")).toBeChecked());
  expect(api.setFailoverPolicy.mock.calls[1][0].expectedRevision).toBe(2);
  expect(api.setFailoverPolicy.mock.calls[1][0].commandId).not.toBe(api.setFailoverPolicy.mock.calls[0][0].commandId);
});
