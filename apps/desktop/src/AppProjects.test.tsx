import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { AppSnapshot, EvidenceEvent, OpenProjectRequest, ProjectEvidenceView } from "@codeswitchos/shared";
import { App } from "./App";
import { createDemoApi } from "./demo";

const first = { id: "10000000-0000-4000-8000-000000000001", name: "First", rootPath: "/projects/first", createdAt: "2026-09-16T00:00:00Z" };
const second = { ...first, id: "20000000-0000-4000-8000-000000000002", name: "Second", rootPath: "/projects/second" };
const event = (title: string): EvidenceEvent => ({ id: title, sequence: 1, title, detail: "scoped project evidence", timestamp: first.createdAt, actorId: "system", actorName: "System", kind: "observed", simulation: true });
const oldEvent = event("First project private search result"), newEvent = event("Second project search result");
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }
async function setup() {
  const api = createDemoApi();
  Object.defineProperty(api, "transport", { value: "native" });
  let current: AppSnapshot = { ...(await api.getSnapshot()), project: first, revision: 4, events: [oldEvent] };
  let catalogRevision = 2;
  api.getSnapshot = vi.fn(async () => structuredClone(current));
  api.getConversationCatalog = vi.fn(async request => ({ projectId: request.expectedProjectId,
    projectRevision: request.expectedProjectRevision, revision: 0, selectionRevision: 0,
    selectedConversationId: null, conversations: [], limit: 64 as const, executionAvailable: false as const }));
  api.getProjectCatalog = vi.fn(async () => ({ revision: catalogRevision, projectRevision: current.revision,
    selectedProjectId: current.project!.id, projects: [first, second], limit: 64 as const, executionAvailable: false as const }));
  api.openLocalProject = vi.fn(async (request: OpenProjectRequest) => {
    current = { ...current, revision: current.revision + 1, project: second, events: [newEvent] };
    catalogRevision += 1;
    return { commandId: request.commandId, projectId: second.id, projectRevision: current.revision,
      catalogRevision, duplicate: false, executionAvailable: false as const };
  });
  api.searchEvidence = vi.fn();
  const mounted = render(<App initialView="workspace" api={api} />);
  await screen.findByRole("heading", { name: "Selected conversation team" });
  return { api, mounted, replace: (next: AppSnapshot) => { current = next; }, snapshot: () => structuredClone(current) };
}
async function search(query = "search") {
  fireEvent.click(screen.getByRole("button", { name: "Evidence" }));
  fireEvent.change(screen.getByRole("textbox", { name: "Search evidence" }), { target: { value: query } });
}
async function switchProject() {
  fireEvent.click(screen.getByRole("button", { name: "Projects" }));
  fireEvent.click(await screen.findByRole("button", { name: "Open Second" }));
  await screen.findByRole("region", { name: "Project conversation" });
  expect(screen.getByRole("button", { name: "Conversation" })).toHaveAttribute("aria-current", "page");
  fireEvent.click(screen.getByRole("button", { name: "Evidence" }));
}

describe("project navigation and scoped evidence", () => {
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
    expect(screen.getByRole("button", { name: /Second\s*Local project/ })).toBeVisible();
    expect(screen.queryByRole("button", { name: /First\s*Local project/ })).not.toBeInTheDocument();
  });

  it("offers project navigation in preview without suggesting a native registration", async () => {
    const api = createDemoApi(); render(<App initialView="workspace" api={api} />);
    await screen.findByRole("button", { name: "Use an example project" });
    expect(screen.getByRole("button", { name: "Projects" })).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: /Your first project\s*Choose a project/ }));
    expect(screen.getByRole("heading", { name: "Projects", level: 1 })).toBeVisible();
    expect(screen.queryByRole("button", { name: "Register and open" })).not.toBeInTheDocument();
  });
});
