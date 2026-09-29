import { chooseApplicationMenu } from "./app-test-navigation";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, it, expect, vi } from "vitest";
import { App } from "./App";
import { createDemoApi } from "./demo";
import { page, projectId, projectRevision } from "./skills-hub-test-fixtures";
describe("Skills Hub application placement", () => {
  it("opens real registry controls without any team and reads only explicitly", async () => {
    const api = createDemoApi();
    Object.defineProperty(api, "transport", { value: "native" });
    const snapshot = await api.getSnapshot();
    api.getSnapshot = vi.fn(async () => ({
      ...snapshot,
      revision: projectRevision,
      project: {
        id: projectId,
        name: "Skills project",
        rootPath: "/fixture",
        createdAt: "2026-09-17T00:00:00Z",
      },
      team: null,
    }));
    api.getSkills = vi.fn().mockResolvedValue(page());
    api.reserveLearningRead = vi.fn();
    api.stageLearningProposal = vi.fn();
    render(<App initialView="workspace" api={api} />);
    await screen.findByRole("heading", { name: "Selected conversation team" });
    chooseApplicationMenu("Settings");
    fireEvent.click(within(screen.getByRole("region", { name: "Workbench settings" })).getByRole("button", { name: "Skills Hub" }));
    expect(
      screen.getByRole("heading", { name: "Skills Hub" }),
    ).toBeInTheDocument();
    expect(api.getSkills).not.toHaveBeenCalled();
    expect(screen.getByRole("heading", { name: "Learning proposals" })).toBeInTheDocument();
    expect(api.reserveLearningRead).not.toHaveBeenCalled();
    expect(api.stageLearningProposal).not.toHaveBeenCalled();
    fireEvent.click(
      screen.getByRole("button", { name: "Refresh saved skills" }),
    );
    await waitFor(() =>
      expect(api.getSkills).toHaveBeenCalledWith({
        scope: {
          expectedProjectId: projectId,
          expectedProjectRevision: projectRevision,
        },
        expectedRegistryRevision: null,
        after: 0,
        limit: 16,
      }),
    );
    expect(await screen.findByRole("region", { name: "Saved skills" })).toBeVisible();
  });
  it("keeps browser Skills route explicit and inert", async () => {
    const api = createDemoApi();
    render(<App initialView="workspace" api={api} />);
    fireEvent.click(
      await screen.findByRole("button", { name: "Use an example project" }),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "Create simulation project" }),
    );
    await screen.findByRole("textbox", { name: "Team objective" });
    chooseApplicationMenu("Settings");
    fireEvent.click(within(screen.getByRole("region", { name: "Workbench settings" })).getByRole("button", { name: "Skills Hub" }));
    expect(
      screen.getByRole("button", { name: "Refresh saved skills" }),
    ).toBeDisabled();
    expect(screen.getByRole("button", { name: "New learning proposal" })).toBeDisabled();
    expect(
      screen.getByText(/Browser preview does not import/),
    ).toBeInTheDocument();
  });
});
