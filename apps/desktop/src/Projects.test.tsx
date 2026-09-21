import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { AppSnapshot, OpenProjectRequest, Project, ProjectCatalogView, ProjectOpenReceipt } from "@codeswitchos/shared";
import { createProjectHistoryApi } from "./project-history-api";
import { Projects } from "./Projects";

const first: Project = { id: "10000000-0000-4000-8000-000000000001", name: "First", rootPath: "/projects/first", createdAt: "2026-09-16T00:00:00Z" };
const second: Project = { ...first, id: "20000000-0000-4000-8000-000000000002", name: "Second", rootPath: "/projects/second" };
const snapshot = (project = first, revision = 7): AppSnapshot => ({ project, revision, mode: "simulation", storage: "encrypted", team: null, events: [], deliveries: [], capabilities: [] });
const catalog = (project = first, projectRevision = 7, revision = 2): ProjectCatalogView => ({ revision, projectRevision, selectedProjectId: project.id, projects: [first, second], limit: 64, executionAvailable: false });
const receipt = (request: OpenProjectRequest, project = second): ProjectOpenReceipt => ({ commandId: request.commandId, projectId: project.id, projectRevision: request.expectedProjectRevision + 1, catalogRevision: request.expectedCatalogRevision + 1, duplicate: false, executionAvailable: false });
function deferred<T>() { let resolve!: (value: T) => void; let reject!: (cause: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
function fixture() {
  return { ...createProjectHistoryApi(null), transport: "native" as const, getSnapshot: vi.fn().mockResolvedValue(snapshot(second, 8)),
    getProjectCatalog: vi.fn().mockResolvedValue(catalog()),
    openLocalProject: vi.fn<(request: OpenProjectRequest) => Promise<ProjectOpenReceipt>>().mockImplementation(async request => receipt(request)),
    getProjectOpenReceipt: vi.fn<(request: OpenProjectRequest) => Promise<ProjectOpenReceipt | null>>().mockResolvedValue(null) };
}
async function openSecond() { fireEvent.click(await screen.findByRole("button", { name: "Open Second" })); }

describe("saved local projects", () => {
  it("opens only after an explicit selection and separately accepts current snapshot and navigation", async () => {
    const api = fixture(), onSnapshot = vi.fn(), onOpened = vi.fn();
    render(<Projects api={api} snapshot={snapshot()} onSnapshot={onSnapshot} onOpened={onOpened} />);
    await screen.findByRole("button", { name: "Open Second" });
    expect(api.openLocalProject).not.toHaveBeenCalled();
    await openSecond();
    await waitFor(() => expect(onOpened).toHaveBeenCalledOnce());
    expect(api.openLocalProject).toHaveBeenCalledOnce();
    expect(api.openLocalProject.mock.calls[0][0]).toMatchObject({ expectedProjectId: first.id, expectedProjectRevision: 7, expectedCatalogRevision: 2, operation: { kind: "select", projectId: second.id } });
    expect(onSnapshot).toHaveBeenCalledWith(snapshot(second, 8));
  });

  it("registers the user's directory with current revisions and a retained command identity", async () => {
    const api = fixture(); render(<Projects api={api} snapshot={snapshot()} onSnapshot={vi.fn()} onOpened={vi.fn()} />);
    await screen.findByRole("button", { name: "Open Second" });
    fireEvent.click(screen.getByRole("button", { name: "Add project" }));
    fireEvent.change(screen.getByLabelText("Local project name"), { target: { value: "Local <project>" } });
    fireEvent.change(screen.getByLabelText("Local project directory"), { target: { value: "/projects/second" } });
    fireEvent.click(screen.getByRole("button", { name: "Register and open" }));
    await waitFor(() => expect(api.openLocalProject).toHaveBeenCalledOnce());
    expect(api.openLocalProject.mock.calls[0][0]).toMatchObject({ expectedProjectId: first.id, expectedProjectRevision: 7, expectedCatalogRevision: 2, operation: { kind: "register", name: "Local <project>", rootPath: "/projects/second" } });
  });

  it("keeps an unsaved folder draft when its inline form is closed and reopened", async () => {
    const api = fixture(); render(<Projects api={api} snapshot={snapshot()} onSnapshot={vi.fn()} onOpened={vi.fn()} />);
    const add = await screen.findByRole("button", { name: "Add project" });
    await waitFor(() => expect(add).toBeEnabled());
    expect(screen.queryByLabelText("Local project name")).not.toBeInTheDocument();
    fireEvent.click(add);
    expect(screen.getByLabelText("Local project name")).toHaveFocus();
    fireEvent.change(screen.getByLabelText("Local project name"), { target: { value: "Unsent project" } });
    fireEvent.change(screen.getByLabelText("Local project directory"), { target: { value: "/projects/draft" } });
    fireEvent.click(screen.getByRole("button", { name: "Close add project form" }));
    expect(add).toHaveFocus();
    fireEvent.click(add);
    expect(screen.getByLabelText("Local project name")).toHaveValue("Unsent project");
    expect(screen.getByLabelText("Local project directory")).toHaveValue("/projects/draft");
    expect(api.openLocalProject).not.toHaveBeenCalled();
  });

  it("shows the add form directly for an empty catalog without opening a folder", async () => {
    const api = fixture();
    api.getProjectCatalog.mockResolvedValue({ ...catalog(), selectedProjectId: null, projects: [] });
    render(<Projects api={api} snapshot={{ ...snapshot(), project: null }} onSnapshot={vi.fn()} onOpened={vi.fn()} />);
    expect(await screen.findByLabelText("Local project name")).toBeVisible();
    expect(screen.getByRole("button", { name: "Register and open" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Add project" })).toHaveAttribute("aria-expanded", "true");
    expect(api.openLocalProject).not.toHaveBeenCalled();
  });

  it("reconciles a historical saved receipt using today's snapshot without switching again", async () => {
    const api = fixture(), onSnapshot = vi.fn(), onOpened = vi.fn();
    api.openLocalProject.mockRejectedValue("reply lost");
    api.getSnapshot.mockResolvedValue(snapshot(first, 12));
    api.getProjectOpenReceipt.mockImplementation(async request => ({ ...receipt(request), duplicate: true }));
    render(<Projects api={api} snapshot={snapshot()} onSnapshot={onSnapshot} onOpened={onOpened} />);
    await openSecond(); await screen.findByRole("alert");
    fireEvent.click(screen.getByRole("button", { name: "Check saved outcome" }));
    await waitFor(() => expect(onOpened).toHaveBeenCalledOnce());
    expect(api.getProjectOpenReceipt).toHaveBeenCalledWith(api.openLocalProject.mock.calls[0][0]);
    expect(api.openLocalProject).toHaveBeenCalledOnce();
    expect(onSnapshot).toHaveBeenCalledWith(snapshot(first, 12));
  });

  it("requires an absent receipt before retry and reuses the exact original request", async () => {
    const api = fixture(), onOpened = vi.fn(); api.openLocalProject.mockRejectedValueOnce("reply lost");
    render(<Projects api={api} snapshot={snapshot()} onSnapshot={vi.fn()} onOpened={onOpened} />);
    await openSecond(); await screen.findByRole("alert");
    expect(screen.queryByRole("button", { name: "Retry same request" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Check saved outcome" }));
    fireEvent.click(await screen.findByRole("button", { name: "Retry same request" }));
    await waitFor(() => expect(onOpened).toHaveBeenCalledOnce());
    expect(api.openLocalProject).toHaveBeenCalledTimes(2);
    expect(api.openLocalProject.mock.calls[1][0]).toEqual(api.openLocalProject.mock.calls[0][0]);
  });

  it.each(["success", "failure"] as const)("unblocks a remounted view after in-flight %s without duplicate mutation", async outcome => {
    const api = fixture(), pending = deferred<ProjectOpenReceipt>(), onSnapshot = vi.fn(), onOpened = vi.fn();
    api.openLocalProject.mockReturnValue(pending.promise);
    const old = render(<Projects api={api} snapshot={snapshot()} onSnapshot={vi.fn()} onOpened={vi.fn()} />);
    await openSecond(); const request = api.openLocalProject.mock.calls[0][0]; old.unmount();
    render(<Projects api={api} snapshot={snapshot()} onSnapshot={onSnapshot} onOpened={onOpened} />);
    expect(screen.getByRole("button", { name: "Refresh projects" })).toBeDisabled();
    if (outcome === "success") {
      api.getProjectCatalog.mockResolvedValue(catalog(second, 8, 3));
      await act(async () => pending.resolve(receipt(request)));
      await waitFor(() => expect(onSnapshot).toHaveBeenCalledWith(snapshot(second, 8)));
      expect(screen.queryByRole("region", { name: "Pending project request" })).not.toBeInTheDocument();
    } else {
      await act(async () => pending.reject("reply unavailable"));
      await waitFor(() => expect(screen.getByRole("button", { name: "Check saved outcome" })).toBeEnabled());
      fireEvent.click(screen.getByRole("button", { name: "Check saved outcome" }));
      await screen.findByRole("button", { name: "Retry same request" });
      expect(api.getProjectOpenReceipt).toHaveBeenCalledWith(request);
    }
    expect(screen.getByRole("button", { name: "Refresh projects" })).toBeEnabled();
    expect(api.openLocalProject).toHaveBeenCalledOnce(); expect(onOpened).not.toHaveBeenCalled();
  });

  it("discards only local retry state after an absent receipt and sends no mutation", async () => {
    const api = fixture(); api.openLocalProject.mockRejectedValue("not acknowledged");
    render(<Projects api={api} snapshot={snapshot()} onSnapshot={vi.fn()} onOpened={vi.fn()} />);
    await openSecond(); await screen.findByRole("alert");
    fireEvent.click(screen.getByRole("button", { name: "Check saved outcome" }));
    fireEvent.click(await screen.findByRole("button", { name: "Discard saved retry" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Open Second" })).toBeEnabled());
    expect(api.openLocalProject).toHaveBeenCalledOnce();
    expect(screen.queryByRole("region", { name: "Pending project request" })).not.toBeInTheDocument();
  });

  it("keeps a mismatched receipt pending and never accepts its snapshot or navigation", async () => {
    const api = fixture(), onSnapshot = vi.fn(), onOpened = vi.fn();
    api.openLocalProject.mockImplementation(async request => ({ ...receipt(request), projectId: first.id }));
    render(<Projects api={api} snapshot={snapshot()} onSnapshot={onSnapshot} onOpened={onOpened} />);
    await openSecond(); expect(await screen.findByRole("alert")).toHaveTextContent(/does not match/);
    expect(api.getSnapshot).not.toHaveBeenCalled(); expect(onSnapshot).not.toHaveBeenCalled(); expect(onOpened).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Check saved outcome" })).toBeEnabled();
  });

  it("rejects excessive and duplicate catalog rows, rendering no malformed saved list", async () => {
    for (const projects of [Array.from({ length: 65 }, () => first), [first, first]]) {
      const api = fixture(); api.getProjectCatalog.mockResolvedValue({ ...catalog(), projects });
      const mounted = render(<Projects api={api} snapshot={snapshot()} onSnapshot={vi.fn()} onOpened={vi.fn()} />);
      expect(await screen.findByRole("alert")).toHaveTextContent(/invalid/);
      expect(screen.queryByRole("button", { name: "Open First" })).not.toBeInTheDocument();
      expect(api.openLocalProject).not.toHaveBeenCalled(); mounted.unmount();
    }
  });

  it("ignores an old API's catalog response after replacement", async () => {
    const api = fixture(), next = fixture(), pending = deferred<ProjectCatalogView>();
    api.getProjectCatalog.mockReturnValue(pending.promise);
    const mounted = render(<Projects api={api} snapshot={snapshot()} onSnapshot={vi.fn()} onOpened={vi.fn()} />);
    mounted.rerender(<Projects api={next} snapshot={snapshot()} onSnapshot={vi.fn()} onOpened={vi.fn()} />);
    await screen.findByRole("button", { name: "Open Second" });
    await act(async () => pending.resolve({ ...catalog(), projects: [first, { ...second, name: "Old API row" }] }));
    expect(screen.queryByText("Old API row")).not.toBeInTheDocument();
    expect(api.openLocalProject).not.toHaveBeenCalled(); expect(next.openLocalProject).not.toHaveBeenCalled();
  });

  it("provides no catalog or registration fallback in browser preview", () => {
    const api = fixture(); render(<Projects api={{ ...api, transport: "browser-preview" }} snapshot={snapshot()} onSnapshot={vi.fn()} onOpened={vi.fn()} />);
    expect(screen.getByRole("status")).toHaveTextContent(/native desktop/);
    expect(api.getProjectCatalog).not.toHaveBeenCalled(); expect(api.openLocalProject).not.toHaveBeenCalled();
  });
});
