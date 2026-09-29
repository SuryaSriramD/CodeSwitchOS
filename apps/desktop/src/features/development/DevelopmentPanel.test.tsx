import { StrictMode } from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { DevelopmentPanel } from "./DevelopmentPanel";
import { createDevelopmentApi, type DevelopmentApi, type DevelopmentCommand, type DevelopmentGraph } from "./api";

function graph(projectId = "project-one"): DevelopmentGraph {
  return { scope: { expectedProjectId: projectId, expectedProjectRevision: 4 }, revision: 0,
    tasks: [], lastSequence: 0, context: [], executionAvailable: false };
}
function fixture() {
  const api = { graph: vi.fn().mockResolvedValue(graph()), update: vi.fn().mockImplementation(async (command: DevelopmentCommand) => {
    const current = graph(); current.revision = 1;
    if (command.operation.kind === "addTasks") current.tasks = command.operation.tasks.map(task => ({ ...task,
      workingCopyPath: "/projects/one", status: "queued", progress: "", attemptId: null, contextCursor: 0 }));
    if (command.operation.kind === "appendContext") {
      current.lastSequence = 1; current.context = [{ sequence: 1, taskId: command.operation.taskId,
        provenance: { kind: "user" }, text: command.operation.text, recordedAt: "2026-09-25T10:00:00Z" }];
    }
    return current;
  }) } satisfies DevelopmentApi;
  return { api, props: { projectId: "project-one", native: true, mode: "tasks" as const, api } };
}
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }

describe("in-app development task panel", () => {
  it("saves a scoped task without manufacturing or dispatching a live worker", async () => {
    const { api, props } = fixture(); render(<StrictMode><DevelopmentPanel {...props} /></StrictMode>);
    fireEvent.click(screen.getByText("Task notes"));
    await waitFor(() => expect(screen.getByRole("button", { name: "Add task" })).toBeEnabled());
    expect(screen.getByText(/Optional planning notes and dependencies/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Add task" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Task title" }), { target: { value: "Wire embedded editor" } });
    fireEvent.change(screen.getByRole("textbox", { name: "Instructions" }), { target: { value: "Reuse the current project store." } });
    fireEvent.click(screen.getByRole("button", { name: "Save task" }));
    await screen.findByText("Task saved.");
    expect(api.update).toHaveBeenCalledOnce();
    expect(api.update.mock.calls[0][0]).toEqual({ commandId: expect.any(String), scope: graph().scope, expectedRevision: 0,
      operation: { kind: "addTasks", tasks: [{ id: expect.any(String), title: "Wire embedded editor", instructions: "Reuse the current project store.",
        parentTaskId: null, dependsOn: [], provider: "codex", workingCopyId: "original" }] } });
    expect(screen.getByText("Queued")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /run|launch|execute/i })).not.toBeInTheDocument();
  });

  it("keeps note drafts when switching tools and stores only user-origin context", async () => {
    const { api, props } = fixture(); const view = render(<DevelopmentPanel {...props} mode="context" />);
    await waitFor(() => expect(screen.getByRole("button", { name: "Refresh project tasks" })).toBeEnabled());
    fireEvent.change(screen.getByRole("textbox", { name: "Context note" }), { target: { value: "Integrate inside CodeSwitchOS." } });
    view.rerender(<DevelopmentPanel {...props} mode="tasks" />);
    view.rerender(<DevelopmentPanel {...props} mode="context" />);
    expect(screen.getByRole("textbox", { name: "Context note" })).toHaveValue("Integrate inside CodeSwitchOS.");
    fireEvent.click(screen.getByRole("button", { name: "Save note" }));
    await screen.findByText("Context note saved.");
    expect(api.update.mock.calls[0][0].operation).toEqual({ kind: "appendContext", taskId: null, text: "Integrate inside CodeSwitchOS." });
    expect(screen.getByText("You")).toBeInTheDocument();
    expect(screen.getByText("Integrate inside CodeSwitchOS.")).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Context note" })).toHaveValue("");
  });

  it("discards a delayed old project response and clears project-specific drafts", async () => {
    const { api, props } = fixture(); const old = deferred<DevelopmentGraph>();
    api.graph.mockImplementation(projectId => projectId === "project-one" ? old.promise : Promise.resolve(graph("project-two")));
    const view = render(<DevelopmentPanel {...props} mode="context" />);
    fireEvent.change(screen.getByRole("textbox", { name: "Context note" }), { target: { value: "Private to one" } });
    view.rerender(<DevelopmentPanel {...props} projectId="project-two" mode="context" />);
    await screen.findByText("No shared context yet.");
    const reply = graph(); reply.lastSequence = 1; reply.context = [{ sequence: 1, taskId: null, provenance: { kind: "user" }, text: "Old project only", recordedAt: "2026-09-25T10:00:00Z" }];
    await act(async () => old.resolve(reply));
    expect(screen.queryByText("Old project only")).not.toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Context note" })).toHaveValue("");
    fireEvent.change(screen.getByRole("textbox", { name: "Context note" }), { target: { value: "Project two decision" } });
    // The fixture deliberately returns a crossed reply; the panel must reject it.
    fireEvent.click(screen.getByRole("button", { name: "Save note" }));
    await screen.findByRole("alert");
    expect(api.update.mock.calls[0][0].scope.expectedProjectId).toBe("project-two");
    expect(screen.queryByText("Context note saved.")).not.toBeInTheDocument();
  });

  it("does not retry a failed update and requires a refresh before another change", async () => {
    const { api, props } = fixture(); api.update.mockRejectedValue(new Error("Update reply lost"));
    render(<DevelopmentPanel {...props} mode="context" />);
    await screen.findByText("No shared context yet.");
    fireEvent.change(screen.getByRole("textbox", { name: "Context note" }), { target: { value: "Keep this draft" } });
    fireEvent.click(screen.getByRole("button", { name: "Save note" }));
    await screen.findByRole("alert");
    expect(api.update).toHaveBeenCalledOnce();
    expect(screen.getByRole("button", { name: "Save note" })).toBeDisabled();
    expect(screen.getByRole("textbox", { name: "Context note" })).toHaveValue("Keep this draft");
    fireEvent.click(screen.getByRole("button", { name: "Refresh project tasks" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Save note" })).toBeEnabled());
    expect(api.update).toHaveBeenCalledOnce();
  });

  it("does not persist fake task data in browser preview", async () => {
    const { api, props } = fixture(); render(<DevelopmentPanel {...props} native={false} />);
    expect(screen.getByText(/Open the desktop app/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Add task" })).not.toBeInTheDocument();
    expect(api.graph).not.toHaveBeenCalled();
  });

  it("adds only the selected saved note to a conversation draft with source attribution", async () => {
    const { api, props } = fixture(); const view = graph(); view.lastSequence = 2;
    view.context = [{ sequence: 1, taskId: null, provenance: { kind: "user" }, text: "Use the existing shell.\nKeep the same project.", recordedAt: "2026-09-25T10:00:00Z" },
      { sequence: 2, taskId: null, provenance: { kind: "scheduler" }, text: "Other context", recordedAt: "2026-09-25T10:01:00Z" }];
    api.graph.mockResolvedValue(view); const onUseContext = vi.fn();
    render(<DevelopmentPanel {...props} mode="context" onUseContext={onUseContext} />);
    fireEvent.click(await screen.findByRole("button", { name: "Add note #1 to chat" }));
    expect(onUseContext).toHaveBeenCalledExactlyOnceWith({ projectId: "project-one", sequence: 1,
      text: "Saved project context #1 (2026-09-25T10:00:00Z). Quoted reference material:\n\n> User note\n> Use the existing shell.\n> Keep the same project." });
    expect(api.update).not.toHaveBeenCalled();
  });
});

describe("development native API", () => {
  it("binds graph and updates to the requested project", async () => {
    const call = vi.fn().mockResolvedValue(graph());
    const api = createDevelopmentApi(true, call);
    await api.graph("project-one");
    expect(call).toHaveBeenCalledWith("get_development_graph", { request: { projectId: "project-one" } });
    await expect(api.graph("project-two")).rejects.toThrow("invalid");
  });

  it("rejects unordered and forged task context", async () => {
    const view = graph(); view.lastSequence = 2;
    view.context = [{ sequence: 2, taskId: null, provenance: { kind: "user" }, text: "Second", recordedAt: "2026-09-25T10:00:00Z" },
      { sequence: 1, taskId: null, provenance: { kind: "user" }, text: "First", recordedAt: "2026-09-25T10:00:00Z" }];
    const call = vi.fn().mockResolvedValue(view); const api = createDevelopmentApi(true, call);
    await expect(api.graph("project-one")).rejects.toThrow("invalid shared context");
    view.context = [{ sequence: 1, taskId: "missing", provenance: { kind: "task", taskId: "missing", attemptId: "spoofed" }, text: "Pretend worker", recordedAt: "2026-09-25T10:00:00Z" }];
    await expect(api.graph("project-one")).rejects.toThrow("invalid shared context");
  });
});
