import { chooseApplicationMenu, returnToConversation } from "./app-test-navigation";
import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { WorkspaceTools } from "./WorkspaceTools";
import { App } from "./App";
import { createDemoApi } from "./demo";

describe("workspace tools navigation", () => {
  it("filters tools locally, navigates to the selected tool, and clears an empty result", () => {
    const navigate = vi.fn();
    render(<WorkspaceTools onNavigate={navigate} />);
    const search = screen.getByRole("textbox", { name: "Find a workspace tool" });
    fireEvent.change(search, { target: { value: "patch" } });
    expect(screen.queryByRole("button", { name: /Skills Hub/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Changes/ }));
    expect(navigate).toHaveBeenCalledExactlyOnceWith("project-diff");
    fireEvent.change(search, { target: { value: "nothing matches this" } });
    expect(screen.getByRole("status")).toHaveTextContent("No matching tools");
    fireEvent.click(screen.getByRole("button", { name: "Clear tool search" }));
    expect(screen.getByRole("button", { name: /Skills Hub/ })).toBeVisible();
    expect(search).toHaveFocus();
    fireEvent.change(search, { target: { value: "providers" } });
    expect(screen.getByRole("button", { name: /Connections/ })).toBeVisible();
  });

  it("keeps an unsent conversation while browsing tools and opening Changes", async () => {
    const api = createDemoApi();
    await api.createProject({ name: "UI review", rootPath: "/tmp/ui-review" }, 0);
    render(<App api={api} />);
    const input = await screen.findByRole("textbox", { name: "Message Codex" });
    fireEvent.change(input, { target: { value: "Keep my draft" } });
    screen.getByRole("main").scrollTop = 320;
    chooseApplicationMenu("Settings");
    fireEvent.click(within(screen.getByRole("region", { name: "Workbench settings" })).getByRole("button", { name: "Workspace tools" }));
    expect(screen.getByRole("main").scrollTop).toBe(0);
    expect(screen.getByRole("main")).toHaveFocus();
    const directory = screen.getByRole("region", { name: "Workspace tools directory" });
    fireEvent.click(within(directory).getByRole("button", { name: /Changes/ }));
    expect(screen.getByRole("heading", { name: "Changes", level: 1 })).toBeVisible();
    returnToConversation();
    expect(screen.getByRole("textbox", { name: "Message Codex" })).toHaveValue("Keep my draft");
  });
});
