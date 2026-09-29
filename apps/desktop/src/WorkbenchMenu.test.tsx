import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { WorkbenchMenu } from "./WorkbenchMenu";
import { WorkspaceHeader } from "./WorkspaceHeader";
describe("Codex shell navigation controls", () => {
  it("navigates the application menu by keyboard and returns focus after selecting", () => {
    const select = vi.fn();
    render(<WorkbenchMenu onSelect={select} />);
    fireEvent.click(screen.getByRole("button", { name: "Application menu" }));
    expect(screen.getByRole("menuitem", { name: "Settings" })).toHaveFocus();
    fireEvent.keyDown(screen.getByRole("menu"), { key: "End" });
    expect(screen.getByRole("menuitem", { name: "Extensions" })).toHaveFocus();
    fireEvent.click(screen.getByRole("menuitem", { name: "Extensions" }));
    expect(select).toHaveBeenCalledWith("extensions");
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Application menu" })).toHaveFocus();
    fireEvent.keyDown(screen.getByRole("button", { name: "Application menu" }), { key: "ArrowDown" });
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Application menu" })).toHaveFocus();
  });
  it("exposes one compact header with accessible panel controls", () => {
    const tools = vi.fn(), code = vi.fn(), toggle = vi.fn();
    render(<WorkspaceHeader title="Fix the parser" subtitle="CodeSwitchOS" sidebarOpen={false} onToggleSidebar={toggle}
      activeTool="agents" editorLayout="chat" onCode={code} onTool={tools} />);
    fireEvent.click(screen.getByRole("button", { name: "Show project sidebar" }));
    expect(toggle).toHaveBeenCalledOnce();
    expect(screen.getByRole("button", { name: "Agents" })).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(screen.getByRole("button", { name: "Changes" }));
    expect(tools).toHaveBeenCalledWith("source-control");
    fireEvent.click(screen.getByRole("button", { name: "Code" }));
    expect(code).toHaveBeenCalledOnce();
    expect(screen.getByText("Fix the parser")).toBeVisible();
  });
});
