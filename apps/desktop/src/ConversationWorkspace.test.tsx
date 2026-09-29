import { chooseApplicationMenu, returnToConversation, showProjectSidebar } from "./app-test-navigation";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { ConversationReceipt } from "@codeswitchos/shared";
import { App } from "./App";
import { ConversationSidebar } from "./ConversationSidebar";
import { ProjectConversations } from "./ProjectConversations";
import { conversationOwner } from "./project-conversations-owner";
import { createDemoApi } from "./demo";
import { apiFixture, catalog, deferred, FIRST, OTHER_PROJECT, PROJECT, receipt, scope, SECOND } from "./project-conversations-test-fixtures";

async function preview() {
  const api = createDemoApi();
  await api.createProject({ name: "Chat project", rootPath: "/tmp/chat-project" }, 0);
  return api;
}

async function openSavedWork() {
  showProjectSidebar();
  await screen.findByRole("button", { name: "Application menu" });
  chooseApplicationMenu("Settings");
  await userEvent.click(screen.getByText("Advanced", { selector: "summary" }));
  await userEvent.click(screen.getByRole("button", { name: "Saved team history" }));
  await screen.findByRole("region", { name: "Project conversation" });
}

describe("conversation-first workspace and retained team history", () => {
  it("keeps the project in the composer and preserves its draft when opening usage", async () => {
    render(<App api={await preview()} />);
    const input = await screen.findByRole("textbox", { name: "Message Codex" });
    expect(screen.getByRole("heading", { name: /What should we work on in Chat project/ })).toBeVisible();
    expect(screen.getByRole("button", { name: "Choose project" })).toHaveTextContent("Chat project");
    fireEvent.change(input, { target: { value: "Keep this draft while checking usage" } });
    chooseApplicationMenu("Settings");
    fireEvent.click(within(screen.getByRole("region", { name: "Workbench settings" })).getByRole("button", { name: "Usage" }));
    expect(await screen.findByRole("region", { name: "Project usage" })).toBeVisible();
    returnToConversation();
    expect(screen.getByRole("textbox", { name: "Message Codex" })).toHaveValue("Keep this draft while checking usage");
  });

  it("opens the optional saved-team preview explicitly and shows its committed plan", async () => {
    const api = await preview();
    const propose = vi.spyOn(api, "proposeDemoPlan");
    render(<App api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "New chat" }));
    expect(propose).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Draft simulated plan" })).not.toBeInTheDocument();
    await openSavedWork();
    fireEvent.change(screen.getByRole("textbox", { name: "Message your supervisor" }), { target: { value: "A newly drafted task" } });
    fireEvent.click(screen.getByRole("button", { name: "Draft simulated plan" }));
    expect(await screen.findByRole("heading", { name: "Review the assignment plan" })).toBeVisible();
    expect(screen.getByRole("article", { name: "Saved task objective" })).toHaveTextContent("A newly drafted task");
    expect(screen.getByRole("button", { name: "Confirm plan & start simulation" })).toBeEnabled();
    expect(propose).toHaveBeenCalledOnce();
  });

  it("keeps normal chats separate from saved team history and permits returning to its controls", async () => {
    const api = await preview();
    const snapshot = await api.getSnapshot();
    await api.proposeDemoPlan({ objective: "Existing saved task", supervisorProvider: "claude", workerProviders: ["claude", "codex"] }, snapshot.revision);
    render(<App api={api} />);
    await openSavedWork();
    await screen.findByRole("heading", { name: "Review the assignment plan" });
    returnToConversation();
    showProjectSidebar();
    await userEvent.click(screen.getByRole("button", { name: "New chat" }));
    const draft = await screen.findByRole("textbox", { name: "Message Codex" });
    fireEvent.change(draft, { target: { value: "A separate direct task" } });
    await userEvent.click(screen.getByRole("button", { name: "Agents" }));
    expect(draft).toHaveValue("A separate direct task");
    expect(screen.queryByRole("article", { name: "Saved task objective" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Confirm plan & start simulation" })).not.toBeInTheDocument();
    await openSavedWork();
    expect(screen.getByRole("button", { name: "Confirm plan & start simulation" })).toBeEnabled();
    expect(screen.getByRole("article", { name: "Saved task objective" })).toHaveTextContent("Existing saved task");
    returnToConversation();
    expect(screen.getByRole("textbox", { name: "Message Codex" })).toHaveValue("A separate direct task");
  });

  it("holds New chat while a previous prompt is being saved", async () => {
    const api = await preview();
    const original = api.proposeDemoPlan.bind(api), pending = deferred<Awaited<ReturnType<typeof original>>>();
    api.proposeDemoPlan = () => pending.promise;
    render(<App api={api} />);
    await openSavedWork();
    fireEvent.change(await screen.findByRole("textbox", { name: "Message your supervisor" }), { target: { value: "Pending task" } });
    fireEvent.click(screen.getByRole("button", { name: "Draft simulated plan" }));
    expect(screen.getByRole("button", { name: "New chat", hidden: true })).toBeDisabled();
    const snapshot = await api.getSnapshot();
    await act(async () => pending.resolve(await original({ objective: "Pending task", supervisorProvider: "claude", workerProviders: ["claude", "codex"] }, snapshot.revision)));
    expect(await screen.findByRole("heading", { name: "Review the assignment plan" })).toBeVisible();
    expect(screen.getByRole("button", { name: "New chat", hidden: true })).toBeEnabled();
  });

  it("starts with an empty composer and requires explicit plan approval before preview workers run", async () => {
    const api = await preview();
    const propose = vi.spyOn(api, "proposeDemoPlan");
    render(<App api={api} />);
    await openSavedWork();
    const input = await screen.findByRole("textbox", { name: "Message your supervisor" });
    expect(input).toHaveValue("");
    expect(screen.queryByRole("button", { name: "Managed workspaces" })).not.toBeInTheDocument();
    expect(screen.queryByRole("complementary", { name: "Agent team and shared context" })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Build a feature" }));
    expect(propose).not.toHaveBeenCalled();
    fireEvent.keyDown(input, { key: "Enter", metaKey: true, isComposing: true });
    expect(propose).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Draft simulated plan" }));
    await screen.findByRole("heading", { name: "Review the assignment plan" });
    expect(input).toHaveValue("");
    expect((await api.getSnapshot()).team?.workers.every(worker => worker.status === "idle")).toBe(true);
    expect(screen.getByText(/No model analyzed your message/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Confirm plan & start simulation" }));
    await screen.findByRole("button", { name: "Advance simulation" });
    expect((await api.getSnapshot()).team?.status).toBe("running");
    expect(propose).toHaveBeenCalledTimes(1);
  });

  it("retains the prompt after a failed preview request and does not invent a reply", async () => {
    const api = await preview();
    api.proposeDemoPlan = vi.fn().mockRejectedValue(new Error("Preview failed"));
    render(<App api={api} />);
    await openSavedWork();
    const input = await screen.findByRole("textbox", { name: "Message your supervisor" });
    fireEvent.change(input, { target: { value: "Fix the login bug" } });
    await userEvent.click(screen.getByRole("button", { name: "Draft simulated plan" }));
    await screen.findByText("Preview failed");
    expect(input).toHaveValue("Fix the login bug");
    expect(screen.queryByRole("article", { name: "Saved task objective" })).not.toBeInTheDocument();
  });

  it("preserves an unsent prompt while inspecting context and returning to the conversation", async () => {
    const api = await preview();
    render(<App api={api} />);
    const input = await screen.findByRole("textbox", { name: "Message Codex" });
    fireEvent.change(input, { target: { value: "Keep this unsent task" } });
    await userEvent.click(screen.getByRole("button", { name: "Context" }));
    expect(input).toBeVisible();
    expect(input).toHaveValue("Keep this unsent task");
    returnToConversation();
    expect(screen.getByRole("textbox", { name: "Message Codex" })).toHaveValue("Keep this unsent task");
  });

  it("excludes another team's evidence and unproven deliveries from the conversation", async () => {
    const api = await preview();
    const project = await api.getSnapshot();
    const saved = await api.proposeDemoPlan({ objective: "The current task", supervisorProvider: "claude", workerProviders: ["claude", "codex"] }, project.revision);
    const wrong = { ...saved.events[0], id: "wrong", teamId: "another-team", title: "Other conversation private note" };
    saved.events.push(wrong);
    saved.deliveries.push({ id: "wrong-delivery", sourceAgentId: "a", targetAgentId: "b", sourceEventId: "wrong", watermark: 1, status: "acknowledged", summary: "Other conversation shared update" });
    api.getSnapshot = vi.fn().mockResolvedValue(saved);
    render(<App api={api} />);
    await openSavedWork();
    await screen.findByRole("article", { name: "Saved task objective" });
    expect(screen.queryByText(wrong.title)).not.toBeInTheDocument();
    expect(screen.queryByText("Other conversation shared update")).not.toBeInTheDocument();
  });

  it("routes a native draft to review without creating a team or sending a model turn", async () => {
    const base = await preview(), snapshot = await base.getSnapshot();
    snapshot.project!.id = PROJECT;
    const api = apiFixture({ getSnapshot: async () => snapshot,
      getConversationCatalog: async () => catalog({ projectRevision: snapshot.revision, conversations: [], selectedConversationId: null, selectionRevision: 0 }),
      getProductionPlan: async () => ({ projectId: PROJECT, selection: null, team: null, executionEligible: false, executionDetail: "Execution unavailable" }),
      createProductionTeam: vi.fn(), changeConversation: vi.fn() });
    render(<App api={api} />);
    await openSavedWork();
    const input = await screen.findByRole("textbox", { name: "Task draft" });
    await waitFor(() => expect(input).toBeEnabled());
    fireEvent.change(input, { target: { value: "Build a search page" } });
    await userEvent.selectOptions(screen.getByRole("combobox", { name: "Supervisor" }), "codex");
    await userEvent.click(screen.getByRole("button", { name: "Review draft" }));
    expect(await screen.findByRole("textbox", { name: "Production objective" })).toHaveValue("Build a search page");
    expect(screen.getByRole("combobox", { name: "Production supervisor" })).toHaveValue("codex");
    expect(api.createProductionTeam).not.toHaveBeenCalled();
    expect(api.changeConversation).not.toHaveBeenCalled();
  });

  it("prefills a separate saved-conversation form with a valid title and never saves automatically", async () => {
    const api = apiFixture({ changeConversation: vi.fn() });
    render(<ProjectConversations api={api} projectId={PROJECT} projectRevision={7}
      initialDraft={{ id: "draft-1", objective: "Build search\nwith filters", supervisor: "codex" }} />);
    expect(await screen.findByRole("textbox", { name: "Conversation objective" })).toHaveValue("Build search\nwith filters");
    expect(screen.getByRole("textbox", { name: "Conversation title" })).toHaveValue("Build search with filters");
    expect(api.changeConversation).not.toHaveBeenCalled();
  });

  it("retains a draft and prevents submission when the project conversation limit is reached", async () => {
    const full = catalog();
    full.conversations.push(...Array.from({ length: 62 }, (_, index) => ({
      ...full.conversations[0], title: `Conversation ${index + 3}`,
      conversationId: `20000000-0000-4000-8000-${String(index + 3).padStart(12, "0")}`,
      teamId: `30000000-0000-4000-8000-${String(index + 3).padStart(12, "0")}`,
    })));
    const api = apiFixture({ getConversationCatalog: async () => full, changeConversation: vi.fn() });
    render(<ProjectConversations api={api} projectId={PROJECT} projectRevision={7}
      initialDraft={{ id: "full-project-draft", objective: "Keep this new task", supervisor: "claude" }} />);
    const input = await screen.findByRole("textbox", { name: "Conversation objective" });
    expect(screen.getByRole("button", { name: "Create conversation" })).toBeDisabled();
    expect(screen.getByText(/Your draft is still here/)).toBeInTheDocument();
    fireEvent.submit(input.closest("form")!);
    expect(input).toHaveValue("Keep this new task");
    expect(api.changeConversation).not.toHaveBeenCalled();
  });
});

describe("conversation sidebar", () => {
  it("opens the selected conversation without a write, and selects another through one retained request", async () => {
    const selected = vi.fn();
    let current = catalog();
    const change = vi.fn(async request => {
      current = catalog({ selectedConversationId: SECOND, revision: 3, selectionRevision: 3 });
      return receipt(request);
    });
    const api = apiFixture({ getConversationCatalog: async () => current, changeConversation: change });
    render(<ConversationSidebar api={api} projectId={PROJECT} projectRevision={7} onSelected={selected} onManage={vi.fn()} />);
    const first = await screen.findByRole("button", { name: "First conversation" });
    await waitFor(() => expect(first).toBeEnabled());
    await userEvent.click(first);
    expect(change).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Second conversation" }));
    await waitFor(() => expect(selected).toHaveBeenCalledTimes(2));
    expect(change).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ ...scope, expectedConversationId: FIRST,
      operation: { kind: "select", conversationId: SECOND } }));
    expect(conversationOwner(api).pending).toBeNull();
  });

  it("does not navigate a new project when an earlier selection reply arrives late", async () => {
    const pending = deferred<ConversationReceipt>();
    const selected = vi.fn();
    const change = vi.fn(() => pending.promise);
    const api = apiFixture({ changeConversation: change,
      getConversationCatalog: async request => catalog({ projectId: request.expectedProjectId, projectRevision: request.expectedProjectRevision }) });
    const view = render(<ConversationSidebar api={api} projectId={PROJECT} projectRevision={7} onSelected={selected} onManage={vi.fn()} />);
    await userEvent.click(await screen.findByRole("button", { name: "Second conversation" }));
    const original = conversationOwner(api).pending!.request;
    view.rerender(<ConversationSidebar api={api} projectId={OTHER_PROJECT} projectRevision={8} onSelected={selected} onManage={vi.fn()} />);
    await act(async () => pending.resolve(receipt(original)));
    expect(selected).not.toHaveBeenCalled();
    expect(change).toHaveBeenCalledTimes(1);
    expect(conversationOwner(api).pending?.receipt).not.toBeNull();
  });
});
