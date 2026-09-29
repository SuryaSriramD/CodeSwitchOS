import { chooseApplicationMenu } from "./app-test-navigation";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, it, expect, vi } from "vitest";
import { App } from "./App";
import { createDemoApi } from "./demo";
import { inputs, project } from "./integration-candidates-test-fixtures";

describe("candidate placement beside the original project diff", () => {
  it("offers explicit candidate inputs without an automatic candidate read", async () => {
    const api = createDemoApi();
    Object.defineProperty(api, "transport", { value: "native" });
    const snapshot = await api.getSnapshot();
    api.getSnapshot = vi.fn(async () => ({ ...snapshot, revision: 1, project: { id: project, name: "Candidate project", rootPath: "/fixture", createdAt: "2026-09-17T00:00:00Z" }, team: null }));
    api.getIntegrationCandidateInputs = vi.fn().mockResolvedValue(inputs());
    render(<App initialView="workspace" api={api} />);
    await screen.findByRole("heading", { name: "Selected conversation team" });
    chooseApplicationMenu("Settings");
    fireEvent.click(within(screen.getByRole("region", { name: "Workbench settings" })).getByRole("button", { name: "Workspace tools" }));
    const tools = await screen.findByRole("region", { name: "Workspace tools directory" });
    fireEvent.click(within(tools).getByRole("button", { name: /^Changes/ }));
    expect(screen.getByRole("heading", { name: "Integration candidates" })).toBeInTheDocument();
    expect(api.getIntegrationCandidateInputs).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Refresh candidate inputs" }));
    await waitFor(() => expect(api.getIntegrationCandidateInputs).toHaveBeenCalledWith({ expectedProjectId: project }));
    expect(screen.getByRole("button", { name: "Create candidate from selected versions" })).toBeDisabled();
  });
});
