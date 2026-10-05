import { useSyncExternalStore } from "react";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { IdeApi, IdeGitHistory } from "./api";
import { IdeWorkspace } from "./workspace";
import { IdeWorkbench } from "./IdeWorkbench";
import { taskHistory, terminalEvidence } from "./process-evidence.fixtures";

vi.mock("./MonacoEditor", () => ({ default: ({ content, onChange }: { content: string; onChange(value: string): void }) => <textarea aria-label="Test code editor" value={content} onChange={event => onChange(event.target.value)} /> }));
vi.mock("./TerminalPane", () => ({ default: () => <div>Terminal output</div> }));

async function fixture() {
  const session = { projectId: "one", rootPath: "/projects/one", sessionId: "terminal-one", phase: "running" as const, output: "", nextSequence: 0, reset: false, message: null };
  const api: IdeApi = { available: true,
    listDirectory: vi.fn(), readFile: vi.fn().mockResolvedValue({ projectId: "one", path: "app.ts", content: "original", version: "v1" }),
    saveFile: vi.fn().mockImplementation(async request => ({ projectId: "one", path: request.path, content: request.content, version: "v2" })),
    search: vi.fn(), gitHistory: vi.fn(), worktrees: vi.fn(),
    startTerminal: vi.fn().mockImplementation(async request=>({...session,evidence:terminalEvidence(request.requestId,session.projectId,session.sessionId)})), readTerminal: vi.fn(), writeTerminal: vi.fn(), resizeTerminal: vi.fn(),
    recoverTerminalRequest: vi.fn().mockImplementation(async request=>{
      const binding=request.workingCopy??{projectId:'one',workingCopyId:'original',rootGeneration:'root-one'};
      const history=taskHistory({...request,binding,sessionId:'unused',taskId:'unused',version:'unused'},'/bin/zsh',[],'spawnObserved');
      history.intent.descriptor.kind='ptyShell';history.intent.descriptor.definition=null;history.intent.descriptor.nativeServiceSessionId=null;
      history.intent.processRunId=session.sessionId;history.receipt.processRunId=session.sessionId;history.observations[0].source='nativeLauncher';
      return {projectId:'one',requestId:request.requestId,history,terminal:{...session,binding,evidence:{...terminalEvidence(request.requestId,'one',session.sessionId),receipt:history.receipt}},executionAvailable:false};
    }),
    stopTerminal: vi.fn().mockImplementation(async ()=>({ ...session, evidence:terminalEvidence(vi.mocked(api.startTerminal).mock.calls[0][0].requestId,session.projectId,session.sessionId), phase: "exited" })),
  };
  const workspace = new IdeWorkspace(api); workspace.bind("one", 2); await workspace.openFile("app.ts");
  function Harness() { useSyncExternalStore(workspace.subscribe, workspace.snapshot, workspace.snapshot); return <IdeWorkbench workspace={workspace} />; }
  render(<Harness />); await screen.findByRole("textbox", { name: "Test code editor" });
  return { api, workspace };
}

describe("in-app editor workflow", () => {
  it("renders and pages the structured graph, opens commit details, and preserves the editor draft", async () => {
    const { api, workspace } = await fixture();
    const newest = "a".repeat(40), middle = "b".repeat(40), oldest = "c".repeat(40);
    const first: IdeGitHistory = {
      projectId: "one", workingCopy: { projectId: "one", workingCopyId: "original", rootGeneration: "root-one" }, repositoryId: "repo-one", refsToken: "refs-one",
      commits: [
        { id: newest, parents: [middle], subject: "Polish the source control graph", author: "Graph author", authoredAt: "2026-09-26T10:00:00Z", refs: ["HEAD -> main"] },
        { id: middle, parents: [oldest], subject: "Connect repository history", author: "History author", authoredAt: "2026-09-25T10:00:00Z", refs: [] },
      ],
      nextCursor: { refsToken: "refs-one", offset: 2 },
    };
    const second: IdeGitHistory = { ...first, commits: [{ id: oldest, parents: [], subject: "Initial project", author: "Project author", authoredAt: "2026-09-24T10:00:00Z", refs: [] }], nextCursor: null };
    vi.mocked(api.gitHistory).mockResolvedValueOnce(first).mockResolvedValueOnce(second);
    vi.mocked(api.worktrees).mockResolvedValue({ projectId: "one", workingCopies: [] });
    fireEvent.change(screen.getByRole("textbox", { name: "Test code editor" }), { target: { value: "my unsaved implementation" } });
    fireEvent.click(screen.getByRole("button", { name: "Graph" }));

    const newestRow = await screen.findByRole("button", { name: "Polish the source control graph, aaaaaaaa, Graph author, current checkout" });
    expect(api.worktrees).not.toHaveBeenCalled();
    const list = screen.getByRole("list", { name: "Commit history" });
    expect(within(list).getAllByRole("button")).toHaveLength(2);
    expect(within(newestRow).getByText("main")).toBeVisible();
    expect(newestRow.querySelector("svg.commit-graph-lines path")).not.toBeNull();
    fireEvent.click(newestRow);
    const details = screen.getByRole("region", { name: "Selected commit" });
    expect(within(details).getByText(newest)).toBeVisible();
    expect(within(details).getByText("Graph author")).toBeVisible();
    expect(newestRow).toHaveAttribute("aria-pressed", "true");

    fireEvent.click(screen.getByRole("button", { name: "Load older commits" }));
    await screen.findByRole("button", { name: "Initial project, cccccccc, Project author" });
    expect(api.gitHistory).toHaveBeenLastCalledWith({ expectedProjectId: "one", expectedProjectRevision: 2, workingCopy: first.workingCopy, cursor: first.nextCursor });
    expect(within(list).getAllByRole("button")).toHaveLength(3);
    expect(screen.queryByRole("button", { name: "Load older commits" })).not.toBeInTheDocument();
    expect(within(screen.getByRole("region", { name: "Selected commit" })).getByText(newest)).toBeVisible();

    fireEvent.click(screen.getByRole("button", { name: "Editor" }));
    expect(screen.getByRole("textbox", { name: "Test code editor" })).toHaveValue("my unsaved implementation");
    expect(workspace.dirtyCount).toBe(1);
    expect(api.saveFile).not.toHaveBeenCalled();
  });

  it("loads worktrees on demand and keeps a pending catalogue from blocking the graph", async () => {
    const { api } = await fixture();
    let rejectCopies!: (error: Error) => void;
    vi.mocked(api.worktrees).mockReturnValue(new Promise((_, reject) => { rejectCopies = reject; }));
    vi.mocked(api.gitHistory).mockResolvedValue({ projectId: "one", workingCopy: { projectId: "one", workingCopyId: "original", rootGeneration: "root" }, repositoryId: "repo", refsToken: "refs", nextCursor: null,
      commits: [{ id: "a".repeat(40), parents: [], subject: "Visible immediately", author: "Author", authoredAt: "2026-09-26T10:00:00Z", refs: [] }] });
    expect(api.worktrees).not.toHaveBeenCalled(); expect(api.gitHistory).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Worktrees" }));
    await screen.findByText("Reading working copies…");
    expect(api.worktrees).toHaveBeenCalledOnce(); expect(api.gitHistory).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Graph" }));
    await screen.findByRole("button", { name: "Visible immediately, aaaaaaaa, Author" });
    expect(screen.queryByText("Reading working copies…")).not.toBeInTheDocument();
    await act(async () => { rejectCopies(new Error("Catalogue mount unavailable")); });
    expect(screen.queryByText("Catalogue mount unavailable")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Refresh repository history" })).toBeEnabled();
  });

  it("keeps a rejected edit visible and requires an explicit discard before reloading disk content", async () => {
    const { api } = await fixture();
    fireEvent.change(screen.getByRole("textbox", { name: "Test code editor" }), { target: { value: "my unsaved edit" } });
    vi.mocked(api.saveFile).mockRejectedValueOnce(new Error("Another process changed this file."));
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await screen.findByText("Another process changed this file.");
    expect(screen.getByRole("textbox", { name: "Test code editor" })).toHaveValue("my unsaved edit");
    fireEvent.click(screen.getByRole("button", { name: "Reload from disk" }));
    fireEvent.click(screen.getByRole("button", { name: "Keep editing" }));
    expect(screen.getByRole("textbox", { name: "Test code editor" })).toHaveValue("my unsaved edit");
    vi.mocked(api.readFile).mockResolvedValueOnce({ projectId: "one", path: "app.ts", content: "external disk edit", version: "external-v2" });
    fireEvent.click(screen.getByRole("button", { name: "Reload from disk" }));
    fireEvent.click(screen.getByRole("button", { name: "Discard and reload" }));
    await waitFor(() => expect(screen.getByRole("textbox", { name: "Test code editor" })).toHaveValue("external disk edit"));
    expect(api.saveFile).toHaveBeenCalledOnce();
  });

  it("offers an explicit terminal start and lets editor saves join the human workspace session", async () => {
    const { api } = await fixture();
    fireEvent.change(screen.getByRole("textbox", { name: "Test code editor" }), { target: { value: "changed" } });
    fireEvent.click(screen.getByRole("button", { name: "Show terminal" }));
    expect(api.startTerminal).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Start terminal" }));
    await screen.findByRole("button", { name: "Stop terminal" });
    expect(screen.getByRole("button", { name: "Save" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "Close app.ts" }));
    expect(screen.getByRole("button", { name: "Save and close" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(api.saveFile).toHaveBeenCalledOnce());
    fireEvent.click(screen.getByRole("button", { name: "Stop terminal" }));
    expect(api.startTerminal).toHaveBeenCalledExactlyOnceWith({ expectedProjectId: "one", expectedProjectRevision: 2, requestId: expect.any(String), rows: 24, cols: 80 });
  });
});


it('offers explicit original terminal recovery and blocks replacement launch after a lost reply',async()=>{
 const {api,workspace}=await fixture();vi.mocked(api.startTerminal).mockRejectedValueOnce(Error('Reply unavailable'));
 fireEvent.click(screen.getByRole('button',{name:'Show terminal'}));fireEvent.click(screen.getByRole('button',{name:'Start terminal'}));
 const recover=await screen.findByRole('button',{name:'Recover original terminal request'});
 expect(screen.getByRole('button',{name:'Start terminal'})).toBeDisabled();
 const original=vi.mocked(api.startTerminal).mock.calls[0][0];fireEvent.click(recover);
 await screen.findByRole('button',{name:'Stop terminal'});expect(api.recoverTerminalRequest).toHaveBeenCalledExactlyOnceWith(original);expect(api.startTerminal).toHaveBeenCalledOnce();
 expect(workspace.terminalRecoveryRequired).toBe(false);
});

it('keeps read-only original inspection available while the start reply is pending',async()=>{
 const {api}=await fixture();vi.mocked(api.startTerminal).mockReturnValueOnce(new Promise(()=>{}));
 api.inspectTerminalRequest=vi.fn().mockImplementation(async request=>({...request,history:null,terminal:null,executionAvailable:false}));
 api.stopTerminalRequest=vi.fn().mockImplementation(async request=>({...request,found:true,stopRequested:true,executionAvailable:false}));
 fireEvent.click(screen.getByRole('button',{name:'Show terminal'}));fireEvent.click(screen.getByRole('button',{name:'Start terminal'}));
 const inspect=await screen.findByRole('button',{name:'Inspect original terminal request'});
 expect(inspect).toBeEnabled();expect(screen.getByRole('button',{name:'Recover original terminal request'})).toBeEnabled();
 fireEvent.click(inspect);await screen.findByText('No result observed yet. The original request remains unresolved.');
 expect(api.startTerminal).toHaveBeenCalledOnce();expect(api.inspectTerminalRequest).toHaveBeenCalledOnce();
 expect(inspect).toBeEnabled();expect(screen.getByRole('button',{name:'Recover original terminal request'})).toBeEnabled();
 fireEvent.click(screen.getByRole('button',{name:'Stop original terminal request'}));
 await screen.findByText('Stop requested. Inspect the original request for its outcome.');
 expect(api.startTerminal).toHaveBeenCalledOnce();expect(api.stopTerminalRequest).toHaveBeenCalledOnce();
});


it('keeps terminal output separate from scrollable status, errors and history', async () => {
  const { workspace } = await fixture();
  fireEvent.click(screen.getByRole('button', { name: 'Show terminal' }));
  fireEvent.click(screen.getByRole('button', { name: 'Start terminal' }));
  await screen.findByRole('button', { name: 'Stop terminal' });
  await act(async () => workspace.reportTerminalError(Error('Original terminal permission failed')));
  const context = screen.getByRole('region', { name: 'Terminal status and history' });
  expect(context).toHaveAttribute('tabindex', '0');
  expect(within(context).getByRole('alert')).toHaveTextContent('Original terminal permission failed');
  expect(within(context).getByText('Retained process history')).toBeInTheDocument();
  expect(within(context).getByRole('region', { name: 'Shell session observation' })).toBeInTheDocument();
  const output = await screen.findByText('Terminal output');
  expect(context).not.toContainElement(output);
  expect(output.closest('.ide-terminal-view')).not.toBeNull();
  expect(context).not.toContainElement(screen.getByRole('button', { name: 'Stop terminal' }));
});
