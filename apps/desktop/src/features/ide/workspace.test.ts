import { describe, expect, it, vi } from "vitest";
import type { IdeApi, IdeDirectory, IdeEntryRequest, IdeEntryRecovery, IdeFile, IdeGitHistory, IdeTerminal, TerminalRequestInspection } from "./api";
import type { TerminalStartInput } from "@codeswitchos/shared";
import { IdeWorkspace } from "./workspace";
import { taskHistory, terminalEvidence } from "./process-evidence.fixtures";

function deferred<T>() { let resolve!: (value: T) => void, reject!: (error: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { resolve, reject, promise }; }
function file(projectId = "one", content = "original", version = "v1"): IdeFile { return { projectId, path: "src/app.ts", content, version }; }
function terminal(projectId = "one", requestId = "fixture-request", sessionId = `shell-${projectId}`): IdeTerminal { return { evidence: terminalEvidence(requestId, projectId, sessionId), projectId, rootPath: `/projects/${projectId}`, sessionId, phase: "running", output: "", nextSequence: 0, reset: false, message: null, observation:{startedAtMs:1000,endedAtMs:null,durationMs:null,exitCode:null,signal:null,commandCoverage:"unstructured",outputCoverage:"partial"} }; }
function history(projectId = "one", ids = ["abc123"], hasMore = false): IdeGitHistory {
  return { projectId, workingCopy: { projectId, workingCopyId: "original", rootGeneration: "original-root" }, repositoryId: `${projectId}-repository`, refsToken: "refs-current", nextCursor: hasMore ? { refsToken: "refs-current", offset: ids.length } : null,
    commits: ids.map(id => ({ id, parents: [], subject: `Commit ${id}`, author: "Example author", authoredAt: "2026-09-26T10:00:00Z", refs: [] })) };
}
function inspection(input:TerminalStartInput, supplied?:IdeTerminal):TerminalRequestInspection {
  const binding=input.workingCopy??{projectId:input.expectedProjectId,workingCopyId:'original',rootGeneration:'root-one'};
  const live={...(supplied??terminal(input.expectedProjectId,input.requestId)),binding};
  const history=taskHistory({...input,binding,sessionId:'unused',taskId:'unused',version:'unused'},'/bin/zsh',[], live.phase==='exited'?'leaderExited':'spawnObserved');
  history.intent.descriptor.kind='ptyShell';history.intent.descriptor.definition=null;history.intent.descriptor.nativeServiceSessionId=null;
  history.intent.processRunId=live.sessionId;history.receipt.processRunId=live.sessionId;
  history.observations[0].source=live.phase==='exited'?'nativeWaitid':'nativeLauncher';
  live.evidence={...live.evidence!,receipt:history.receipt};
  return {projectId:input.expectedProjectId,requestId:input.requestId,history,terminal:live,executionAvailable:false};
 }

function fixture() {
  const api: IdeApi = {
    available: true,
    listDirectory: vi.fn().mockImplementation(async request => ({ projectId: request.expectedProjectId, path: request.path, entries: [], truncated: false })),
    readFile: vi.fn().mockImplementation(async request => ({ ...file(request.expectedProjectId), path: request.path })),
    saveFile: vi.fn().mockImplementation(async request => ({ ...file(request.expectedProjectId, request.content, "v2"), path: request.path })),
    search: vi.fn().mockImplementation(async request => ({ projectId: request.expectedProjectId, matches: [], truncated: false })),
    gitHistory: vi.fn().mockImplementation(async request => ({ ...history(request.expectedProjectId), ...(request.workingCopy ? { workingCopy: request.workingCopy } : {}) })),
    worktrees: vi.fn().mockImplementation(async request => ({ projectId: request.expectedProjectId, workingCopies: [] })),
    startTerminal: vi.fn().mockImplementation(async request => terminal(request.expectedProjectId, request.requestId)),
    recoverTerminalRequest: vi.fn().mockImplementation(async request => inspection(request)),
    readTerminal: vi.fn().mockImplementation(async request => terminal(request.projectId, vi.mocked(api.startTerminal).mock.calls.slice().reverse().find(([input]) => input.expectedProjectId===request.projectId)?.[0].requestId)),
    writeTerminal: vi.fn().mockResolvedValue(undefined), resizeTerminal: vi.fn().mockResolvedValue(undefined),
    stopTerminal: vi.fn().mockImplementation(async request => ({ ...terminal(request.projectId, vi.mocked(api.startTerminal).mock.calls.slice().reverse().find(([input]) => input.expectedProjectId===request.projectId)?.[0].requestId), phase: "exited" })),
  };
  const workspace = new IdeWorkspace(api); workspace.bind("one", 4);
  return { api, workspace };
}

function fileRecovery(input:IdeEntryRequest,phase:IdeEntryRecovery["phase"]="completed",writeFenceRetained=false):IdeEntryRecovery {
  return {request:{projectId:input.expectedProjectId,originalProjectRevision:input.expectedProjectRevision,requestedBinding:input.workingCopy??null,commandId:input.commandId,operation:input.operation},binding:input.workingCopy??{projectId:input.expectedProjectId,workingCopyId:"original",rootGeneration:"root-one"},revision:4,phase,result:phase==="completed"?{projectId:input.expectedProjectId,commandId:input.commandId,path:input.operation.path,destination:input.operation.kind==="rename"?input.operation.destination:null}:null,detail:null,writeFenceRetained,originalCoreMatches:true,executionAvailable:false};
}

describe("durable original Explorer request recovery",()=>{
  it.each(["invalid path","stale project revision"])("clears only the exact live non-admission response for %s",async detail=>{
    const {api,workspace}=fixture();
    api.changeEntry=vi.fn().mockImplementation(async input=>({status:"notAdmitted",request:fileRecovery(input).request,detail}));
    expect(await workspace.changeEntry({kind:"createFile",path:"../invalid"})).toBe(false);
    expect(workspace.fileRequest).toBeNull();expect(workspace.fileOperationBusy).toBe(false);expect(workspace.error).toBe(detail);
    vi.mocked(api.changeEntry).mockImplementation(async input=>fileRecovery(input).result!);
    expect(await workspace.changeEntry({kind:"createFile",path:"valid.txt"})).toBe(true);expect(api.changeEntry).toHaveBeenCalledTimes(2);
  });
  it("retains uncertainty if a typed non-admission reply is lost",async()=>{
    const {api,workspace}=fixture();
    api.changeEntry=vi.fn().mockImplementation(async input=>{ const reply={status:"notAdmitted",request:fileRecovery(input).request,detail:"Invalid path"};expect(reply.request.commandId).toBe(input.commandId);throw Error("Reply lost after native non-admission"); });
    await workspace.changeEntry({kind:"createFile",path:"../invalid"});const original=workspace.fileRequest!.input;
    api.inspectEntryChange=vi.fn().mockResolvedValue(null);await workspace.inspectFileOperation();
    expect(workspace.fileOperationBusy).toBe(true);expect(workspace.fileRequest?.input).toEqual(original);
    await workspace.changeEntry({kind:"createFile",path:"valid.txt"});expect(api.changeEntry).toHaveBeenCalledOnce();
  });
  it.each(["command","revision","operation","binding"])("refuses a non-admission response with changed %s",async field=>{
    const {api,workspace}=fixture();api.changeEntry=vi.fn().mockImplementation(async input=>{
      const request=fileRecovery(input).request;
      if(field==="command")request.commandId="another";if(field==="revision")request.originalProjectRevision++;if(field==="operation")request.operation={kind:"createDirectory",path:"other"};if(field==="binding")request.requestedBinding={projectId:"one",workingCopyId:"other",rootGeneration:"other"};
      return {status:"notAdmitted",request,detail:"Not admitted"};
    });
    await workspace.changeEntry({kind:"createFile",path:"new.txt"});expect(workspace.fileOperationBusy).toBe(true);expect(workspace.fileRequest).not.toBeNull();
  });
  it("checks native recovery before admitting a new request after restart",async()=>{
    const {api,workspace}=fixture();api.changeEntry=vi.fn();
    const original:IdeEntryRequest={expectedProjectId:"one",expectedProjectRevision:2,commandId:"older-original",operation:{kind:"createFile",path:"pending.txt"}};
    api.entryChangeRecovery=vi.fn().mockResolvedValue(fileRecovery(original,"unknown",true));
    expect(await workspace.changeEntry({kind:"createFile",path:"another.txt"})).toBe(false);
    expect(api.changeEntry).not.toHaveBeenCalled();expect(workspace.fileRequest?.input.commandId).toBe("older-original");
  });
  it("retains a lost reply across navigation and resolves the original without dispatching twice",async()=>{
    const {api,workspace}=fixture();await workspace.openFile("src/app.ts");
    api.changeEntry=vi.fn().mockRejectedValue(Error("lost native reply"));
    await workspace.changeEntry({kind:"rename",path:"src",destination:"lib",expectedVersion:"original"});
    const input=vi.mocked(api.changeEntry).mock.calls[0][0];
    expect(workspace.fileOperationBusy).toBe(true);
    workspace.bind("two",7);expect(workspace.fileRequest).toBeNull();
    workspace.bind("one",9);expect(workspace.fileRequest?.input).toEqual(input);
    api.inspectEntryChange=vi.fn().mockResolvedValue(fileRecovery(input));
    await workspace.inspectFileOperation();
    expect(api.inspectEntryChange).toHaveBeenCalledExactlyOnceWith({projectId:"one",commandId:input.commandId});
    expect(api.changeEntry).toHaveBeenCalledOnce();expect(workspace.fileOperationBusy).toBe(false);
    expect(workspace.documents[0].path).toBe("lib/app.ts");
    await workspace.inspectFileOperation();expect(workspace.documents[0].path).toBe("lib/app.ts");
  });
  it("unknown or absent original evidence cannot unblock or replace a request",async()=>{
    const {api,workspace}=fixture();api.changeEntry=vi.fn().mockRejectedValue(Error("interrupted"));
    await workspace.changeEntry({kind:"createFile",path:"new.txt"});
    const input=vi.mocked(api.changeEntry).mock.calls[0][0];
    api.inspectEntryChange=vi.fn().mockResolvedValue(null);await workspace.inspectFileOperation();
    expect(workspace.fileOperationBusy).toBe(true);
    vi.mocked(api.inspectEntryChange).mockResolvedValue(fileRecovery(input,"unknown",true));await workspace.inspectFileOperation();
    expect(await workspace.changeEntry({kind:"createFile",path:"another.txt"})).toBe(false);
    expect(api.changeEntry).toHaveBeenCalledOnce();expect(workspace.fileRequest?.input.commandId).toBe(input.commandId);
    workspace.dismissFileOperation();expect(workspace.fileRequest).not.toBeNull();
  });
  it("read-only recovery can settle a reply still pending and a late rejection does not refence it",async()=>{
    const {api,workspace}=fixture(),reply=deferred<Awaited<ReturnType<NonNullable<IdeApi["changeEntry"]>>>>();
    api.changeEntry=vi.fn().mockReturnValue(reply.promise);
    const changing=workspace.changeEntry({kind:"createDirectory",path:"new-dir"});
    const input=vi.mocked(api.changeEntry).mock.calls[0][0];
    api.inspectEntryChange=vi.fn().mockResolvedValue(fileRecovery(input));await workspace.inspectFileOperation();
    expect(workspace.fileOperationBusy).toBe(false);
    reply.reject(Error("late transport rejection"));await changing;
    expect(workspace.fileOperationBusy).toBe(false);expect(workspace.fileRequest?.error).toBeNull();
  });
  it("discovers the native original after restart without substituting the current revision",async()=>{
    const {api,workspace}=fixture();workspace.bind("one",12);
    const original:IdeEntryRequest={expectedProjectId:"one",expectedProjectRevision:4,commandId:"original-command",operation:{kind:"trash",path:"old.txt",expectedVersion:"before"}};
    api.entryChangeRecovery=vi.fn().mockResolvedValue(fileRecovery(original,"unknown",true));
    api.inspectEntryChange=vi.fn().mockResolvedValue(fileRecovery(original,"unknown",true));
    await workspace.discoverFileOperation();expect(workspace.fileRequest?.input.expectedProjectRevision).toBe(4);
    await workspace.inspectFileOperation();expect(api.inspectEntryChange).toHaveBeenCalledWith({projectId:"one",commandId:"original-command"});
    expect(workspace.fileOperationBusy).toBe(true);
  });
  it("rejects changed request and older recovery receipts without releasing uncertainty",async()=>{
    const {api,workspace}=fixture();api.changeEntry=vi.fn().mockRejectedValue(Error("lost"));
    await workspace.changeEntry({kind:"createFile",path:"new.txt"});const input=vi.mocked(api.changeEntry).mock.calls[0][0];
    const unknown=fileRecovery(input,"unknown",true);api.inspectEntryChange=vi.fn().mockResolvedValue(unknown);await workspace.inspectFileOperation();
    vi.mocked(api.inspectEntryChange).mockResolvedValue({...fileRecovery(input),revision:3});await workspace.inspectFileOperation();
    expect(workspace.fileOperationBusy).toBe(true);expect(workspace.fileRequest?.view?.revision).toBe(4);
    const changed=fileRecovery({...input,operation:{kind:"createDirectory",path:"different"}});vi.mocked(api.inspectEntryChange).mockResolvedValue(changed);await workspace.inspectFileOperation();
    expect(workspace.fileOperationBusy).toBe(true);expect(workspace.fileRequest?.view?.phase).toBe("unknown");
  });
  it("keeps edits made while a Trash request is pending",async()=>{
    const {api,workspace}=fixture();await workspace.openFile("src/app.ts");
    const reply=deferred<Awaited<ReturnType<NonNullable<IdeApi["changeEntry"]>>>>();api.changeEntry=vi.fn().mockReturnValue(reply.promise);
    const changing=workspace.changeEntry({kind:"trash",path:"src/app.ts",expectedVersion:"v1"});
    workspace.editFile("src/app.ts","newer unsaved work");const input=vi.mocked(api.changeEntry).mock.calls[0][0];
    reply.resolve(fileRecovery(input).result!);await changing;
    expect(workspace.documents[0]).toMatchObject({content:"newer unsaved work",diskChanged:true});
    expect(workspace.documents[0].error).toContain("Trash");
  });
});

describe("embedded IDE project authority and buffers", () => {
  it("ignores a late file and directory response after switching projects", async () => {
    const { api, workspace } = fixture(), read = deferred<IdeFile>(), directory = deferred<IdeDirectory>();
    vi.mocked(api.readFile).mockReturnValueOnce(read.promise); vi.mocked(api.listDirectory).mockReturnValueOnce(directory.promise);
    const open = workspace.openFile("src/app.ts"), load = workspace.loadDirectory();
    workspace.bind("two", 7);
    read.resolve(file("one")); directory.resolve({ projectId: "one", path: "", entries: [{ name: "private.txt", path: "private.txt", kind: "file", size: 4 }], truncated: false });
    await Promise.all([open, load]);
    expect(workspace.documents).toEqual([]); expect(workspace.directory).toBeNull(); expect(workspace.error).toBeNull();
    await workspace.openFile("src/app.ts");
    expect(workspace.activeDocument?.projectId).toBe("two");
    expect(api.readFile).toHaveBeenLastCalledWith({ expectedProjectId: "two", expectedProjectRevision: 7, path: "src/app.ts" });
  });

  it("retains independent dirty buffers when returning to a project", async () => {
    const { workspace } = fixture();
    await workspace.openFile("src/app.ts"); workspace.editFile("src/app.ts", "one's unsaved code");
    workspace.bind("two", 7); await workspace.openFile("src/app.ts");
    expect(workspace.activeDocument?.content).toBe("original"); workspace.editFile("src/app.ts", "two's unsaved code");
    workspace.bind("one", 5); expect(workspace.activeDocument?.content).toBe("one's unsaved code");
    expect(workspace.dirtyCount).toBe(1); expect(workspace.activeDocument?.savedContent).toBe("original");
    workspace.bind("two", 8); expect(workspace.activeDocument?.content).toBe("two's unsaved code");
  });

  it("keeps edits made while save is in flight dirty and advances the disk version", async () => {
    const { api, workspace } = fixture(), saved = deferred<IdeFile>();
    await workspace.openFile("src/app.ts"); workspace.editFile("src/app.ts", "first edit");
    vi.mocked(api.saveFile).mockReturnValueOnce(saved.promise);
    const save = workspace.saveFile("src/app.ts"); workspace.editFile("src/app.ts", "second edit");
    expect(api.saveFile).toHaveBeenCalledExactlyOnceWith({ expectedProjectId: "one", expectedProjectRevision: 4, path: "src/app.ts", content: "first edit", expectedVersion: "v1" });
    saved.resolve(file("one", "first edit", "v2")); await save;
    expect(workspace.activeDocument).toMatchObject({ content: "second edit", savedContent: "first edit", version: "v2", saving: false });
    await workspace.saveFile("src/app.ts");
    expect(api.saveFile).toHaveBeenLastCalledWith(expect.objectContaining({ content: "second edit", expectedVersion: "v2" }));
    expect(workspace.dirty).toBe(false);
  });

  it("preserves a draft on external changes and rejected optimistic save, then reloads only explicitly", async () => {
    const { api, workspace } = fixture(); await workspace.openFile("src/app.ts"); workspace.editFile("src/app.ts", "my edit");
    vi.mocked(api.readFile).mockResolvedValue(file("one", "external edit", "v2"));
    await workspace.refreshActiveFile();
    expect(workspace.activeDocument).toMatchObject({ content: "my edit", version: "v1", diskChanged: true });
    vi.mocked(api.saveFile).mockRejectedValueOnce(new Error("File changed since it was opened. Reload first."));
    expect(await workspace.saveFile("src/app.ts")).toBe(false);
    expect(workspace.activeDocument?.content).toBe("my edit"); expect(workspace.activeDocument?.error).toMatch(/File changed/);
    workspace.requestReload("src/app.ts"); expect(workspace.activeDocument?.content).toBe("my edit");
    await workspace.reloadFile("src/app.ts");
    expect(workspace.activeDocument).toMatchObject({ content: "external edit", version: "v2", diskChanged: false, error: null });
  });

  it("does not replace a completed save with an older background read", async () => {
    const { api, workspace } = fixture(), staleRead = deferred<IdeFile>();
    await workspace.openFile("src/app.ts"); vi.mocked(api.readFile).mockReturnValueOnce(staleRead.promise);
    const refresh = workspace.refreshActiveFile();
    workspace.editFile("src/app.ts", "newly saved"); await workspace.saveFile("src/app.ts");
    staleRead.resolve(file("one", "original", "v1")); await refresh;
    expect(workspace.activeDocument).toMatchObject({ content: "newly saved", savedContent: "newly saved", version: "v2" });
  });

  it("does not let a successful save-and-close in another project close this project's same named file", async () => {
    const { api, workspace } = fixture(), saved = deferred<IdeFile>();
    await workspace.openFile("src/app.ts"); workspace.editFile("src/app.ts", "saved in one");
    vi.mocked(api.saveFile).mockReturnValueOnce(saved.promise); const save = workspace.saveAndClose("src/app.ts");
    workspace.bind("two", 8); await workspace.openFile("src/app.ts");
    saved.resolve(file("one", "saved in one", "v2")); await save;
    expect(workspace.activeDocument?.projectId).toBe("two"); expect(workspace.documents).toHaveLength(1);
    workspace.bind("one", 5); expect(workspace.activeDocument?.savedContent).toBe("saved in one");
  });

  it("rejects wrong-project reads and save confirmations without losing the original buffer", async () => {
    const { api, workspace } = fixture(); vi.mocked(api.readFile).mockResolvedValueOnce(file("other"));
    await workspace.openFile("src/app.ts"); expect(workspace.documents).toHaveLength(0); expect(workspace.error).toMatch(/another project/);
    await workspace.openFile("src/app.ts"); workspace.editFile("src/app.ts", "my changes");
    vi.mocked(api.saveFile).mockResolvedValueOnce(file("other", "my changes", "v2"));
    expect(await workspace.saveFile("src/app.ts")).toBe(false);
    expect(workspace.activeDocument).toMatchObject({ content: "my changes", savedContent: "original", version: "v1" });
  });

  it("keeps a human terminal in its original project and lets the native gate decide whether saves can join it", async () => {
    const { api, workspace } = fixture(); await workspace.openFile("src/app.ts"); workspace.editFile("src/app.ts", "my edit");
    await workspace.startTerminal(); expect(workspace.terminalOwnsProject).toBe(true);
    await workspace.saveFile("src/app.ts"); expect(api.saveFile).toHaveBeenCalledOnce();
    workspace.bind("two", 8);
    expect(workspace.terminal).toBeNull(); expect(workspace.terminalOwnsProject).toBe(false);
    expect(api.stopTerminal).not.toHaveBeenCalled();
    workspace.bind("one", 4);
    expect(workspace.terminal?.sessionId).toBe("shell-one"); expect(workspace.terminalOwnsProject).toBe(true);
    await workspace.stopTerminal(); expect(workspace.terminalOwnsProject).toBe(false);
    workspace.editFile("src/app.ts", "after terminal exit"); await workspace.saveFile("src/app.ts"); expect(api.saveFile).toHaveBeenCalledTimes(2);
  });

  it("retains a terminal whose start finishes after switching projects without surfacing it in the new project", async () => {
    const { api, workspace } = fixture(), start = deferred<IdeTerminal>();
    vi.mocked(api.startTerminal).mockReturnValueOnce(start.promise);
    const pending = workspace.startTerminal(); workspace.bind("two", 8); start.resolve(terminal("one", vi.mocked(api.startTerminal).mock.calls[0][0].requestId)); await pending;
    expect(api.stopTerminal).not.toHaveBeenCalled();
    expect(workspace.terminal).toBeNull();
    workspace.bind("one", 4);
    expect(workspace.terminal).toMatchObject({ projectId: "one", sessionId: "shell-one", phase: "running" });
    expect(workspace.terminalStarting).toBe(false); expect(workspace.terminalOwnsProject).toBe(true);
  });

  it("keeps independent project terminals and stops only the explicitly selected session", async () => {
    const { api, workspace } = fixture();
    await workspace.startTerminal(); workspace.bind("two", 8); await workspace.startTerminal();
    expect(workspace.terminal).toMatchObject({ projectId: "two", sessionId: "shell-two", phase: "running" });
    await workspace.stopTerminal();
    expect(api.stopTerminal).toHaveBeenCalledExactlyOnceWith({ projectId: "two", sessionId: "shell-two" });
    workspace.bind("one", 4);
    expect(workspace.terminal).toMatchObject({ projectId: "one", sessionId: "shell-one", phase: "running" });
    expect(workspace.terminalOwnsProject).toBe(true);
    await workspace.stopTerminal(); expect(workspace.terminalOwnsProject).toBe(false);
  });

  it("settles terminal startup when the same project's revision changes in flight", async () => {
    const { api, workspace } = fixture(), start = deferred<IdeTerminal>();
    vi.mocked(api.startTerminal).mockReturnValueOnce(start.promise); const pending = workspace.startTerminal();
    workspace.bind("one", 5); await workspace.startTerminal();
    expect(api.startTerminal).toHaveBeenCalledOnce();
    start.resolve(terminal("one", vi.mocked(api.startTerminal).mock.calls[0][0].requestId)); await pending;
    expect(workspace.terminalStarting).toBe(false); expect(workspace.terminalOwnsProject).toBe(true);
    expect(api.stopTerminal).not.toHaveBeenCalled();
  });

  it("settles rejected terminal startup after a same-project revision change", async () => {
    const { api, workspace } = fixture(), start = deferred<IdeTerminal>();
    vi.mocked(api.startTerminal).mockReturnValueOnce(start.promise); const pending = workspace.startTerminal();
    workspace.bind("one", 5); start.reject(new Error("Project revision changed")); await pending;
    expect(workspace.terminalStarting).toBe(false); expect(workspace.terminalError).toBe("Project revision changed");
    await workspace.startTerminal(); expect(api.startTerminal).toHaveBeenCalledOnce();
    await workspace.recoverTerminalStart(); expect(workspace.terminalOwnsProject).toBe(true);
    expect(api.recoverTerminalRequest).toHaveBeenLastCalledWith(vi.mocked(api.startTerminal).mock.calls[0][0]); expect(api.startTerminal).toHaveBeenCalledOnce();
  });

  it("does not display results for a superseded search term", async () => {
    const { api, workspace } = fixture(), search = deferred<Awaited<ReturnType<IdeApi["search"]>>>();
    vi.mocked(api.search).mockReturnValueOnce(search.promise); workspace.setSearchQuery("before"); const pending = workspace.search(false);
    workspace.setSearchQuery("after"); search.resolve({ projectId: "one", matches: [{ path: "src/app.ts", line: 1, column: 1, text: "before" }], truncated: false }); await pending;
    expect(workspace.searchResult).toBeNull(); expect(workspace.searchLoading).toBe(false);
  });

  it("requires an explicit discard for dirty tabs and does not auto-start shells", async () => {
    const { api, workspace } = fixture(); await workspace.openFile("src/app.ts"); workspace.editFile("src/app.ts", "dirty");
    workspace.requestClose("src/app.ts"); expect(workspace.closePending).toBe("src/app.ts"); expect(workspace.documents).toHaveLength(1);
    workspace.cancelClose(); expect(workspace.documents).toHaveLength(1);
    workspace.setTerminalVisible(true); expect(api.startTerminal).not.toHaveBeenCalled();
    workspace.closeFile("src/app.ts"); expect(workspace.documents).toHaveLength(0);
  });
  it("refreshes inactive open files while preserving dirty buffers", async () => {
    const { api, workspace } = fixture();
    await workspace.openFile("src/a.ts"); workspace.editFile("src/a.ts", "my draft"); await workspace.openFile("src/b.ts");
    vi.mocked(api.readFile).mockImplementation(async request => ({ projectId: "one", path: request.path, content: "external", version: "v3" }));
    await workspace.refreshFiles();
    expect(workspace.documents.find(file => file.path === "src/a.ts")).toMatchObject({ content: "my draft", diskChanged: true });
    expect(workspace.documents.find(file => file.path === "src/b.ts")).toMatchObject({ content: "external", version: "v3", diskChanged: false });
  });

  it("refuses folder mutations containing dirty buffers and reconciles a late rename only in its original project", async () => {
    const { api, workspace } = fixture();
    api.changeEntry = vi.fn().mockImplementation(async request => ({ projectId: request.expectedProjectId, commandId: request.commandId, path: request.operation.path, destination: "lib" }));
    await workspace.openFile("src/app.ts"); workspace.editFile("src/app.ts", "draft");
    expect(await workspace.changeEntry({ kind: "rename", path: "src", destination: "lib", expectedVersion: "v1" })).toBe(false);
    expect(api.changeEntry).not.toHaveBeenCalled(); await workspace.saveAll();
    const response = deferred<Awaited<ReturnType<NonNullable<IdeApi["changeEntry"]>>>>(); let request: Parameters<NonNullable<IdeApi["changeEntry"]>>[0];
    vi.mocked(api.changeEntry).mockImplementationOnce(value => { request = value; return response.promise; });
    const pending = workspace.changeEntry({ kind: "rename", path: "src", destination: "lib", expectedVersion: "v1" });
    workspace.bind("two", 7); await workspace.openFile("src/app.ts");
    response.resolve({ projectId: "one", commandId: request!.commandId, path: "src", destination: "lib" }); await pending;
    expect(workspace.activeDocument?.path).toBe("src/app.ts"); workspace.bind("one", 5); expect(workspace.activeDocument?.path).toBe("lib/app.ts");
  });

  it("restores only an exact working-copy generation and keeps other recovered text available", async () => {
    const { api, workspace } = fixture();
    const binding = { projectId: "one", workingCopyId: "original", rootGeneration: "current" };
    api.watchStart = vi.fn().mockResolvedValue({ watchId: "watch", binding, sequence: 0, changes: [], rescan: false, error: null });
    workspace.recoverableDrafts = ["current", "replaced-root"].map(rootGeneration => ({ binding: { ...binding, rootGeneration }, path: "src/recovered.ts", content: "saved draft " + rootGeneration, baseContent: "original", baseVersion: "v1", selectionLine: 3 }));
    await workspace.startWatching();
    expect(workspace.activeDocument).toMatchObject({ content: "saved draft current", recovered: true, selectionLine: 3 });
    expect(workspace.recoverableDrafts).toHaveLength(1); expect(workspace.recoverableDrafts[0].binding.rootGeneration).toBe("replaced-root");
    workspace.stopWatching();
  });

  it("applies cross-file rename to buffers together and rejects changed source without partial edits", async () => {
    const { api, workspace } = fixture(); await workspace.openFile("src/app.ts");
    const changes = ["src/app.ts", "src/other.ts"].map(path => ({ path, content: "original", hash: "hash", edits: [{ start: 0, length: 8, text: "renamed" }] }));
    vi.mocked(api.readFile).mockResolvedValueOnce({ ...file(), path: "src/other.ts", content: "external" });
    expect(await workspace.applyLanguageEdits(changes)).toBe(false); expect(workspace.activeDocument?.content).toBe("original"); expect(workspace.documents).toHaveLength(1);
    expect(await workspace.applyLanguageEdits(changes)).toBe(true); expect(workspace.documents.map(file => file.content)).toEqual(["renamed", "renamed"]); expect(api.saveFile).not.toHaveBeenCalled();
  });

});

describe("structured repository history", () => {
  it("loads history without discovering working copies and publishes it while a catalogue read is pending", async () => {
    const { api, workspace } = fixture(), copies = deferred<Awaited<ReturnType<IdeApi["worktrees"]>>>();
    await workspace.refreshHistory();
    expect(api.worktrees).not.toHaveBeenCalled();
    vi.mocked(api.worktrees).mockReturnValueOnce(copies.promise);
    const catalogue = workspace.refreshWorkingCopies();
    await workspace.refreshHistory();
    expect(workspace.history?.commits[0].id).toBe("abc123");
    expect(workspace.historyLoading).toBe(false);
    expect(workspace.workingCopiesLoading).toBe(true);
    copies.reject(new Error("Unavailable worktree mount")); await catalogue;
    expect(workspace.workingCopiesError).toBe("Unavailable worktree mount");
    expect(workspace.historyError).toBeNull();
    expect(workspace.history?.commits[0].id).toBe("abc123");
  });

  it("keeps catalogue results and errors independent of failed history", async () => {
    const { api, workspace } = fixture();
    const copies = [{ id: "copy", workingCopyId: "original", name: "Original", path: "/projects/one", kind: "original" as const, writable: true, blockedReason: null }];
    vi.mocked(api.worktrees).mockResolvedValueOnce({ projectId: "one", workingCopies: copies });
    vi.mocked(api.gitHistory).mockRejectedValueOnce(new Error("History read failed"));
    await Promise.all([workspace.refreshHistory(), workspace.refreshWorkingCopies()]);
    expect(workspace.workingCopies).toEqual(copies);
    expect(workspace.workingCopiesError).toBeNull();
    expect(workspace.workingCopiesLoading).toBe(false);
    expect(workspace.historyError).toBe("History read failed");
  });

  it("ignores catalogue replies after a copy switch and rejects a crossed-project catalogue", async () => {
    const { api, workspace } = fixture(), pending = deferred<Awaited<ReturnType<IdeApi["worktrees"]>>>();
    vi.mocked(api.worktrees).mockReturnValueOnce(pending.promise);
    const loading = workspace.refreshWorkingCopies();
    workspace.bind("one", 4, { projectId: "one", workingCopyId: "agent:peer", rootGeneration: "peer-root" });
    await workspace.refreshWorkingCopies();
    pending.reject(new Error("Old catalogue failure")); await loading;
    expect(workspace.workingCopiesError).toBeNull(); expect(workspace.workingCopiesLoading).toBe(false);
    vi.mocked(api.worktrees).mockResolvedValueOnce({ projectId: "other", workingCopies: [] });
    await workspace.refreshWorkingCopies();
    expect(workspace.workingCopiesError).toMatch(/another project/);
  });

  it("appends structured commits using the exact working copy and native cursor", async () => {
    const { api, workspace } = fixture(), first = history("one", ["latest", "middle"], true), older = history("one", ["oldest"]);
    vi.mocked(api.gitHistory).mockResolvedValueOnce(first).mockResolvedValueOnce(older);
    await workspace.refreshHistory();
    expect(workspace.history).toEqual(first);
    await workspace.loadOlderHistory();
    expect(api.gitHistory).toHaveBeenLastCalledWith({ expectedProjectId: "one", expectedProjectRevision: 4, workingCopy: first.workingCopy, cursor: first.nextCursor });
    expect(workspace.history?.commits.map(commit => commit.id)).toEqual(["latest", "middle", "oldest"]);
    expect(workspace.history?.nextCursor).toBeNull();
    await workspace.loadOlderHistory();
    expect(api.gitHistory).toHaveBeenCalledTimes(2);
    expect(workspace.historyError).toBeNull();
  });

  it.each(["project", "copy", "generation", "repository", "refs", "duplicate", "cursor"])("rejects an older page with a mismatched %s without replacing visible commits", async mismatch => {
    const { api, workspace } = fixture(), first = history("one", ["latest"], true), older = history("one", ["oldest"]);
    workspace.bind("one", 4, first.workingCopy);
    if (mismatch === "project") older.projectId = "other";
    if (mismatch === "copy") older.workingCopy.workingCopyId = "agent:other";
    if (mismatch === "generation") older.workingCopy.rootGeneration = "replaced-root";
    if (mismatch === "repository") older.repositoryId = "other-repository";
    if (mismatch === "refs") older.refsToken = "new-refs";
    if (mismatch === "duplicate") older.commits[0].id = "latest";
    if (mismatch === "cursor") older.nextCursor = { refsToken: older.refsToken, offset: 100 };
    vi.mocked(api.gitHistory).mockResolvedValueOnce(first).mockResolvedValueOnce(older);
    await workspace.refreshHistory(); await workspace.loadOlderHistory();
    expect(workspace.history).toBe(first);
    expect(workspace.historyError).toBeTruthy();
    expect(workspace.historyLoadingMore).toBe(false);
  });

  it("ignores an old page after the working copy changes within the same project", async () => {
    const { api, workspace } = fixture(), first = history("one", ["latest"], true), pending = deferred<IdeGitHistory>();
    vi.mocked(api.gitHistory).mockResolvedValueOnce(first).mockReturnValueOnce(pending.promise);
    await workspace.refreshHistory(); const loading = workspace.loadOlderHistory();
    workspace.bind("one", 4, { projectId: "one", workingCopyId: "agent:peer", rootGeneration: "peer-root" });
    await workspace.refreshHistory();
    pending.resolve(history("one", ["oldest"])); await loading;
    expect(workspace.history?.workingCopy.workingCopyId).toBe("agent:peer");
    expect(workspace.history?.commits.map(commit => commit.id)).toEqual(["abc123"]);
    expect(workspace.historyError).toBeNull(); expect(workspace.historyLoadingMore).toBe(false);
  });

  it("supersedes an in-flight older page when refreshing history", async () => {
    const { api, workspace } = fixture(), first = history("one", ["latest"], true), pending = deferred<IdeGitHistory>(), refreshed = history("one", ["new-latest"]);
    refreshed.refsToken = "refreshed-refs";
    vi.mocked(api.gitHistory).mockResolvedValueOnce(first).mockReturnValueOnce(pending.promise).mockResolvedValueOnce(refreshed);
    await workspace.refreshHistory(); const loading = workspace.loadOlderHistory(); await workspace.refreshHistory();
    pending.resolve(history("one", ["oldest"])); await loading;
    expect(workspace.history).toBe(refreshed); expect(workspace.historyError).toBeNull(); expect(workspace.historyLoadingMore).toBe(false);
  });

  it("clears a first-page result belonging to a different working-copy generation", async () => {
    const { api, workspace } = fixture();
    workspace.bind("one", 4, { projectId: "one", workingCopyId: "original", rootGeneration: "new-root" });
    vi.mocked(api.gitHistory).mockResolvedValueOnce(history());
    await workspace.refreshHistory();
    expect(workspace.history).toBeNull(); expect(workspace.historyError).toMatch(/another working copy/);
  });
});

describe("working-copy editor ownership",()=>{
  const original={projectId:"one",workingCopyId:"original",rootGeneration:"original-root"};
  const peer={projectId:"one",workingCopyId:"agent:peer",rootGeneration:"peer-root"};
  it("retains same-named dirty buffers and routes saves to their exact working copy",async()=>{
    const {workspace,api}=fixture(),saved=deferred<IdeFile>();
    workspace.bind("one",4,original);await workspace.openFile("src/app.ts");workspace.editFile("src/app.ts","original draft");
    vi.mocked(api.saveFile).mockReturnValueOnce(saved.promise);const save=workspace.saveAndClose("src/app.ts");
    workspace.bind("one",4,peer);await workspace.openFile("src/app.ts");workspace.editFile("src/app.ts","peer draft");
    saved.resolve(file("one","original draft","v2"));await save;
    expect(workspace.activeDocument?.content).toBe("peer draft");expect(workspace.documents).toHaveLength(1);
    expect(api.saveFile).toHaveBeenCalledWith(expect.objectContaining({workingCopy:original,content:"original draft"}));
    await workspace.saveFile("src/app.ts");expect(api.saveFile).toHaveBeenLastCalledWith(expect.objectContaining({workingCopy:peer,content:"peer draft"}));
    workspace.bind("one",4,original);expect(workspace.activeDocument?.content).toBe("original draft");expect(workspace.activeDocument?.saving).toBe(false);
  });
  it("ignores stale copy reads and late working-copy selection responses",async()=>{
    const {workspace,api}=fixture(),read=deferred<IdeFile>(),resolved=deferred<{binding:typeof peer;rootPath:string}>();
    workspace.bind("one",4,original);vi.mocked(api.readFile).mockReturnValueOnce(read.promise);const open=workspace.openFile("src/app.ts");
    workspace.bind("one",4,peer);read.resolve(file());await open;expect(workspace.documents).toEqual([]);
    api.resolveWorkingCopy=vi.fn().mockReturnValueOnce(resolved.promise);const select=workspace.selectWorkingCopy("original");
    workspace.bind("two",5);resolved.resolve({binding:original,rootPath:"/original"});expect(await select).toBe(false);expect(workspace.projectId).toBe("two");
  });
  it("keeps terminal sessions in each copy and refuses a mismatched terminal binding",async()=>{
    const {workspace,api}=fixture();workspace.bind("one",4,original);
    vi.mocked(api.startTerminal).mockImplementationOnce(async request=>({...terminal("one",request.requestId,"original-shell"),binding:original}));await workspace.startTerminal();
    workspace.bind("one",4,peer);expect(workspace.terminal).toBeNull();
    vi.mocked(api.startTerminal).mockImplementationOnce(async request=>({...terminal("one",request.requestId),binding:original}));await workspace.startTerminal();expect(workspace.terminalError).toMatch(/another working copy/);expect(workspace.terminal).toBeNull();
    vi.mocked(api.recoverTerminalRequest!).mockImplementationOnce(async request=>inspection(request,{...terminal("one",request.requestId,"peer-shell"),binding:peer}));await workspace.recoverTerminalStart();
    workspace.bind("one",4,original);expect(workspace.terminal?.sessionId).toBe("original-shell");workspace.bind("one",4,peer);expect(workspace.terminal?.sessionId).toBe("peer-shell");
  });
  it("never adopts old-root drafts into a replacement folder with the same copy ID",async()=>{
    const {workspace}=fixture();workspace.bind("one",4,original);await workspace.openFile("src/app.ts");workspace.editFile("src/app.ts","old folder draft");
    workspace.bind("one",4,{...original,rootGeneration:"replacement"});expect(workspace.documents).toEqual([]);expect(workspace.dirty).toBe(true);
    workspace.bind("one",4,original);expect(workspace.activeDocument?.content).toBe("old folder draft");
  });
});

it("Save All across a project preserves each hidden buffer's exact working-copy scope",async()=>{
 const {workspace,api}=fixture();const original={projectId:"one",workingCopyId:"original",rootGeneration:"a"},peer={projectId:"one",workingCopyId:"agent:peer",rootGeneration:"b"};
 workspace.bind("one",4,original);await workspace.openFile("src/app.ts");workspace.editFile("src/app.ts","original changed");
 workspace.bind("one",4,peer);await workspace.openFile("src/app.ts");workspace.editFile("src/app.ts","peer changed");
 expect(await workspace.saveProjectFiles("one")).toBe(true);
 expect(api.saveFile).toHaveBeenCalledWith(expect.objectContaining({workingCopy:original,content:"original changed"}));expect(api.saveFile).toHaveBeenCalledWith(expect.objectContaining({workingCopy:peer,content:"peer changed"}));expect(workspace.dirty).toBe(false);expect(workspace.workingCopy).toEqual(peer);
});

it("retains a draft created before the initial native copy binding arrives",async()=>{
 const {workspace,api}=fixture();await workspace.openFile("src/app.ts");workspace.editFile("src/app.ts","early original draft");
 const original={projectId:"one",workingCopyId:"original",rootGeneration:"a"},peer={projectId:"one",workingCopyId:"agent:peer",rootGeneration:"b"};
 api.resolveWorkingCopy=vi.fn().mockImplementation(async request=>({binding:request.workingCopyId==="original"?original:peer,rootPath:"/fixture"}));
 expect(await workspace.selectWorkingCopy("agent:peer")).toBe(true);expect(workspace.documents).toEqual([]);
 expect(await workspace.selectWorkingCopy("original")).toBe(true);expect(workspace.activeDocument?.content).toBe("early original draft");expect(workspace.activeDocument?.binding).toEqual(original);
});

describe("conversation file-link intent", () => {
  const resolvedCopy = (id = "agent:peer") => ({ binding: { projectId: "one", workingCopyId: id, rootGeneration: `generation-${id}` }, rootPath: `/managed/${id}` });

  it("does not adopt a late copy selection after navigating to another chat in the same project", async () => {
    const { api, workspace } = fixture(), result = deferred<ReturnType<typeof resolvedCopy>>();
    api.resolveWorkingCopy = vi.fn().mockReturnValue(result.promise);
    workspace.onWorkingCopyChange = vi.fn();
    const before = workspace.snapshot(); let intent = 1;
    const pending = workspace.selectWorkingCopy("agent:peer", false, () => intent === 1);
    intent = 2; result.resolve(resolvedCopy());
    expect(await pending).toBe(false);
    expect(workspace.workingCopy).toBeNull(); expect(workspace.workingCopyRoot).toBeNull();
    expect(workspace.onWorkingCopyChange).not.toHaveBeenCalled(); expect(workspace.error).toBeNull();
    expect(workspace.snapshot()).toBe(before);
  });

  it("cancels original-buffer binding before requesting a peer when its chat intent expires", async () => {
    const { api, workspace } = fixture(), result = deferred<ReturnType<typeof resolvedCopy>>();
    await workspace.openFile("src/app.ts"); workspace.editFile("src/app.ts", "keep my draft");
    api.resolveWorkingCopy = vi.fn().mockReturnValue(result.promise); let current = true;
    const pending = workspace.selectWorkingCopy("agent:peer", false, () => current);
    current = false; result.resolve(resolvedCopy("original"));
    expect(await pending).toBe(false); expect(api.resolveWorkingCopy).toHaveBeenCalledTimes(1);
    expect(workspace.workingCopy).toBeNull(); expect(workspace.activeDocument).toMatchObject({ content: "keep my draft", binding: undefined });
    expect(workspace.error).toBeNull();
  });

  it("silently cancels rejected copy discovery after a newer chat selection", async () => {
    const { api, workspace } = fixture(), result = deferred<ReturnType<typeof resolvedCopy>>();
    api.resolveWorkingCopy = vi.fn().mockReturnValue(result.promise); let current = true;
    const pending = workspace.selectWorkingCopy("agent:peer", false, () => current);
    current = false; result.reject(new Error("Old copy failure"));
    expect(await pending).toBe(false); expect(workspace.error).toBeNull();
  });

  it("ignores a late same-copy file response after chat or layout navigation", async () => {
    const { api, workspace } = fixture(), read = deferred<IdeFile>();
    workspace.onOpenFile = vi.fn(); vi.mocked(api.readFile).mockReturnValueOnce(read.promise); let current = true;
    const pending = workspace.openFile("src/app.ts", 12, () => current), beforeReply = workspace.snapshot();
    current = false; read.resolve(file()); await pending;
    expect(workspace.documents).toEqual([]); expect(workspace.onOpenFile).not.toHaveBeenCalled();
    expect(workspace.error).toBeNull(); expect(workspace.snapshot()).toBe(beforeReply);
    await workspace.openFile("src/app.ts"); expect(workspace.activeDocument?.path).toBe("src/app.ts");
  });

  it("lets a new intent open the same path before a cancelled read settles", async () => {
    const { api, workspace } = fixture(), oldRead = deferred<IdeFile>(), newRead = deferred<IdeFile>();
    workspace.onOpenFile = vi.fn(); let intent = 1;
    vi.mocked(api.readFile).mockReturnValueOnce(oldRead.promise).mockReturnValueOnce(newRead.promise);
    const old = workspace.openFile("src/app.ts", 12, () => intent === 1);
    intent = 2; const next = workspace.openFile("src/app.ts", 30, () => intent === 2);
    expect(api.readFile).toHaveBeenCalledTimes(2);
    oldRead.resolve(file("one", "stale")); await old;
    // The obsolete read must not remove the new intent's pending-read identity.
    await workspace.openFile("src/app.ts", 30, () => intent === 2); expect(api.readFile).toHaveBeenCalledTimes(2);
    newRead.resolve(file("one", "current")); await next;
    expect(workspace.activeDocument).toMatchObject({ content: "current", selectionLine: 30 });
    expect(workspace.onOpenFile).toHaveBeenCalledTimes(1);
  });

  it("does not select existing buffers, change lines, or resolve copies for an expired intent", async () => {
    const { api, workspace } = fixture(); await workspace.openFile("src/app.ts", 3); await workspace.openFile("src/other.ts", 4);
    workspace.onOpenFile = vi.fn(); api.resolveWorkingCopy = vi.fn(); const before = workspace.snapshot();
    await workspace.openFile("src/app.ts", 90, () => false);
    expect(await workspace.selectWorkingCopy("agent:peer", false, () => false)).toBe(false);
    expect(workspace.activeDocument?.path).toBe("src/other.ts");
    expect(workspace.documents.find(document => document.path === "src/app.ts")?.selectionLine).toBe(3);
    expect(api.resolveWorkingCopy).not.toHaveBeenCalled(); expect(workspace.onOpenFile).not.toHaveBeenCalled();
    expect(workspace.snapshot()).toBe(before);
  });

  it("does not show an obsolete read failure after returning to the same chat identity", async () => {
    const { api, workspace } = fixture(), read = deferred<IdeFile>();
    vi.mocked(api.readFile).mockReturnValueOnce(read.promise); let intent = 1;
    const pending = workspace.openFile("src/app.ts", 1, () => intent === 1);
    intent = 3; read.reject(new Error("Reply from chat before navigation")); await pending;
    expect(workspace.documents).toEqual([]); expect(workspace.error).toBeNull();
  });
});

it('retains observed shell metadata for the original session without changing output cursors',async()=>{
 const {workspace}=fixture();await workspace.startTerminal();const original=workspace.terminal!;
 const finished={...original,phase:'exited' as const,output:'incremental output',nextSequence:9,observation:{...original.observation,endedAtMs:2300,durationMs:1300,exitCode:7}};
 workspace.bind('two',2);workspace.updateTerminal(finished);expect(workspace.terminal).toBeNull();
 workspace.bind('one',3);expect(workspace.terminal?.observation).toEqual(finished.observation);
 expect(workspace.terminal?.output).toBe(original.output);expect(workspace.terminal?.nextSequence).toBe(original.nextSequence);
 workspace.updateTerminal(original);expect(workspace.terminal?.phase).toBe('exited');
 workspace.updateTerminal({...finished,observation:{...finished.observation,exitCode:null,signal:'Hangup'}});
 expect(workspace.terminal?.observation.exitCode).toBe(7);
 workspace.updateTerminal({...finished,sessionId:'foreign',observation:{...finished.observation,exitCode:99}});
 expect(workspace.terminal?.observation.exitCode).toBe(7);
});


describe('terminal original-request recovery',()=>{
 it('finds the original live terminal while start is unresolved and preserves Stop after a late rejection',async()=>{
  const {api,workspace}=fixture(),start=deferred<IdeTerminal>();
  vi.mocked(api.startTerminal).mockReturnValueOnce(start.promise);
  const pending=workspace.startTerminal();const input=vi.mocked(api.startTerminal).mock.calls[0][0];
  api.inspectTerminalRequest=vi.fn().mockResolvedValue(inspection(input));
  expect(workspace.terminalStarting).toBe(true);await workspace.inspectTerminalRequest();
  expect(api.inspectTerminalRequest).toHaveBeenCalledExactlyOnceWith({projectId:'one',requestId:input.requestId});
  expect(api.startTerminal).toHaveBeenCalledOnce();expect(workspace.terminalOwnsProject).toBe(true);
  expect(workspace.terminalStarting).toBe(false);expect(workspace.terminalRecoveryRequired).toBe(false);
  start.reject(Error('Late lost reply'));await pending;
  expect(workspace.terminalError).toBeNull();expect(workspace.terminalRecoveryRequired).toBe(false);
  await workspace.stopTerminal();expect(api.stopTerminal).toHaveBeenCalledExactlyOnceWith({projectId:'one',sessionId:'shell-one'});
 });
 it.each(['unobserved','history-only'] as const)('keeps %s inspection unresolved without a replacement launch',async mode=>{
  const {api,workspace}=fixture();vi.mocked(api.startTerminal).mockRejectedValueOnce(Error('Reply lost'));
  await workspace.startTerminal();const input=vi.mocked(api.startTerminal).mock.calls[0][0],result=inspection(input);
  result.terminal=null;if(mode==='unobserved')result.history=null;
  api.inspectTerminalRequest=vi.fn().mockResolvedValue(result);await workspace.inspectTerminalRequest();
  expect(workspace.terminal).toBeNull();expect(workspace.terminalRecoveryRequired).toBe(true);
  await workspace.startTerminal();expect(api.startTerminal).toHaveBeenCalledOnce();
 });
 it.each(['request','copy'] as const)('rejects another %s in inspection without adopting its live handle',async mismatch=>{
  const {api,workspace}=fixture();vi.mocked(api.startTerminal).mockRejectedValueOnce(Error('Reply lost'));
  await workspace.startTerminal();const input=vi.mocked(api.startTerminal).mock.calls[0][0],result=inspection(input);
  if(mismatch==='request')result.history!.intent.descriptor.requestId='foreign';
  else result.terminal!.binding={...result.terminal!.binding!,workingCopyId:'foreign-copy'};
  api.inspectTerminalRequest=vi.fn().mockResolvedValue(result);await workspace.inspectTerminalRequest();
  expect(workspace.terminal).toBeNull();expect(workspace.terminalRecoveryRequired).toBe(true);
  expect(workspace.terminalRequest?.inspectionStatus).toContain(mismatch==='request'?'another request':'matching live terminal');
 });
 it('lets a fresh inspection supersede a stuck inspection and ignores its late reply',async()=>{
  const {api,workspace}=fixture(),first=deferred<TerminalRequestInspection>();
  vi.mocked(api.startTerminal).mockRejectedValueOnce(Error('Reply lost'));await workspace.startTerminal();
  const input=vi.mocked(api.startTerminal).mock.calls[0][0],result=inspection(input);
  api.inspectTerminalRequest=vi.fn().mockReturnValueOnce(first.promise).mockResolvedValueOnce(result);
  const old=workspace.inspectTerminalRequest();await workspace.inspectTerminalRequest();
  first.resolve({...result,terminal:null,history:null});await old;
  expect(workspace.terminal?.sessionId).toBe('shell-one');expect(workspace.terminalRequest?.inspectionStatus).toBe('Original terminal found.');
  expect(workspace.terminalRecoveryRequired).toBe(false);expect(api.startTerminal).toHaveBeenCalledOnce();
 });
 it('does not resurrect an inspection after A → B → A without a fresh native read',async()=>{
  const {api,workspace}=fixture(),read=deferred<TerminalRequestInspection>();
  vi.mocked(api.startTerminal).mockRejectedValueOnce(Error('Reply lost'));await workspace.startTerminal();
  const input=vi.mocked(api.startTerminal).mock.calls[0][0];api.inspectTerminalRequest=vi.fn().mockReturnValueOnce(read.promise);
  const pending=workspace.inspectTerminalRequest();workspace.bind('two',5);workspace.bind('one',6);
  read.resolve(inspection(input));await pending;
  expect(workspace.terminal).toBeNull();expect(workspace.terminalRecoveryRequired).toBe(true);expect(workspace.terminalRequest?.inspecting).toBe(false);
 });
 it.each(['launchNotStarted','spawnFailed'] as const)('requires acknowledgment of retained %s before a fresh user start',async phase=>{
  const {api,workspace}=fixture(),lost=deferred<IdeTerminal>();vi.mocked(api.startTerminal).mockReturnValueOnce(lost.promise);
  const first=workspace.startTerminal(),input=vi.mocked(api.startTerminal).mock.calls[0][0],result=inspection(input);
  result.terminal=null;result.failedStartSettled=true;result.history!.phase=phase;result.history!.observationPending=false;
  result.history!.observations[0].data={kind:phase,detail:'Observed native start failure'};
  api.inspectTerminalRequest=vi.fn().mockResolvedValue(result);await workspace.inspectTerminalRequest();
  expect(workspace.terminalRequest?.failedStart?.processRunId).toBe('shell-one');
  await workspace.startTerminal();expect(api.startTerminal).toHaveBeenCalledOnce();
  workspace.acknowledgeTerminalStartFailure();expect(workspace.terminalRecoveryRequired).toBe(false);
  expect(api.startTerminal).toHaveBeenCalledOnce();await workspace.startTerminal();
  expect(api.startTerminal).toHaveBeenCalledTimes(2);expect(vi.mocked(api.startTerminal).mock.calls[1][0].requestId).not.toBe(input.requestId);
  lost.reject(Error('Old failed-start reply'));await first;expect(workspace.terminalOwnsProject).toBe(true);expect(workspace.terminalError).toBeNull();
 });
 it('does not dismiss an unobserved request or turn Stop acknowledgment into settlement',async()=>{
  const {api,workspace}=fixture(),lost=deferred<IdeTerminal>();vi.mocked(api.startTerminal).mockReturnValueOnce(lost.promise);
  const pending=workspace.startTerminal(),input=vi.mocked(api.startTerminal).mock.calls[0][0];
  api.stopTerminalRequest=vi.fn().mockResolvedValue({projectId:'one',requestId:input.requestId,found:true,stopRequested:true,executionAvailable:false});
  await workspace.stopOriginalTerminalRequest();workspace.acknowledgeTerminalStartFailure();
  expect(api.stopTerminalRequest).toHaveBeenCalledExactlyOnceWith({projectId:'one',requestId:input.requestId});
  expect(workspace.terminalRecoveryRequired).toBe(true);expect(workspace.terminalStarting).toBe(true);expect(workspace.terminal).toBeNull();
  expect(workspace.terminalRequest?.stopStatus).toContain('Inspect the original request');
  await workspace.startTerminal();expect(api.startTerminal).toHaveBeenCalledOnce();
  lost.reject(Error('Reply unavailable'));await pending;
 });
 it('rejects Stop acknowledgments for another request and allows a fresh exact retry after a lost reply',async()=>{
  const {api,workspace}=fixture();vi.mocked(api.startTerminal).mockRejectedValueOnce(Error('Reply lost'));await workspace.startTerminal();
  const input=vi.mocked(api.startTerminal).mock.calls[0][0];
  api.stopTerminalRequest=vi.fn().mockResolvedValueOnce({projectId:'one',requestId:'foreign',found:true,stopRequested:true,executionAvailable:false})
   .mockResolvedValueOnce({projectId:'one',requestId:input.requestId,found:false,stopRequested:false,executionAvailable:false});
  await workspace.stopOriginalTerminalRequest();expect(workspace.terminalRequest?.stopStatus).toContain('does not match');
  await workspace.stopOriginalTerminalRequest();expect(workspace.terminalRequest?.stopStatus).toContain('remains unresolved');
  expect(vi.mocked(api.stopTerminalRequest).mock.calls[1]).toEqual(vi.mocked(api.stopTerminalRequest).mock.calls[0]);expect(api.startTerminal).toHaveBeenCalledOnce();
 });
 it('rejects a response whose terminal session and retained process run differ',async()=>{
  const {api,workspace}=fixture();
  vi.mocked(api.startTerminal).mockImplementationOnce(async request=>({...terminal('one',request.requestId),sessionId:'foreign-session'}));
  await workspace.startTerminal();
  expect(workspace.terminal).toBeNull();expect(workspace.terminalRecoveryRequired).toBe(true);
  expect(workspace.terminalError).toContain('native session');
  const input=vi.mocked(api.startTerminal).mock.calls[0][0];await workspace.recoverTerminalStart();
  expect(api.recoverTerminalRequest).toHaveBeenLastCalledWith(input);expect(api.startTerminal).toHaveBeenCalledOnce();
  expect(workspace.terminal?.sessionId).toBe(workspace.terminal?.evidence?.processRunId);
 });
 it('ignores metadata carrying another process run for the same terminal session',async()=>{
  const {workspace}=fixture();await workspace.startTerminal();const original=workspace.terminal!;
  const evidence=terminalEvidence(original.evidence!.requestId,'one','foreign-run');
  workspace.updateTerminal({...original,phase:'exited',evidence});
  expect(workspace.terminal).toBe(original);expect(workspace.terminal?.phase).toBe('running');
 });
 it('keeps the same request and exact settings after a lost reply and A → B → A',async()=>{
  const {api,workspace}=fixture();const original={projectId:'one',workingCopyId:'original',rootGeneration:'root-one'};
  workspace.bind('one',4,original);
  vi.mocked(api.startTerminal).mockRejectedValueOnce(Error('Reply lost after dispatch'));
  await workspace.startTerminal();const input=vi.mocked(api.startTerminal).mock.calls[0][0];
  expect(input.requestId).toMatch(/^[0-9a-f-]{36}$/);expect(workspace.terminalRecoveryRequired).toBe(true);
  await workspace.startTerminal();expect(api.startTerminal).toHaveBeenCalledOnce();
  workspace.bind('one',5,{...original,workingCopyId:'peer',rootGeneration:'peer'});expect(workspace.terminalRecoveryRequired).toBe(false);
  workspace.bind('one',8,original);expect(workspace.terminalError).toContain('Reply lost');
  vi.mocked(api.recoverTerminalRequest!).mockImplementationOnce(async request=>inspection(request,{...terminal('one',request.requestId),binding:original}));
  await workspace.recoverTerminalStart();
  expect(api.recoverTerminalRequest).toHaveBeenLastCalledWith(input);expect(api.startTerminal).toHaveBeenCalledOnce();expect(input.expectedProjectRevision).toBe(4);
  expect(workspace.terminalOwnsProject).toBe(true);expect(workspace.terminalRecoveryRequired).toBe(false);
 });
 it('rejects another request receipt and retains recovery instead of adopting a successful alias',async()=>{
  const {api,workspace}=fixture();vi.mocked(api.startTerminal).mockResolvedValueOnce(terminal('one','another-request'));
  await workspace.startTerminal();expect(workspace.terminal).toBeNull();expect(workspace.terminalError).toContain('original request');
  const input=vi.mocked(api.startTerminal).mock.calls[0][0];await workspace.recoverTerminalStart();
  expect(api.recoverTerminalRequest).toHaveBeenLastCalledWith(input);expect(api.startTerminal).toHaveBeenCalledOnce();
 });
 it('retains pending evidence after shell exit and ignores stale metadata replies',async()=>{
  const {workspace}=fixture();await workspace.startTerminal();const original=workspace.terminal!;
  const pending={...original,phase:'exited' as const,evidence:{...original.evidence!,persistence:'pending' as const,pendingObservations:1}};
  workspace.updateTerminal(pending);expect(workspace.terminalRecoveryRequired).toBe(true);
  workspace.updateTerminal({...pending,evidence:{...pending.evidence,receipt:{...pending.evidence.receipt,revision:0}}});
  expect(workspace.terminal?.evidence?.receipt.revision).toBe(1);
  workspace.updateTerminal({...pending,evidence:{...pending.evidence,persistence:'retained',pendingObservations:0}});
  expect(workspace.terminalRecoveryRequired).toBe(false);
 });
 it('accepts a retained final exit only through explicit original metadata recovery',async()=>{
  const {api,workspace}=fixture();await workspace.startTerminal();const original=workspace.terminal!;
  const pending={...original,phase:'unknown' as const,observation:{...original.observation,endedAtMs:2000,durationMs:1000,exitCode:7},evidence:{...original.evidence!,persistence:'pending' as const,pendingObservations:1}};
  workspace.updateTerminal(pending);
  const recovered={...pending,phase:'exited' as const,evidence:{...pending.evidence,persistence:'retained' as const,pendingObservations:0,receipt:{...pending.evidence.receipt,revision:2}}};
  workspace.updateTerminal(recovered);expect(workspace.terminal?.phase).toBe('unknown');
  vi.mocked(api.recoverTerminalRequest!).mockImplementationOnce(async request=>inspection(request,recovered));await workspace.recoverTerminalStart();
  expect(api.recoverTerminalRequest).toHaveBeenLastCalledWith(vi.mocked(api.startTerminal).mock.calls[0][0]); expect(api.startTerminal).toHaveBeenCalledOnce();
  expect(workspace.terminal?.phase).toBe('exited');expect(workspace.terminalRecoveryRequired).toBe(false);
 });
 it.each(['missing final observation','changed final observation','no new receipt'] as const)('refuses an exit recovery with %s',async mode=>{
  const {api,workspace}=fixture();await workspace.startTerminal();const original=workspace.terminal!;
  const observation=mode==='missing final observation'?original.observation:{...original.observation,endedAtMs:2000,durationMs:1000,exitCode:7};
  const pending={...original,phase:'unknown' as const,observation,evidence:{...original.evidence!,persistence:'pending' as const,pendingObservations:1}};
  workspace.updateTerminal(pending);
  const recovered={...pending,phase:'exited' as const,observation:mode==='changed final observation'?{...observation,exitCode:0}:observation,evidence:{...pending.evidence,persistence:'retained' as const,pendingObservations:0,receipt:{...pending.evidence.receipt,revision:mode==='no new receipt'?1:2}}};
  vi.mocked(api.recoverTerminalRequest!).mockImplementationOnce(async request=>{const result=inspection(request,recovered);if(mode==='no new receipt'){result.history!.receipt={...pending.evidence.receipt};result.terminal!.evidence!.receipt={...pending.evidence.receipt};}return result;});await workspace.recoverTerminalStart();
  expect(workspace.terminal?.phase).toBe('unknown');expect(workspace.terminalRecoveryRequired).toBe(true);
 });
 it.each(['unobserved','history-only'] as const)('never launches during %s recovery, including repeated requests',async mode=>{
  const {api,workspace}=fixture();vi.mocked(api.startTerminal).mockRejectedValueOnce(Error('Reply lost'));await workspace.startTerminal();
  const input=vi.mocked(api.startTerminal).mock.calls[0][0],result=inspection(input);result.terminal=null;
  if(mode==='unobserved')result.history=null;else{result.history!.liveCoreMatches=false;result.history!.phase='unknown';}
  vi.mocked(api.recoverTerminalRequest!).mockResolvedValue(result);
  await workspace.recoverTerminalStart();await workspace.recoverTerminalStart();await workspace.startTerminal();
  expect(api.startTerminal).toHaveBeenCalledOnce();expect(api.recoverTerminalRequest).toHaveBeenNthCalledWith(1,input);expect(api.recoverTerminalRequest).toHaveBeenNthCalledWith(2,input);
  expect(workspace.terminal).toBeNull();expect(workspace.terminalRecoveryRequired).toBe(true);
 });
 it('does not substitute start when metadata recovery is unavailable',async()=>{
  const {api,workspace}=fixture();api.recoverTerminalRequest=undefined;vi.mocked(api.startTerminal).mockRejectedValueOnce(Error('Reply lost'));await workspace.startTerminal();
  await workspace.recoverTerminalStart();expect(api.startTerminal).toHaveBeenCalledOnce();expect(workspace.terminalRecoveryRequired).toBe(true);
  expect(workspace.terminalRequest?.inspectionStatus).toContain('unavailable');
 });
 it('keeps Stop available during pending recovery and retries only the frozen metadata request',async()=>{
  const {api,workspace}=fixture(),read=deferred<TerminalRequestInspection>();vi.mocked(api.startTerminal).mockRejectedValueOnce(Error('Reply lost'));await workspace.startTerminal();
  const input=vi.mocked(api.startTerminal).mock.calls[0][0];vi.mocked(api.recoverTerminalRequest!).mockReturnValueOnce(read.promise);
  api.stopTerminalRequest=vi.fn().mockResolvedValue({projectId:'one',requestId:input.requestId,found:true,stopRequested:true,executionAvailable:false});
  const first=workspace.recoverTerminalStart();await workspace.stopOriginalTerminalRequest();
  expect(api.stopTerminalRequest).toHaveBeenCalledOnce();expect(workspace.terminalRecoveryRequired).toBe(true);
  await workspace.recoverTerminalStart();read.reject(Error('Late recovery reply lost'));await first;
  expect(api.recoverTerminalRequest).toHaveBeenNthCalledWith(1,input);expect(api.recoverTerminalRequest).toHaveBeenNthCalledWith(2,input);
  expect(api.startTerminal).toHaveBeenCalledOnce();expect(workspace.terminalOwnsProject).toBe(true);expect(workspace.terminalRequest?.inspectionStatus).not.toContain('Late');
 });
 it('discards a recovery reply after A → B → A until a fresh original recovery',async()=>{
  const {api,workspace}=fixture(),read=deferred<TerminalRequestInspection>();vi.mocked(api.startTerminal).mockRejectedValueOnce(Error('Reply lost'));await workspace.startTerminal();
  const input=vi.mocked(api.startTerminal).mock.calls[0][0];vi.mocked(api.recoverTerminalRequest!).mockReturnValueOnce(read.promise);
  const pending=workspace.recoverTerminalStart();workspace.bind('two',5);workspace.bind('one',6);read.resolve(inspection(input));await pending;
  expect(workspace.terminal).toBeNull();expect(workspace.terminalRecoveryRequired).toBe(true);
  await workspace.recoverTerminalStart();expect(workspace.terminalOwnsProject).toBe(true);expect(api.startTerminal).toHaveBeenCalledOnce();
 });
 it('accepts newly observed exit fields only from matching retained native recovery',async()=>{
  const {api,workspace}=fixture();await workspace.startTerminal();const original=workspace.terminal!;
  workspace.updateTerminal({...original,phase:'unknown',evidence:{...original.evidence!,persistence:'pending',pendingObservations:1}});
  const input=vi.mocked(api.startTerminal).mock.calls[0][0],result=inspection(input,{...original,phase:'exited',observation:{...original.observation,endedAtMs:2000,durationMs:1000,exitCode:7}});
  result.terminal!.evidence!.receipt={...result.history!.receipt,duplicate:true};
  api.inspectTerminalRequest=vi.fn().mockResolvedValue(result);await workspace.inspectTerminalRequest();expect(workspace.terminal?.phase).toBe('unknown');
  vi.mocked(api.recoverTerminalRequest!).mockResolvedValue(result);await workspace.recoverTerminalStart();
  expect(workspace.terminal?.phase).toBe('exited');expect(workspace.terminal?.observation.exitCode).toBe(7);expect(workspace.terminalRecoveryRequired).toBe(false);expect(api.startTerminal).toHaveBeenCalledOnce();
 });
 it.each(['receipt','source','exit','sequence','command','core'] as const)('rejects mismatched recovery %s without dropping the pending outcome',async mismatch=>{
  const {api,workspace}=fixture();await workspace.startTerminal();const original=workspace.terminal!;
  workspace.updateTerminal({...original,phase:'unknown',evidence:{...original.evidence!,persistence:'pending',pendingObservations:1}});
  const input=vi.mocked(api.startTerminal).mock.calls[0][0],result=inspection(input,{...original,phase:'exited',observation:{...original.observation,endedAtMs:2000,durationMs:1000,exitCode:7}});
  if(mismatch==='receipt')result.terminal!.evidence!.receipt={...result.history!.receipt,requestDigest:'other'};
  if(mismatch==='source')result.history!.observations[0].source='packagedTaskHost';
  if(mismatch==='exit')result.terminal!.observation.exitCode=0;
  if(mismatch==='sequence')result.history!.observations[0].sequence=8;
  if(mismatch==='command'){result.history!.receipt={...result.history!.receipt,commandId:'other'};result.terminal!.evidence!.receipt={...result.history!.receipt};}
  if(mismatch==='core')result.history!.liveCoreMatches=false;
  vi.mocked(api.recoverTerminalRequest!).mockResolvedValue(result);await workspace.recoverTerminalStart();
  expect(workspace.terminal?.phase).toBe('unknown');expect(workspace.terminalRecoveryRequired).toBe(true);expect(workspace.terminalRequest?.inspectionStatus).not.toContain('recovery inspected');expect(api.startTerminal).toHaveBeenCalledOnce();
 });

 it('recovers a native owner while the original start reply is pending and ignores its late failure',async()=>{
  const {api,workspace}=fixture(),start=deferred<IdeTerminal>();vi.mocked(api.startTerminal).mockReturnValueOnce(start.promise);
  const first=workspace.startTerminal(),input=vi.mocked(api.startTerminal).mock.calls[0][0];
  await workspace.recoverTerminalStart();expect(workspace.terminalOwnsProject).toBe(true);expect(workspace.terminalStarting).toBe(false);
  expect(api.recoverTerminalRequest).toHaveBeenCalledExactlyOnceWith(input);expect(api.startTerminal).toHaveBeenCalledOnce();
  start.reject(Error('Late initial failure'));await first;
  expect(workspace.terminalOwnsProject).toBe(true);expect(workspace.terminalError).toBeNull();expect(workspace.terminalRecoveryRequired).toBe(false);
 });
 it.each(['inspect','recover'] as const)('discards an older %s response after a newer original request read',async firstKind=>{
  const {api,workspace}=fixture(),read=deferred<TerminalRequestInspection>();vi.mocked(api.startTerminal).mockRejectedValueOnce(Error('Reply lost'));await workspace.startTerminal();
  const input=vi.mocked(api.startTerminal).mock.calls[0][0],result=inspection(input);api.inspectTerminalRequest=vi.fn().mockResolvedValue(result);
  if(firstKind==='inspect')vi.mocked(api.inspectTerminalRequest).mockReturnValueOnce(read.promise);else vi.mocked(api.recoverTerminalRequest!).mockReturnValueOnce(read.promise);
  const first=firstKind==='inspect'?workspace.inspectTerminalRequest():workspace.recoverTerminalStart();
  await(firstKind==='inspect'?workspace.recoverTerminalStart():workspace.inspectTerminalRequest());
  const status=workspace.terminalRequest?.inspectionStatus;
  read.resolve({...result,history:null,terminal:null});await first;
  expect(workspace.terminalOwnsProject).toBe(true);expect(workspace.terminalRequest?.inspectionStatus).toBe(status);expect(workspace.terminalRequest?.inspecting).toBe(false);expect(api.startTerminal).toHaveBeenCalledOnce();
 });

 it.each([undefined,false])('preserves failed-start recovery when native writer settlement is %s',async settled=>{
  const {api,workspace}=fixture();vi.mocked(api.startTerminal).mockRejectedValueOnce(Error('Reply lost'));await workspace.startTerminal();
  const input=vi.mocked(api.startTerminal).mock.calls[0][0],result=inspection(input);
  result.terminal=null;result.failedStartSettled=settled;result.history!.phase='launchNotStarted';result.history!.observationPending=false;
  result.history!.observations[0].data={kind:'launchNotStarted',detail:'No child spawned; writer release pending'};
  api.inspectTerminalRequest=vi.fn().mockResolvedValue(result);vi.mocked(api.recoverTerminalRequest!).mockResolvedValue(result);
  await workspace.inspectTerminalRequest();workspace.acknowledgeTerminalStartFailure();
  await workspace.recoverTerminalStart();workspace.acknowledgeTerminalStartFailure();await workspace.startTerminal();
  expect(workspace.terminalRequest?.input).toEqual(input);expect(workspace.terminalRequest?.failedStart).toBeNull();expect(api.startTerminal).toHaveBeenCalledOnce();
  result.failedStartSettled=true;await workspace.recoverTerminalStart();workspace.acknowledgeTerminalStartFailure();
  expect(workspace.terminalRecoveryRequired).toBe(false);expect(api.startTerminal).toHaveBeenCalledOnce();
 });

});
