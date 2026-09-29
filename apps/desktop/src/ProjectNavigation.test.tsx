import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AppSnapshot, OpenProjectRequest, ProjectCatalogView, ProjectOpenReceipt } from "@codeswitchos/shared";
import { createDemoApi } from "./demo";
import { ProjectNavigation, type ProjectNavigationProps, type NavigationCatalogue } from "./ProjectNavigation";

const first = { id: "10000000-0000-4000-8000-000000000001", name: "First", rootPath: "/projects/first", createdAt: "2026-09-25T00:00:00Z" };
const second = { ...first, id: "20000000-0000-4000-8000-000000000002", name: "Second", rootPath: "/projects/second" };
const third = { ...first, id: "30000000-0000-4000-8000-000000000003", name: "Third", rootPath: "/projects/third" };
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(done => { resolve = done; }); return { promise, resolve }; }

async function fixture(options: Partial<ProjectNavigationProps> = {}) {
  const api = createDemoApi();
  Object.defineProperty(api, "transport", { value: "native" });
  let snapshot: AppSnapshot = { ...(await api.getSnapshot()), project: first, revision: 4 };
  let revision = 2;
  const catalog = (): ProjectCatalogView => ({ revision, projectRevision: snapshot.revision, selectedProjectId: snapshot.project!.id,
    projects: [first, second, third], limit: 64, executionAvailable: false });
  api.getSnapshot = vi.fn(async () => snapshot);
  api.getProjectCatalog = vi.fn(async () => catalog());
  api.openLocalProject = vi.fn(async (request: OpenProjectRequest): Promise<ProjectOpenReceipt> => {
    const project = [first, second, third].find(item => request.operation.kind === "select" && item.id === request.operation.projectId)!;
    snapshot = { ...snapshot, project, revision: snapshot.revision + 1 }; revision++;
    return { commandId: request.commandId, projectId: project.id, projectRevision: snapshot.revision,
      catalogRevision: revision, duplicate: false, executionAvailable: false };
  });
  const onOpened = vi.fn(), onSnapshot = vi.fn();
  const props = { api, onOpened, onNewChat: vi.fn(), onManageProjects: vi.fn(), onManageConversations: vi.fn(), directConversations: <span>Project chats</span>, ...options };
  let show!: (next: AppSnapshot) => void;
  function Harness() {
    const [value, setValue] = useState(snapshot); show = setValue;
    return <ProjectNavigation {...props} snapshot={value} onSnapshot={next => { onSnapshot(next); setValue(next); }} />;
  }
  render(<Harness />);
  await waitFor(() => expect(screen.getByRole("button", { name: "Open project Second" })).toBeEnabled());
  return { api, catalog, onOpened, onSnapshot, snapshot: () => snapshot,
    show: (next: AppSnapshot) => { snapshot = next; show(next); } };
}
const projectNames = () => screen.getAllByRole("button", { name: /^Open project / }).map(button => button.textContent);

beforeEach(() => localStorage.removeItem("codeswitchos.navigation.collapsed.v1"));

describe("Projects sidebar selection", () => {
  it("accepts a shell-owned brand action without adding another toolbar", async () => {
    const toggle = vi.fn();
    await fixture({ brandActions: <button type="button" aria-label="Hide project sidebar" onClick={toggle}>Hide</button> });
    fireEvent.click(screen.getByRole("button", { name: "Hide project sidebar" }));
    expect(toggle).toHaveBeenCalledOnce();
    expect(screen.getAllByText("CodeSwitchOS")).toHaveLength(1);
  });

  it("keeps project rows in place during selection and refresh, and highlights the actual selection", async () => {
    const f = await fixture();
    expect(projectNames()).toEqual(["First", "Second", "Third"]);
    fireEvent.click(screen.getByRole("button", { name: "Open project Second" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Open project Second" })).toHaveAttribute("aria-current", "true"));
    expect(projectNames()).toEqual(["First", "Second", "Third"]);
    const pending = deferred<ProjectCatalogView>();
    vi.mocked(f.api.getProjectCatalog).mockReturnValueOnce(pending.promise);
    fireEvent.click(screen.getByRole("button", { name: "Refresh project navigation" }));
    expect(projectNames()).toEqual(["First", "Second", "Third"]);
    expect(screen.getByRole("button", { name: "Open project First" })).toBeDisabled();
    await act(async () => pending.resolve(f.catalog()));
    expect(screen.getByRole("button", { name: "Open project First" })).toBeEnabled();
  });

  it("keeps known projects visible after a read failure and permits a refresh", async () => {
    const f = await fixture();
    vi.mocked(f.api.getProjectCatalog).mockRejectedValueOnce(new Error("The workspace is busy. Try again."));
    fireEvent.click(screen.getByRole("button", { name: "Refresh project navigation" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("The workspace is busy. Try again.");
    expect(projectNames()).toEqual(["First", "Second", "Third"]);
    fireEvent.click(screen.getByRole("button", { name: "Refresh project navigation" }));
    await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
    expect(screen.getByRole("button", { name: "Open project Second" })).toBeEnabled();
  });

  it("opens a collapsed current project without issuing another selection", async () => {
    const f = await fixture();
    fireEvent.click(screen.getByRole("button", { name: "Collapse project First" }));
    expect(screen.getByText("Project chats")).not.toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "Open project First" }));
    expect(screen.getByText("Project chats")).toBeVisible();
    expect(f.onOpened).toHaveBeenCalledWith(false);
    expect(f.api.openLocalProject).not.toHaveBeenCalled();
  });

  it("finishes navigation when a background snapshot observes the committed selection before its receipt", async () => {
    const f = await fixture(), pending = deferred<ProjectOpenReceipt>();
    vi.mocked(f.api.openLocalProject).mockReturnValueOnce(pending.promise);
    fireEvent.click(screen.getByRole("button", { name: "Open project Second" }));
    const request = vi.mocked(f.api.openLocalProject).mock.calls[0][0];
    act(() => f.show({ ...f.snapshot(), project: second, revision: 5 }));
    expect(projectNames()).toEqual(["First", "Second", "Third"]);
    await act(async () => pending.resolve({ commandId: request.commandId, projectId: second.id, projectRevision: 5,
      catalogRevision: 3, duplicate: false, executionAvailable: false }));
    expect(f.onOpened).toHaveBeenCalledExactlyOnceWith(true);
    expect(screen.getByRole("button", { name: "Open project Second" })).toHaveAttribute("aria-current", "true");
  });

  it("does not navigate from a late selection receipt after another project has taken its place", async () => {
    const f = await fixture(), pending = deferred<ProjectOpenReceipt>();
    vi.mocked(f.api.openLocalProject).mockReturnValueOnce(pending.promise);
    fireEvent.click(screen.getByRole("button", { name: "Open project Second" }));
    const request = vi.mocked(f.api.openLocalProject).mock.calls[0][0];
    act(() => f.show({ ...f.snapshot(), project: third, revision: 6 }));
    await act(async () => pending.resolve({ commandId: request.commandId, projectId: second.id, projectRevision: 5,
      catalogRevision: 3, duplicate: false, executionAvailable: false }));
    expect(f.onOpened).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Open project Third" })).toHaveAttribute("aria-current", "true");
  });
});


describe("grouped conversation navigation", () => {
  const rows: NavigationCatalogue = { conversations: [
    { projectId: first.id, id: "chat-first", title: "First task", updatedAt: 3, phase: "running", needsAttention: false },
    { projectId: second.id, id: "chat-second", title: "Second task", updatedAt: 2, phase: "running", needsAttention: true },
  ], nextCursor: null };
  it("expands multiple projects independently and shows execution and attention states", async () => {
    const catalogue = vi.fn(async () => rows);
    await fixture({ chatApi: { catalogue }, selectedConversationId: "chat-first" });
    expect(await screen.findByRole("button", { name: /First task/ })).toHaveAttribute("aria-current", "page");
    expect(screen.getByRole("button", { name: /Second task/ })).toBeVisible();
    expect(screen.getByRole("img", { name: "Running" })).toBeVisible();
    expect(screen.getByRole("img", { name: "Needs attention" })).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "Collapse project Second" }));
    expect(screen.getByText("Second task")).not.toBeVisible();
    expect(screen.getByText("First task")).toBeVisible();
    expect(JSON.parse(localStorage.getItem("codeswitchos.navigation.collapsed.v1")!)).toContain(second.id);
    fireEvent.click(screen.getByRole("button", { name: "Expand project Second" }));
    expect(screen.getByText("Second task")).toBeVisible();
  });

  it("activates another project's conversation only after its native receipt and snapshot", async () => {
    const onSelectConversation = vi.fn(), pending = deferred<ProjectOpenReceipt>();
    const f = await fixture({ chatApi: { catalogue: async () => rows }, onSelectConversation });
    vi.mocked(f.api.openLocalProject).mockReset().mockImplementationOnce(async request => {
      await pending.promise;
      act(() => f.show({ ...f.snapshot(), project: second, revision: 5 }));
      return { commandId: request.commandId, projectId: second.id, projectRevision: 5, catalogRevision: 3, duplicate: false, executionAvailable: false };
    });
    fireEvent.click(await screen.findByRole("button", { name: /Second task/ }));
    expect(onSelectConversation).not.toHaveBeenCalled();
    const request = vi.mocked(f.api.openLocalProject).mock.calls[0][0];
    await act(async () => pending.resolve({ commandId: request.commandId, projectId: second.id, projectRevision: 5, catalogRevision: 3, duplicate: false, executionAvailable: false }));
    expect(onSelectConversation).toHaveBeenCalledExactlyOnceWith(second.id, "chat-second");
    expect(f.onSnapshot.mock.invocationCallOrder[0]).toBeLessThan(onSelectConversation.mock.invocationCallOrder[0]);
  });

  it("retains selection when a cross-project conversation switch fails", async () => {
    const onSelectConversation = vi.fn();
    const f = await fixture({ chatApi: { catalogue: async () => rows }, onSelectConversation, selectedConversationId: "chat-first" });
    vi.mocked(f.api.openLocalProject).mockRejectedValueOnce(new Error("Failed to open"));
    fireEvent.click(await screen.findByRole("button", { name: /Second task/ }));
    expect(await screen.findByRole("alert")).toHaveTextContent("The project change needs attention");
    expect(onSelectConversation).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: /First task/ })).toHaveAttribute("aria-current", "page");
  });

  it("rejects an old catalogue response after title search changes", async () => {
    const stale = deferred<NavigationCatalogue>();
    const catalogue = vi.fn().mockReturnValueOnce(stale.promise).mockResolvedValue({ conversations: [rows.conversations[1]], nextCursor: null });
    await fixture({ chatApi: { catalogue } });
    fireEvent.change(screen.getByRole("searchbox", { name: "Search conversation titles" }), { target: { value: "Second" } });
    expect(await screen.findByRole("button", { name: /Second task/ })).toBeVisible();
    await act(async () => stale.resolve(rows));
    expect(screen.queryByText("First task")).not.toBeInTheDocument();
    expect(catalogue).toHaveBeenLastCalledWith({ query: "Second", cursor: undefined, limit: 100 });
  });

  it("keeps appended pages during background refresh and deduplicates repeated rows", async () => {
    let poll: (() => void) | undefined;
    const setIntervalOriginal = globalThis.setInterval;
    const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
    const interval = vi.spyOn(globalThis, "setInterval").mockImplementation(((callback: () => void, timeout?: number) => { if (timeout === 5000) { poll = callback; return 1; } return setIntervalOriginal(callback, timeout); }) as typeof setInterval);
    const catalogue = vi.fn(async (request: { cursor?: string }) => request.cursor
      ? { conversations: [rows.conversations[0], rows.conversations[1]], nextCursor: null }
      : { conversations: [rows.conversations[0]], nextCursor: "page-two" });
    try {
      await fixture({ chatApi: { catalogue } });
      fireEvent.click(await screen.findByRole("button", { name: "Show more conversations" }));
      expect(await screen.findByRole("button", { name: /Second task/ })).toBeVisible();
      await act(async () => poll?.());
      await waitFor(() => expect(catalogue).toHaveBeenCalledTimes(4));
      expect(screen.getByRole("button", { name: /Second task/ })).toBeVisible();
      expect(screen.getAllByRole("button", { name: /First task/ })).toHaveLength(1);
    } finally { interval.mockRestore(); visibility.mockRestore(); }
  });
});
