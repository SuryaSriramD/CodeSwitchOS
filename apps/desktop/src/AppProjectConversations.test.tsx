import { chooseApplicationMenu } from "./app-test-navigation";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { App } from "./App";
import { createDemoApi } from "./demo";
import { catalog, PROJECT } from "./project-conversations-test-fixtures";

describe("conversation application placement", () => {
  it("passes the current project revision into Plan review without creating a team", async () => {
    const api = createDemoApi();
    const snapshot = await api.createProject({ name: "Conversation project", rootPath: "/tmp/conversation-project" }, 0);
    snapshot.project!.id = PROJECT;
    Object.defineProperty(api, "transport", { value: "native" });
    api.getSnapshot = vi.fn().mockResolvedValue(snapshot);
    api.getProductionPlan = vi.fn().mockResolvedValue({ projectId: PROJECT, selection: null, team: null,
      executionEligible: false, executionDetail: "Unavailable" });
    api.getConversationCatalog = vi.fn().mockResolvedValue(catalog({ projectRevision: snapshot.revision,
      revision: 0, selectionRevision: 0, selectedConversationId: null, conversations: [] }));
    api.changeConversation = vi.fn(); api.createProductionTeam = vi.fn();
    render(<App initialView="workspace" api={api} />);
    chooseApplicationMenu("Settings");
    await userEvent.click(within(screen.getByRole("region", { name: "Workbench settings" })).getByRole("button", { name: "Workspace tools" }));
    const tools = await screen.findByRole("region", { name: "Workspace tools directory" });
    await userEvent.click(within(tools).getByRole("button", { name: /^Plan review/ }));
    const panel = await screen.findByRole("region", { name: "Project conversations" });
    expect(await within(panel).findByText("No saved conversations yet.")).toBeInTheDocument();
    expect(api.getConversationCatalog).toHaveBeenCalledWith({ expectedProjectId: PROJECT, expectedProjectRevision: snapshot.revision });
    expect(api.changeConversation).not.toHaveBeenCalled(); expect(api.createProductionTeam).not.toHaveBeenCalled();
  });
  it("keeps conversation capability absent in the browser Plan review", async () => {
    const api = createDemoApi();
    await api.createProject({ name: "Preview", rootPath: "/tmp/preview" }, 0);
    const change = vi.spyOn(api, "changeConversation");
    render(<App initialView="workspace" api={api} />);
    chooseApplicationMenu("Settings");
    await userEvent.click(within(screen.getByRole("region", { name: "Workbench settings" })).getByRole("button", { name: "Workspace tools" }));
    const tools = await screen.findByRole("region", { name: "Workspace tools directory" });
    await userEvent.click(within(tools).getByRole("button", { name: /^Plan review/ }));
    expect(screen.getByText(/Saved conversations require the desktop app/)).toBeInTheDocument();
    expect(change).not.toHaveBeenCalled();
  });
});
