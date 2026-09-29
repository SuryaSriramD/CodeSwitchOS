import { showProjectSidebar } from "./app-test-navigation";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { App } from "./App";
import { createDemoApi } from "./demo";
import { directChatFixture } from "./direct-chat-test-fixtures";
import type { DirectChatStatus } from "./direct-chat-api";

async function setup() {
  const api = createDemoApi();
  const snapshot = await api.createProject({ name: "Direct chat project", rootPath: "/tmp/direct-chat-shell" }, 0);
  const project = { ...snapshot.project!, id: crypto.randomUUID() };
  Object.defineProperty(api, "transport", { value: "native" });
  api.getSnapshot = vi.fn(async () => ({ ...snapshot, project }));
  api.getProjectCatalog = vi.fn(async () => ({ revision: 1, projectRevision: snapshot.revision,
    selectedProjectId: project.id, projects: [project], limit: 64 as const, executionAvailable: false as const }));
  const plan = vi.spyOn(api, "getProductionPlan");
  const team = vi.spyOn(api, "createProductionTeam");
  const proposal = vi.spyOn(api, "proposeDemoPlan");
  const chat = directChatFixture();
  render(<App api={api} directChatApi={chat.api} />);
  const input = await screen.findByRole("textbox", { name: "Message Codex" });
  await screen.findByText("Enter to send · Shift + Enter for a new line");
  return { api, chat, input, plan, team, proposal };
}

describe("direct conversation application flow", () => {
  it("resolves a saved chat title in Code-only from the scoped summary without starting provider status", async () => {
    const api = createDemoApi();
    const snapshot = await api.createProject({ name: "Saved editor project", rootPath: "/tmp/saved-editor-project" }, 0);
    const chat = directChatFixture(), conversationId = crypto.randomUUID();
    const conversation = { id: conversationId, projectId: snapshot.project!.id, title: "Continue the saved refactor", updatedAt: 1, turns: [] };
    chat.conversations.push(conversation);
    chat.api.catalogue = vi.fn(async () => ({ conversations: [{ ...conversation, needsAttention: false }], nextCursor: null }));
    localStorage.setItem("codeswitchos.direct-conversation-selection.v1", JSON.stringify({ [snapshot.project!.id]: conversationId }));
    localStorage.setItem("codeswitchos.workbench.layout.v2", JSON.stringify({ selected: null, sidebarOpen: true, editorLayout: "code" }));
    render(<App api={api} directChatApi={chat.api} />);
    await waitFor(() => expect(screen.getByRole("navigation", { name: "Workspace panels" }).closest("header")).toHaveTextContent("Continue the saved refactor"));
    expect(chat.api.catalogue).toHaveBeenCalledWith({ projectIds: [snapshot.project!.id], conversationId, limit: 1 });
    expect(chat.api.status).not.toHaveBeenCalled();
    expect(chat.api.send).not.toHaveBeenCalled();
  });

  it("sends a normal message immediately without creating or reviewing a team", async () => {
    const f = await setup();
    fireEvent.change(f.input, { target: { value: "Explain the entry point" } });
    fireEvent.click(screen.getByRole("button", { name: "Send message" }));
    await waitFor(() => expect(f.chat.api.send).toHaveBeenCalledOnce());
    expect(f.chat.api.send).toHaveBeenCalledWith(expect.objectContaining({ prompt: "Explain the entry point", conversationId: null }));
    expect(await screen.findByText("Synthetic response for the shell test.")).toBeVisible();
    expect(f.plan).not.toHaveBeenCalled();
    expect(f.team).not.toHaveBeenCalled();
    expect(f.proposal).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Review draft" })).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Plan review" })).not.toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("continues the same chat and reopens it from the project sidebar", async () => {
    const f = await setup();
    fireEvent.change(f.input, { target: { value: "Find the entry point" } });
    fireEvent.click(screen.getByRole("button", { name: "Send message" }));
    await screen.findByText("Synthetic response for the shell test.");
    const first = f.chat.conversations[0].id;
    fireEvent.change(screen.getByRole("textbox", { name: "Message Codex" }), { target: { value: "Now explain its imports" } });
    fireEvent.click(screen.getByRole("button", { name: "Send message" }));
    await waitFor(() => expect(f.chat.api.send).toHaveBeenCalledTimes(2));
    expect(f.chat.api.send).toHaveBeenLastCalledWith(expect.objectContaining({ conversationId: first, prompt: "Now explain its imports" }));
    const sidebar = screen.getByRole("navigation", { name: "Projects and conversations" });
    fireEvent.click(within(sidebar).getByRole("button", { name: "New chat" }));
    expect(screen.getByRole("textbox", { name: "Message Codex" })).toHaveValue("");
    showProjectSidebar();
    fireEvent.click(within(sidebar).getByRole("button", { name: "Find the entry point" }));
    await waitFor(() => expect(screen.getAllByRole("article", { name: "Your message" })).toHaveLength(2));
    expect(f.chat.api.send).toHaveBeenCalledTimes(2);
  });

  it("keeps drafts while opening workspace panels and hides legacy setup from the primary flow", async () => {
    const f = await setup();
    fireEvent.change(f.input, { target: { value: "Keep my unfinished question" } });
    for (const name of ["Agents", "Context", "Changes"]) {
      fireEvent.click(screen.getByRole("button", { name }));
      expect(f.input).toBeVisible();
      expect(f.input).toHaveValue("Keep my unfinished question");
    }
    expect(screen.queryByRole("button", { name: "Try Codex demo" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Open Plan review" })).not.toBeInTheDocument();
    expect(f.plan).not.toHaveBeenCalled();
    expect(f.team).not.toHaveBeenCalled();
  });

  it("records a late send receipt without navigating away from Projects", async () => {
    const f = await setup();
    const send = vi.mocked(f.chat.api.send), originalSend = send.getMockImplementation()!;
    let resolve!: (value: DirectChatStatus) => void;
    send.mockReturnValueOnce(new Promise<DirectChatStatus>(done => { resolve = done; }));
    fireEvent.change(f.input, { target: { value: "Inspect the routing" } });
    fireEvent.click(screen.getByRole("button", { name: "Send message" }));
    await waitFor(() => expect(send).toHaveBeenCalledOnce());
    fireEvent.click(screen.getByRole("button", { name: "Choose project" }));
    fireEvent.click(await screen.findByRole("button", { name: "Manage projects & imports" }));
    expect(await screen.findByRole("heading", { name: "Projects" })).toBeVisible();
    await act(async () => resolve(await originalSend(send.mock.calls[0][0])));
    expect(screen.getByRole("heading", { name: "Projects" })).toBeVisible();
    expect(f.input).not.toBeVisible();
    const sidebar = screen.getByRole("navigation", { name: "Projects and conversations" });
    fireEvent.click(await within(sidebar).findByRole("button", { name: "Inspect the routing" }));
    expect(await screen.findByText("Synthetic response for the shell test.")).toBeVisible();
    expect(send).toHaveBeenCalledOnce();
  });
});
