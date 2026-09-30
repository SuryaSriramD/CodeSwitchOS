import { chooseApplicationMenu, showProjectSidebar } from "./app-test-navigation";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { AppSnapshot, EvidenceEvent, LocalProjectFolderSelection, OpenProjectRequest, ProjectEvidenceView } from "@codeswitchos/shared";
import { App } from "./App";
import { directChatFixture } from "./direct-chat-test-fixtures";
import { createDemoApi } from "./demo";

const first = { id: "10000000-0000-4000-8000-000000000001", name: "First", rootPath: "/projects/first", createdAt: "2026-09-16T00:00:00Z" };
const second = { ...first, id: "20000000-0000-4000-8000-000000000002", name: "Second", rootPath: "/projects/second" };
const event = (title: string): EvidenceEvent => ({ id: title, sequence: 1, title, detail: "scoped project evidence", timestamp: first.createdAt, actorId: "system", actorName: "System", kind: "observed", simulation: true });
const oldEvent = event("First project private search result"), newEvent = event("Second project search result");
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }
async function setup(initialView: "workspace" | "conversation" = "workspace") {
  const api = createDemoApi();
  Object.defineProperty(api, "transport", { value: "native" });
  let current: AppSnapshot = { ...(await api.getSnapshot()), project: first, revision: 4, events: [oldEvent] };
  let catalogRevision = 2;
  api.getSnapshot = vi.fn(async () => structuredClone(current));
  api.getConversationCatalog = vi.fn(async request => ({ projectId: request.expectedProjectId,
    projectRevision: request.expectedProjectRevision, revision: 0, selectionRevision: 0,
    selectedConversationId: null, conversations: [], limit: 64 as const, executionAvailable: false as const }));
  api.getProductionPlan = vi.fn(async () => ({ projectId: current.project!.id, selection: null, team: null,
    executionEligible: false as const, executionDetail: "No selected conversation" }));
  api.getProjectCatalog = vi.fn(async () => ({ revision: catalogRevision, projectRevision: current.revision,
    selectedProjectId: current.project!.id, projects: [first, second], limit: 64 as const, executionAvailable: false as const }));
  api.openLocalProject = vi.fn(async (request: OpenProjectRequest) => {
    const project = request.operation.kind === "select" && request.operation.projectId === first.id ? first : second;
    current = { ...current, revision: current.revision + 1, project, events: project.id === first.id ? [oldEvent] : [newEvent] };
    catalogRevision += 1;
    return { commandId: request.commandId, projectId: project.id, projectRevision: current.revision,
      catalogRevision, duplicate: false, executionAvailable: false as const };
  });
  api.searchEvidence = vi.fn();
  api.chooseLocalProjectFolder = vi.fn().mockResolvedValue(null);
  const mounted = render(<App directChatApi={directChatFixture().api} initialView={initialView} api={api} />);
  if (initialView === "workspace") await screen.findByRole("heading", { name: "Selected conversation team" });
  else await screen.findByRole("textbox", { name: "Message Codex" });
  return { api, mounted, replace: (next: AppSnapshot) => { current = next; }, snapshot: () => structuredClone(current) };
}
async function search(query = "search") {
  openEvidence();
  fireEvent.change(screen.getByRole("textbox", { name: "Search evidence" }), { target: { value: query } });
}
function openEvidence() {
  chooseApplicationMenu("Settings");
  fireEvent.click(screen.getByRole("button", { name: "Workspace tools" }));
  fireEvent.click(within(screen.getByRole("region", { name: "Workspace tools directory" })).getByRole("button", { name: /^Evidence/ }));
}
async function switchProject() {
  showProjectSidebar();
  const destination = await screen.findByRole("button", { name: "Open project Second" });
  await waitFor(() => expect(destination).toBeEnabled());
  fireEvent.click(destination);
  await waitFor(() => expect(screen.getByRole("button", { name: "Choose project" })).toHaveTextContent("Second"));
  expect(screen.getByRole("region", { name: "Project conversation" })).toBeVisible();
  openEvidence();
}

describe("project navigation and scoped evidence", () => {
  it("opens project chat from code layout, closes the small-window drawer, and restores each project's draft", async () => {
    const f = await setup("conversation");
    const chooseProject = async (name: string) => {
      showProjectSidebar();
      const project = await screen.findByRole("button", { name: `Open project ${name}` });
      await waitFor(() => expect(project).toBeEnabled());
      fireEvent.click(project);
      await waitFor(() => expect(screen.getByRole("button", { name: "Choose project" })).toHaveTextContent(name));
    };
    fireEvent.change(screen.getByRole("textbox", { name: "Message Codex" }), { target: { value: "First project draft" } });
    fireEvent.click(screen.getByRole("button", { name: "Code" }));
    await chooseProject("Second");
    expect(screen.getByRole("button", { name: "Code" })).toHaveAttribute("aria-pressed", "false");
    expect(screen.getByRole("textbox", { name: "Message Codex" })).toHaveValue("");
    expect(screen.getByRole("button", { name: "Show project sidebar" })).toHaveAttribute("aria-expanded", "false");
    fireEvent.change(screen.getByRole("textbox", { name: "Message Codex" }), { target: { value: "Second project draft" } });
    await chooseProject("First");
    expect(screen.getByRole("textbox", { name: "Message Codex" })).toHaveValue("First project draft");
    await chooseProject("Second");
    expect(screen.getByRole("textbox", { name: "Message Codex" })).toHaveValue("Second project draft");
    expect(f.api.openLocalProject).toHaveBeenCalledTimes(3);
  });

  it("opens the native folder picker directly once and preserves the conversation draft on cancellation", async () => {
    const f = await setup("conversation"), picker = deferred<LocalProjectFolderSelection | null>();
    f.api.chooseLocalProjectFolder = vi.fn(() => picker.promise);
    fireEvent.click(screen.getByRole("button", { name: "New chat" }));
    const draft = screen.getByRole("textbox", { name: "Message Codex" });
    fireEvent.change(draft, { target: { value: "Keep my unsent feature request" } });
    showProjectSidebar();
    const open = screen.getByRole("button", { name: "Open project folder" });
    fireEvent.click(open); fireEvent.click(open);
    expect(f.api.chooseLocalProjectFolder).toHaveBeenCalledExactlyOnceWith({ expectedProjectId: first.id, expectedProjectRevision: 4 });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Project conversation" })).toBeVisible();
    await act(async () => picker.resolve(null));
    expect(f.api.openLocalProject).not.toHaveBeenCalled();
    expect(draft).toHaveValue("Keep my unsent feature request");
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("opens a chosen folder automatically with one retained registration request", async () => {
    const f = await setup("conversation");
    f.api.chooseLocalProjectFolder = vi.fn().mockResolvedValue({ name: "Second", rootPath: second.rootPath });
    fireEvent.click(screen.getByRole("button", { name: "Open project folder" }));
    await waitFor(() => expect(f.api.openLocalProject).toHaveBeenCalledOnce());
    expect(f.api.openLocalProject).toHaveBeenCalledWith(expect.objectContaining({ expectedProjectId: first.id,
      expectedProjectRevision: 4, expectedCatalogRevision: 2, operation: { kind: "register", name: "Second", rootPath: second.rootPath } }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Choose project" })).toHaveTextContent("Second"));
    expect(screen.queryByRole("textbox", { name: "Local project name" })).not.toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("uses Command-O for the direct picker and leaves the draft intact after cancel", async () => {
    const f = await setup("conversation");
    const draft = screen.getByRole("textbox", { name: "Message Codex" });
    fireEvent.change(draft, { target: { value: "Shortcut draft" } }); draft.focus();
    fireEvent.keyDown(draft, { key: "o", metaKey: true });
    fireEvent.keyDown(draft, { key: "o", metaKey: true, repeat: true });
    await waitFor(() => expect(f.api.chooseLocalProjectFolder).toHaveBeenCalledOnce());
    expect(f.api.openLocalProject).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(draft).toHaveValue("Shortcut draft");
  });

  it("keeps the compact recent-project chooser over chat and restores the draft after Escape", async () => {
    const f = await setup("conversation");
    const draft = screen.getByRole("textbox", { name: "Message Codex" });
    fireEvent.change(draft, { target: { value: "Keep this draft while choosing a project" } });
    const choose = screen.getByRole("button", { name: "Choose project" });
    choose.focus(); fireEvent.click(choose);
    const dialog = await screen.findByRole("dialog");
    expect(await within(dialog).findByRole("button", { name: "Open Second" })).toBeVisible();
    expect(screen.getByRole("region", { name: "Project conversation" })).toBeVisible();
    expect(screen.queryByRole("heading", { name: "Projects", level: 1 })).not.toBeInTheDocument();
    expect(within(dialog).queryByRole("textbox", { name: "Local project directory" })).not.toBeInTheDocument();
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(choose).toHaveFocus();
    expect(draft).toHaveValue("Keep this draft while choosing a project");
    expect(f.api.openLocalProject).not.toHaveBeenCalled();
    expect(f.api.chooseLocalProjectFolder).not.toHaveBeenCalled();
  });

  it("opens the native welcome folder action directly without a manual path form", async () => {
    const api = createDemoApi(), empty = await api.getSnapshot();
    Object.defineProperty(api, "transport", { value: "native" });
    api.getSnapshot = vi.fn().mockResolvedValue({ ...empty, storage: "encrypted" });
    api.getProjectCatalog = vi.fn().mockResolvedValue({ revision: 0, projectRevision: empty.revision,
      selectedProjectId: null, projects: [], limit: 64, executionAvailable: false });
    api.chooseLocalProjectFolder = vi.fn().mockResolvedValue(null);
    api.openLocalProject = vi.fn();
    render(<App directChatApi={directChatFixture().api} api={api} />);
    fireEvent.click(await within(screen.getByRole("main")).findByRole("button", { name: "Open folder" }));
    await waitFor(() => expect(api.chooseLocalProjectFolder).toHaveBeenCalledExactlyOnceWith({ expectedProjectId: null, expectedProjectRevision: empty.revision }));
    expect(api.openLocalProject).not.toHaveBeenCalled();
    expect(screen.queryByRole("textbox", { name: "Local project path" })).not.toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("hides resolved old-project results while the new project's scoped search is pending", async () => {
    const f = await setup(), next = deferred<ProjectEvidenceView>();
    f.api.getProjectEvidence = vi.fn(request => request.expectedProjectId === first.id
      ? Promise.resolve({ projectId: first.id, projectRevision: 4, events: [oldEvent] }) : next.promise);
    await search(); await screen.findByRole("heading", { name: oldEvent.title });
    expect(f.api.getProjectEvidence).toHaveBeenCalledWith({ expectedProjectId: first.id, expectedProjectRevision: 4, query: "search" });
    await switchProject();
    expect(screen.queryByRole("heading", { name: oldEvent.title })).not.toBeInTheDocument();
    await waitFor(() => expect(f.api.getProjectEvidence).toHaveBeenCalledWith({ expectedProjectId: second.id, expectedProjectRevision: 5, query: "search" }));
    await act(async () => next.resolve({ projectId: second.id, projectRevision: 5, events: [newEvent] }));
    await screen.findByRole("heading", { name: newEvent.title });
    expect(f.api.searchEvidence).not.toHaveBeenCalled(); expect(f.api.openLocalProject).toHaveBeenCalledOnce();
  });

  it("drops an old in-flight search after switching even when it resolves after the new results", async () => {
    const f = await setup(), delayed = deferred<ProjectEvidenceView>();
    f.api.getProjectEvidence = vi.fn(request => request.expectedProjectId === first.id ? delayed.promise
      : Promise.resolve({ projectId: second.id, projectRevision: 5, events: [newEvent] }));
    await search(); await waitFor(() => expect(f.api.getProjectEvidence).toHaveBeenCalledOnce());
    await switchProject(); await screen.findByRole("heading", { name: newEvent.title });
    await act(async () => delayed.resolve({ projectId: first.id, projectRevision: 4, events: [oldEvent] }));
    expect(screen.queryByRole("heading", { name: oldEvent.title })).not.toBeInTheDocument();
    expect(screen.getByRole("heading", { name: newEvent.title })).toBeVisible();
  });

  it("hides resolved search results on query or revision change before replacement replies", async () => {
    const f = await setup(), delayed = deferred<ProjectEvidenceView>();
    f.api.getProjectEvidence = vi.fn().mockResolvedValueOnce({ projectId: first.id, projectRevision: 4, events: [oldEvent] }).mockReturnValue(delayed.promise);
    await search(); await screen.findByRole("heading", { name: oldEvent.title });
    fireEvent.change(screen.getByRole("textbox", { name: "Search evidence" }), { target: { value: "changed query" } });
    expect(screen.queryByRole("heading", { name: oldEvent.title })).not.toBeInTheDocument();
    await waitFor(() => expect(f.api.getProjectEvidence).toHaveBeenCalledTimes(2));
    f.replace({ ...f.snapshot(), revision: 6 });
    fireEvent.click(screen.getByRole("button", { name: "Refresh workspace" }));
    await waitFor(() => expect(f.api.getProjectEvidence).toHaveBeenCalledWith({ expectedProjectId: first.id, expectedProjectRevision: 6, query: "changed query" }));
    await act(async () => delayed.resolve({ projectId: first.id, projectRevision: 4, events: [oldEvent] }));
    expect(screen.queryByRole("heading", { name: oldEvent.title })).not.toBeInTheDocument();
    expect(await screen.findByRole("alert")).toHaveTextContent(/could not be verified for this project and revision/);
  });

  it("rejects a response that claims a different project without displaying its evidence", async () => {
    const f = await setup(); f.api.getProjectEvidence = vi.fn().mockResolvedValue({ projectId: second.id, projectRevision: 4, events: [newEvent] });
    await search(); expect(await screen.findByRole("alert")).toHaveTextContent(/could not be verified/);
    expect(screen.queryByRole("heading", { name: newEvent.title })).not.toBeInTheDocument();
  });

  it("preserves the newer selected snapshot when an old workspace refresh arrives", async () => {
    const f = await setup(), old = f.snapshot(), delayed = deferred<AppSnapshot>();
    vi.mocked(f.api.getSnapshot).mockImplementationOnce(() => delayed.promise);
    fireEvent.click(screen.getByRole("button", { name: "Refresh workspace" }));
    await switchProject();
    await act(async () => delayed.resolve(old));
    showProjectSidebar();
    await waitFor(() => expect(screen.getByRole("button", { name: "Open project Second" })).toHaveAttribute("aria-current", "true"));
    expect(screen.getByRole("button", { name: "Open project First" })).not.toHaveAttribute("aria-current");
  });

  it("offers project navigation in preview without suggesting a native registration", async () => {
    const api = createDemoApi();
    await api.createProject({ name: "Preview project", rootPath: "/preview/project" }, 0);
    api.chooseLocalProjectFolder = vi.fn(); render(<App directChatApi={directChatFixture().api} api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "Choose project" }));
    expect(await screen.findByRole("heading", { name: "Projects", level: 1 })).toBeVisible();
    expect(screen.queryByRole("button", { name: "Register and open" })).not.toBeInTheDocument();
    expect(api.chooseLocalProjectFolder).not.toHaveBeenCalled();
  });
});
