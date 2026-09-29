import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { ScmDiff, ScmStatus } from "@codeswitchos/shared";
import { App } from "./App";
import { directChatFixture } from "./direct-chat-test-fixtures";
import { createDemoApi } from "./demo";
import { chooseApplicationMenu, showProjectSidebar } from "./app-test-navigation";
import wire from "./__fixtures__/source-control-desktop-wire.json";

async function fixture() {
  const api = createDemoApi();
  await api.createProject({ name: "Workbench project", rootPath: "/tmp/workbench-preview" }, 0);
  const rendered = render(<App directChatApi={directChatFixture().api} api={api} />);
  const draft = await screen.findByRole("textbox", { name: "Message Codex" });
  fireEvent.change(draft, { target: { value: "Keep this unfinished task while I review changes" } });
  return { api, draft, rendered };
}

describe("Codex-style conversation workbench", () => {
  it("sends a new conversation to the working copy selected in Changes", async () => {
    const demo = createDemoApi();
    const snapshot = await demo.createProject({ name: "Selected copy", rootPath: "/tmp/selected-copy" }, 0);
    const peer = { ...wire.status.workingCopies[0], id: "b".repeat(64), kind: "agent" as const,
      workingCopyId: "agent:peer-selection", name: "Parallel result", path: "/tmp/selected-copy-peer" };
    const api = { ...demo, transport: "native" as const,
      getSourceControlStatus: vi.fn(async (request: { repositoryId?: string | null }) => ({
        ...wire.status, projectId: snapshot.project!.id, projectRevision: snapshot.revision,
        repositoryId: request.repositoryId && request.repositoryId !== "original" ? request.repositoryId : wire.status.repositoryId,
        workingCopies: [...wire.status.workingCopies, peer],
      } as ScmStatus)) };
    const chat = directChatFixture();
    render(<App api={api} directChatApi={chat.api} />);
    const draft = await screen.findByRole("textbox", { name: "Message Codex" });
    fireEvent.click(screen.getByRole("button", { name: "Changes" }));
    const copies = await screen.findByRole("combobox", { name: "Working copy" });
    await waitFor(() => expect(copies).toBeEnabled());
    fireEvent.change(copies, { target: { value: peer.id } });
    fireEvent.change(draft, { target: { value: "Inspect this parallel result" } });
    fireEvent.click(screen.getByRole("button", { name: "Send message" }));
    await waitFor(() => expect(chat.api.send).toHaveBeenCalledWith(expect.objectContaining({
      projectId: snapshot.project!.id, conversationId: null, workingCopyId: peer.workingCopyId,
    })));
  });

  it("keeps the single header and project sidebar free of duplicate global navigation", async () => {
    const { draft } = await fixture();
    expect(screen.queryByRole("navigation", { name: "Workspace activities" })).not.toBeInTheDocument();
    const panels = screen.getByRole("navigation", { name: "Workspace panels" });
    expect(within(panels).getAllByRole("button").map(button => button.getAttribute("aria-label"))).toEqual(["Code", "Changes", "Agents", "Context"]);
    const sidebar = screen.getByRole("complementary", { name: "Main navigation" });
    expect(within(sidebar).getByRole("button", { name: "New chat" })).toBeVisible();
    const appNavigation = screen.getByRole("navigation", { name: "Application navigation" });
    expect(within(appNavigation).getByRole("button", { name: "Application menu" })).toBeVisible();
    expect(within(sidebar).queryByRole("button", { name: "Application menu" })).not.toBeInTheDocument();
    expect(within(sidebar).queryByRole("button", { name: "Changes" })).not.toBeInTheDocument();
    for (const name of ["Changes", "Agents", "Context"]) {
      fireEvent.click(within(panels).getByRole("button", { name }));
      expect(within(panels).getByRole("button", { name })).toHaveAttribute("aria-pressed", "true");
      expect(draft).toBeVisible();
      expect(draft).toHaveValue("Keep this unfinished task while I review changes");
    }
    chooseApplicationMenu("Settings");
    expect(screen.getByRole("region", { name: "Workbench settings" })).toBeVisible();
    fireEvent.change(screen.getByRole("combobox", { name: "Appearance" }), { target: { value: "dark" } });
    expect(document.documentElement).toHaveAttribute("data-theme", "dark");
    expect(screen.getByRole("textbox", { name: "Message Codex" })).toBe(draft);
    expect(draft).toHaveValue("Keep this unfinished task while I review changes");
    fireEvent.change(screen.getByRole("combobox", { name: "Appearance" }), { target: { value: "system" } });
  });

  it("keeps app navigation keyboard accessible with the project sidebar closed", async () => {
    const { draft } = await fixture();
    fireEvent.click(screen.getByRole("button", { name: "Hide project sidebar" }));
    const navigation = screen.getByRole("navigation", { name: "Application navigation" });
    const chats = within(navigation).getByRole("button", { name: "Chats" });
    chats.focus();
    fireEvent.keyDown(chats, { key: "ArrowDown" });
    const projects = within(navigation).getByRole("button", { name: "Project library" });
    expect(projects).toHaveFocus();
    fireEvent.click(projects);
    expect(projects).toHaveAttribute("aria-current", "page");
    fireEvent.click(chats);
    expect(draft).toBeVisible();
    expect(draft).toHaveValue("Keep this unfinished task while I review changes");
    fireEvent.click(within(navigation).getByRole("button", { name: "Application menu" }));
    const menu = screen.getByRole("menu", { name: "Application" });
    fireEvent.keyDown(menu, { key: "Escape" });
    expect(within(navigation).getByRole("button", { name: "Application menu" })).toHaveFocus();
  });

  it("keeps conversation owners alive across Chat, Split and Code-only layouts", async () => {
    const { draft } = await fixture();
    fireEvent.click(within(screen.getByRole("navigation", { name: "Workspace panels" })).getByRole("button", { name: "Code" }));
    expect(draft).toBeVisible();
    const layouts = screen.getByRole("group", { name: "Workspace layout" });
    fireEvent.click(within(layouts).getByRole("button", { name: "Code" }));
    expect(draft).not.toBeVisible();
    fireEvent.click(within(layouts).getByRole("button", { name: "Split" }));
    expect(draft).toBeVisible();
    fireEvent.click(within(layouts).getByRole("button", { name: "Chat" }));
    expect(draft).toHaveValue("Keep this unfinished task while I review changes");
  });

  it("collapses the project sidebar independently of tools and persists both widths", async () => {
    const { api, draft, rendered } = await fixture();
    fireEvent.keyDown(screen.getByRole("separator", { name: "Sidebar width" }), { key: "End" });
    fireEvent.click(screen.getByRole("button", { name: "Changes" }));
    fireEvent.keyDown(screen.getByRole("separator", { name: "Tool panel width" }), { key: "End" });
    showProjectSidebar();
    fireEvent.click(screen.getByRole("button", { name: "Hide project sidebar" }));
    expect(screen.getByRole("complementary", { name: "Workspace tool" })).toBeVisible();
    expect(draft).toBeVisible();
    rendered.unmount(); render(<App directChatApi={directChatFixture().api} api={api} />);
    await screen.findByRole("textbox", { name: "Message Codex" });
    expect(screen.getByRole("button", { name: "Changes" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("separator", { name: "Tool panel width" })).toHaveAttribute("aria-valuenow", "680");
    showProjectSidebar();
    expect(screen.getByRole("separator", { name: "Sidebar width" })).toHaveAttribute("aria-valuenow", "400");
  });

  it("closes the narrow Settings drawer when opening the Codex demo and retains the draft", async () => {
    const originalWidth = window.innerWidth;
    Object.defineProperty(window, "innerWidth", { configurable: true, value: 900 });
    try {
      const demo = createDemoApi();
      await demo.createProject({ name: "Narrow demo fixture", rootPath: "/tmp/narrow-demo-fixture" }, 0);
      render(<App directChatApi={directChatFixture().api} api={{ ...demo, transport: "native" }} />);
      const draft = await screen.findByRole("textbox", { name: "Message Codex" });
      fireEvent.change(draft, { target: { value: "Keep this task while opening the demo" } });
      chooseApplicationMenu("Settings");
      const tool = screen.getByRole("complementary", { name: "Workspace tool" });
      fireEvent.click(within(tool).getByRole("button", { name: "Codex demo" }));
      expect(await screen.findByRole("region", { name: "Live Codex demo" })).toBeVisible();
      expect(tool).not.toBeVisible();
      expect(screen.queryByRole("button", { name: "Close tool drawer" })).not.toBeInTheDocument();
      expect(screen.getByRole("main")).toHaveFocus();
      fireEvent.click(screen.getByRole("button", { name: "Back to conversation" }));
      expect(draft).toBeVisible();
      expect(draft).toHaveValue("Keep this task while opening the demo");
    } finally { Object.defineProperty(window, "innerWidth", { configurable: true, value: originalWidth }); }
  });

  it("keeps source control honest in browser preview", async () => {
    await fixture();
    fireEvent.click(screen.getByRole("button", { name: "Changes" }));
    expect(screen.getByRole("region", { name: "Project conversation" })).toBeVisible();
    expect(screen.queryByRole("button", { name: /^Commit$/ })).not.toBeInTheDocument();
  });

  it("opens a diff within Changes and restores focus when closed without hiding the chat", async () => {
    const demo = createDemoApi();
    const snapshot = await demo.createProject({ name: "Review fixture", rootPath: "/tmp/review-fixture" }, 0);
    const scope = { projectId: snapshot.project!.id, projectRevision: snapshot.revision };
    const status = { ...wire.status, ...scope } as ScmStatus;
    const diff = { ...wire.diff, ...scope } as ScmDiff;
    const readStatus = vi.fn().mockResolvedValue(status);
    const api = { ...demo, transport: "native" as const, getSourceControlStatus: readStatus,
      getSourceControlDiff: vi.fn().mockResolvedValue(diff) };
    render(<App directChatApi={directChatFixture().api} api={api} />);
    const draft = await screen.findByRole("textbox", { name: "Message Codex" });
    const sourceButton = screen.getByRole("button", { name: "Changes" });
    fireEvent.click(sourceButton);
    const file = await screen.findByRole("button", { name: "View working diff for a.txt" });
    file.focus(); fireEvent.click(file);
    const close = await screen.findByRole("button", { name: "Close diff" });
    await waitFor(() => expect(close).toHaveFocus());
    expect(sourceButton).toHaveAttribute("aria-pressed", "true");
    expect(draft).toBeVisible();
    const before = readStatus.mock.calls.length;
    fireEvent(window, new Event("focus"));
    await waitFor(() => expect(readStatus.mock.calls.length).toBeGreaterThan(before));
    fireEvent.click(close);
    expect(sourceButton).toHaveFocus();
    expect(screen.queryByRole("region", { name: "Source Control file review" })).not.toBeInTheDocument();
  });
});
