import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { useState } from "react";
import type { AppSnapshot, OpenProjectRequest, Project, ProjectCatalogView, ProjectOpenReceipt } from "@codeswitchos/shared";
import { createProjectHistoryApi } from "./project-history-api";
import { Projects, projectCatalogOwner, useProjectFolder } from "./Projects";

const first: Project = { id: "10000000-0000-4000-8000-000000000001", name: "First", rootPath: "/projects/first", createdAt: "2026-09-16T00:00:00Z" };
const second: Project = { ...first, id: "20000000-0000-4000-8000-000000000002", name: "Second", rootPath: "/projects/second" };
const snapshot = (project = first, revision = 7): AppSnapshot => ({ project, revision, mode: "simulation", storage: "encrypted", team: null, events: [], deliveries: [], capabilities: [] });
const catalog = (project = first, projectRevision = 7, revision = 2): ProjectCatalogView => ({ revision, projectRevision, selectedProjectId: project.id, projects: [first, second], limit: 64, executionAvailable: false });
const receipt = (request: OpenProjectRequest, project = second): ProjectOpenReceipt => ({ commandId: request.commandId, projectId: project.id, projectRevision: request.expectedProjectRevision + 1, catalogRevision: request.expectedCatalogRevision + 1, duplicate: false, executionAvailable: false });
function deferred<T>() { let resolve!: (value: T) => void; let reject!: (cause: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
function fixture() {
  return { ...createProjectHistoryApi(null), transport: "native" as const, getSnapshot: vi.fn().mockResolvedValue(snapshot(second, 8)),
    chooseLocalProjectFolder: vi.fn().mockResolvedValue(null),
    getProjectCatalog: vi.fn().mockResolvedValue(catalog()),
    openLocalProject: vi.fn<(request: OpenProjectRequest) => Promise<ProjectOpenReceipt>>().mockImplementation(async request => receipt(request)),
    getProjectOpenReceipt: vi.fn<(request: OpenProjectRequest) => Promise<ProjectOpenReceipt | null>>().mockResolvedValue(null) };
}
async function openSecond() { fireEvent.click(await screen.findByRole("button", { name: "Open Second" })); }
function FolderAction({ api, label, view, onOpened }: { api: ReturnType<typeof fixture>; label: string; view: AppSnapshot | null; onOpened: (changed: boolean) => void }) {
  const folder = useProjectFolder({ api, snapshot: view, onSnapshot: () => {}, onOpened });
  return <button onClick={() => void folder.openFolder()}>{label}</button>;
}

describe("saved local projects", () => {
  it.each(["saved project", "folder"] as const)("finishes opening a %s when background refresh observes its selection before the receipt", async entry => {
    const api = fixture(), pending = deferred<ProjectOpenReceipt>(), onOpened = vi.fn(), onSnapshot = vi.fn();
    api.openLocalProject.mockReturnValue(pending.promise);
    api.chooseLocalProjectFolder.mockResolvedValue({ name: second.name, rootPath: second.rootPath });
    api.getSnapshot.mockResolvedValue(snapshot());
    const mounted = render(<Projects api={api} snapshot={snapshot()} onSnapshot={onSnapshot} onOpened={onOpened} />);
    await screen.findByRole("button", { name: "Open Second" });
    fireEvent.click(screen.getByRole("button", { name: entry === "folder" ? "Open folder" : "Open Second" }));
    await waitFor(() => expect(api.openLocalProject).toHaveBeenCalledOnce());
    const request = api.openLocalProject.mock.calls[0][0];
    api.getSnapshot.mockResolvedValue(snapshot(second, 8)); api.getProjectCatalog.mockResolvedValue(catalog(second, 8, 3));
    mounted.rerender(<Projects api={api} snapshot={snapshot(second, 8)} onSnapshot={onSnapshot} onOpened={onOpened} />);
    await act(async () => pending.resolve(receipt(request)));
    expect(onOpened).toHaveBeenCalledExactlyOnceWith(true);
    expect(onSnapshot).toHaveBeenCalledWith(snapshot(second, 8));
  });

  it("ignores completed selection navigation after an unrelated project takes over", async () => {
    const api = fixture(), pending = deferred<ProjectOpenReceipt>(), onOpened = vi.fn(), onSnapshot = vi.fn();
    const third = { ...first, id: "30000000-0000-4000-8000-000000000003", name: "Third" };
    api.openLocalProject.mockReturnValue(pending.promise);
    const mounted = render(<Projects api={api} snapshot={snapshot()} onSnapshot={onSnapshot} onOpened={onOpened} />);
    await openSecond(); const request = api.openLocalProject.mock.calls[0][0];
    api.getSnapshot.mockResolvedValue(snapshot(third, 9));
    api.getProjectCatalog.mockResolvedValue({ ...catalog(third, 9, 4), projects: [first, second, third] });
    mounted.rerender(<Projects api={api} snapshot={snapshot(third, 9)} onSnapshot={onSnapshot} onOpened={onOpened} />);
    await act(async () => pending.resolve(receipt(request)));
    expect(onOpened).not.toHaveBeenCalled(); expect(onSnapshot).not.toHaveBeenCalled();
  });

  it("removes a saved project without navigating or removing the current project", async () => {
    const api = fixture(), onOpened = vi.fn();
    api.getSnapshot.mockResolvedValue(snapshot(first, 8));
    api.openLocalProject.mockImplementation(async request => {
      api.getProjectCatalog.mockResolvedValue({ ...catalog(first, 8, 3), projects: [first] });
      return receipt(request, first);
    });
    function Panel() {
      const [current, setCurrent] = useState(snapshot());
      return <Projects api={api} snapshot={current} onSnapshot={setCurrent} onOpened={onOpened} />;
    }
    render(<Panel />);
    const remove = await screen.findByRole("button", { name: "Remove Second from Projects" });
    expect(screen.queryByRole("button", { name: "Remove First from Projects" })).not.toBeInTheDocument();
    expect(remove).toHaveAttribute("title", expect.stringContaining("Files and chat history are kept"));
    fireEvent.click(remove);
    await waitFor(() => expect(screen.queryByRole("button", { name: "Open Second" })).not.toBeInTheDocument());
    expect(await screen.findByRole("button", { name: "Open First" })).toHaveAttribute("aria-current", "true");
    expect(api.openLocalProject).toHaveBeenCalledExactlyOnceWith({ commandId: expect.any(String), expectedProjectId: first.id,
      expectedProjectRevision: 7, expectedCatalogRevision: 2, operation: { kind: "remove", projectId: second.id } });
    expect(onOpened).not.toHaveBeenCalled();
  });

  it("recovers an interrupted removal using its saved receipt without reopening a project", async () => {
    const api = fixture(), onOpened = vi.fn(), onSnapshot = vi.fn();
    api.openLocalProject.mockRejectedValue("reply lost");
    api.getSnapshot.mockResolvedValue(snapshot(first, 8));
    api.getProjectOpenReceipt.mockImplementation(async request => receipt(request, first));
    render(<Projects api={api} snapshot={snapshot()} onSnapshot={onSnapshot} onOpened={onOpened} />);
    fireEvent.click(await screen.findByRole("button", { name: "Remove Second from Projects" }));
    await screen.findByRole("alert");
    expect(screen.getByRole("button", { name: "Open First" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Check saved outcome" }));
    await waitFor(() => expect(onSnapshot).toHaveBeenCalledWith(snapshot(first, 8)));
    expect(api.getProjectOpenReceipt).toHaveBeenCalledWith(api.openLocalProject.mock.calls[0][0]);
    expect(api.openLocalProject).toHaveBeenCalledOnce();
    expect(onOpened).not.toHaveBeenCalled();
  });

  it("rejects a removal receipt that changed the selected project", async () => {
    const api = fixture(), onSnapshot = vi.fn(), onOpened = vi.fn();
    render(<Projects api={api} snapshot={snapshot()} onSnapshot={onSnapshot} onOpened={onOpened} />);
    fireEvent.click(await screen.findByRole("button", { name: "Remove Second from Projects" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(/does not match/);
    expect(onSnapshot).not.toHaveBeenCalled(); expect(onOpened).not.toHaveBeenCalled();
  });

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

  it("uses the selected folder's automatic name and fresh catalog scope for one registration", async () => {
    const api = fixture(); render(<Projects api={api} snapshot={snapshot()} onSnapshot={vi.fn()} onOpened={vi.fn()} />);
    await screen.findByRole("button", { name: "Open Second" });
    api.chooseLocalProjectFolder.mockResolvedValue({ name: "second", rootPath: "/projects/second" });
    api.getSnapshot.mockResolvedValueOnce(snapshot()).mockResolvedValue(snapshot(second, 8));
    api.getProjectCatalog.mockResolvedValue({ ...catalog(), revision: 4 });
    api.openLocalProject.mockImplementation(async request => receipt(request));
    fireEvent.click(screen.getByRole("button", { name: "Open folder" }));
    await waitFor(() => expect(api.openLocalProject).toHaveBeenCalledOnce());
    expect(api.chooseLocalProjectFolder).toHaveBeenCalledExactlyOnceWith({ expectedProjectId: first.id, expectedProjectRevision: 7 });
    expect(api.openLocalProject.mock.calls[0][0]).toMatchObject({ commandId: expect.any(String), expectedProjectId: first.id, expectedProjectRevision: 7, expectedCatalogRevision: 4, operation: { kind: "register", name: "second", rootPath: "/projects/second" } });
    expect(screen.queryByLabelText("Local project directory")).not.toBeInTheDocument();
  });

  it("serializes duplicate folder actions across mounted entry points and locks saved selection", async () => {
    const api = fixture(), chosen = deferred<{ name: string; rootPath: string } | null>(), onOpened = vi.fn();
    api.chooseLocalProjectFolder.mockReturnValue(chosen.promise);
    api.getSnapshot.mockResolvedValueOnce(snapshot()).mockResolvedValue(snapshot(second, 8));
    render(<><FolderAction api={api} label="Sidebar folder" view={snapshot()} onOpened={onOpened} />
      <FolderAction api={api} label="Shortcut folder" view={snapshot()} onOpened={onOpened} />
      <Projects api={api} snapshot={snapshot()} onSnapshot={vi.fn()} onOpened={vi.fn()} /></>);
    await screen.findByRole("button", { name: "Open Second" });
    fireEvent.click(screen.getByRole("button", { name: "Sidebar folder" }));
    fireEvent.click(screen.getByRole("button", { name: "Sidebar folder" }));
    fireEvent.click(screen.getByRole("button", { name: "Shortcut folder" }));
    expect(api.chooseLocalProjectFolder).toHaveBeenCalledOnce();
    expect(screen.getByRole("button", { name: "Open Second" })).toBeDisabled();
    await act(async () => chosen.resolve({ name: "second", rootPath: "/projects/second" }));
    await waitFor(() => expect(onOpened).toHaveBeenCalledExactlyOnceWith(true));
    expect(api.openLocalProject).toHaveBeenCalledOnce();
    expect(projectCatalogOwner(api).choosing).toBe(false);
  });

  it("does not open a native dialog until a startup snapshot is available", () => {
    const api = fixture(); render(<FolderAction api={api} label="Shortcut folder" view={null} onOpened={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: "Shortcut folder" }));
    expect(api.chooseLocalProjectFolder).not.toHaveBeenCalled(); expect(api.openLocalProject).not.toHaveBeenCalled();
  });

  it("cancels native folder selection without registering or changing projects", async () => {
    const api = fixture(); render(<Projects api={api} snapshot={snapshot()} onSnapshot={vi.fn()} onOpened={vi.fn()} />);
    const open = screen.getByRole("button", { name: "Open folder" });
    await waitFor(() => expect(open).toBeEnabled()); fireEvent.click(open);
    await waitFor(() => expect(api.chooseLocalProjectFolder).toHaveBeenCalledOnce());
    await waitFor(() => expect(open).toBeEnabled());
    expect(api.openLocalProject).not.toHaveBeenCalled();
    expect(api.getSnapshot).not.toHaveBeenCalled();
  });

  it("offers an empty catalog's folder action without opening the chooser automatically", async () => {
    const api = fixture();
    api.getProjectCatalog.mockResolvedValue({ ...catalog(), selectedProjectId: null, projects: [] });
    render(<Projects api={api} snapshot={{ ...snapshot(), project: null }} onSnapshot={vi.fn()} onOpened={vi.fn()} />);
    await screen.findByText("No projects yet. Open a folder to get started.");
    expect(screen.getByRole("button", { name: "Open folder" })).toBeEnabled();
    expect(screen.queryByLabelText("Local project name")).not.toBeInTheDocument();
    expect(api.chooseLocalProjectFolder).not.toHaveBeenCalled();
    expect(api.openLocalProject).not.toHaveBeenCalled();
  });

  it("filters compact saved rows and returns to the current project without a mutation", async () => {
    const api = fixture(), onOpened = vi.fn();
    render(<Projects compact api={api} snapshot={snapshot()} onSnapshot={vi.fn()} onOpened={onOpened} />);
    await screen.findByRole("button", { name: "Open Second" });
    expect(screen.queryByRole("heading", { name: "Projects" })).not.toBeInTheDocument();
    expect(screen.queryByText("History & imports")).not.toBeInTheDocument();
    fireEvent.change(screen.getByRole("searchbox", { name: "Search saved projects" }), { target: { value: "/projects/first" } });
    expect(screen.queryByRole("button", { name: "Open Second" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Open First" }));
    expect(onOpened).toHaveBeenCalledExactlyOnceWith(false);
    expect(api.openLocalProject).not.toHaveBeenCalled();
  });

  it.each(["scope change", "unmount"] as const)("ignores a native folder result after %s", async reason => {
    const api = fixture(), selected = deferred<{ name: string; rootPath: string } | null>(), onSnapshot = vi.fn(), onOpened = vi.fn();
    api.chooseLocalProjectFolder.mockReturnValue(selected.promise);
    const mounted = render(<Projects api={api} snapshot={snapshot()} onSnapshot={onSnapshot} onOpened={onOpened} />);
    await screen.findByRole("button", { name: "Open Second" }); fireEvent.click(screen.getByRole("button", { name: "Open folder" }));
    expect(projectCatalogOwner(api).choosing).toBe(true);
    expect(screen.getByRole("button", { name: "Open Second" })).toBeDisabled();
    if (reason === "scope change") {
      api.getProjectCatalog.mockResolvedValue(catalog(second, 8, 3));
      mounted.rerender(<Projects api={api} snapshot={snapshot(second, 8)} onSnapshot={onSnapshot} onOpened={onOpened} />);
    } else mounted.unmount();
    await act(async () => selected.resolve({ name: "new", rootPath: "/projects/new" }));
    expect(api.openLocalProject).not.toHaveBeenCalled(); expect(onOpened).not.toHaveBeenCalled(); expect(onSnapshot).not.toHaveBeenCalled();
    expect(projectCatalogOwner(api).choosing).toBe(false);
  });

  it("rechecks selected scope after the dialog and refuses registration when it changed externally", async () => {
    const api = fixture(), onSnapshot = vi.fn(); api.chooseLocalProjectFolder.mockResolvedValue({ name: "new", rootPath: "/projects/new" });
    render(<Projects api={api} snapshot={snapshot()} onSnapshot={onSnapshot} onOpened={vi.fn()} />);
    await screen.findByRole("button", { name: "Open Second" }); fireEvent.click(screen.getByRole("button", { name: "Open folder" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(/changed while choosing/);
    expect(onSnapshot).toHaveBeenCalledWith(snapshot(second, 8)); expect(api.openLocalProject).not.toHaveBeenCalled();
  });

  it("restores the exact folder registration for lost-receipt recovery after remount", async () => {
    const api = fixture(); api.chooseLocalProjectFolder.mockResolvedValue({ name: "second", rootPath: "/projects/second" });
    api.getSnapshot.mockResolvedValue(snapshot()); api.openLocalProject.mockRejectedValue("reply lost");
    const mounted = render(<Projects api={api} snapshot={snapshot()} onSnapshot={vi.fn()} onOpened={vi.fn()} />);
    await screen.findByRole("button", { name: "Open Second" }); fireEvent.click(screen.getByRole("button", { name: "Open folder" }));
    await screen.findByRole("alert"); const original = api.openLocalProject.mock.calls[0][0]; mounted.unmount();
    const onOpened = vi.fn(); render(<Projects compact api={api} snapshot={snapshot()} onSnapshot={vi.fn()} onOpened={onOpened} />);
    await screen.findByRole("region", { name: "Pending project request" });
    expect(screen.getByRole("button", { name: "Open folder" })).toBeDisabled();
    api.getProjectOpenReceipt.mockResolvedValue(receipt(original)); api.getSnapshot.mockResolvedValue(snapshot(second, 8));
    await waitFor(() => expect(screen.getByRole("button", { name: "Check saved outcome" })).toBeEnabled());
    fireEvent.click(screen.getByRole("button", { name: "Check saved outcome" }));
    await waitFor(() => expect(onOpened).toHaveBeenCalledExactlyOnceWith(true));
    expect(api.getProjectOpenReceipt).toHaveBeenCalledExactlyOnceWith(original);
    expect(api.openLocalProject).toHaveBeenCalledOnce(); expect(api.chooseLocalProjectFolder).toHaveBeenCalledOnce();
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
