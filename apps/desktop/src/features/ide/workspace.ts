import { useEffect, useLayoutEffect, useMemo, useSyncExternalStore } from "react";
import type { EditorDraftCheckpoint, IdeApi, IdeDirectory, IdeEntryOperation, IdeEntryRequest, IdeEntryRecovery, IdeEntryChange, IdeFile, IdeGitHistory, IdeScope, IdeSearchResult, IdeTerminal, IdeWatch } from "./api";
import type { ScmWorkingCopy, WorkingCopyBinding, TerminalStartInput, NativeProcessHistory } from "@codeswitchos/shared";
import { EditorRecovery } from "./recovery";
import { DevelopmentServices, type RenameGroup } from "./services";
import { ProcessHistory, sameProcessCopy, validateProcessHistory, validateProcessReceipt } from "./process-history";

export interface IdeDocument extends IdeFile {
  savedContent: string;
  saving: boolean;
  error: string | null;
  diskChanged: boolean;
  selectionLine: number;
  recovered?: boolean;
  binding?: WorkingCopyBinding;
}
interface TerminalRequest {
  input: TerminalStartInput; pending: boolean; unconfirmed: boolean; error: string | null;
  dispatchEpoch: number; inspectEpoch: number; inspecting: boolean; recovering: boolean; inspectionStatus: string | null;
  stopEpoch: number; stopStatus: string | null;
  failedStart: { processRunId: string; revision: number } | null;
}
interface ProjectDrafts { documents: IdeDocument[]; activePath: string | null; }
interface FileRequest {
  input: IdeEntryRequest; pending: boolean; unconfirmed: boolean; inspecting: boolean;
  confirmed: boolean; applied: boolean; view: IdeEntryRecovery | null; error: string | null;
  drafts: ProjectDrafts | null;
}
export const ideScopeKey=(projectId:string,binding?:WorkingCopyBinding|null)=>JSON.stringify([projectId,binding?.workingCopyId??"original",binding?.rootGeneration??""]);
const message = (error: unknown) => error instanceof Error ? error.message : String(error);
const emptyDrafts = (): ProjectDrafts => ({ documents: [], activePath: null });
const sameFileOperation=(a:IdeEntryOperation,b:IdeEntryOperation)=>!!a&&!!b&&a.kind===b.kind&&a.path===b.path&&
  (!(a.kind==="rename"&&b.kind==="rename")||(a.destination===b.destination&&a.expectedVersion===b.expectedVersion))&&
  (!(a.kind==="trash"&&b.kind==="trash")||a.expectedVersion===b.expectedVersion);
const sameFileBinding=(a:WorkingCopyBinding|null|undefined,b:WorkingCopyBinding|null|undefined)=>a&&b?
  a.projectId===b.projectId&&a.workingCopyId===b.workingCopyId&&a.rootGeneration===b.rootGeneration:!a&&!b;

/** One owner for the embedded tools. Async replies never cross a project or revision binding. */
export class IdeWorkspace {
  private listeners = new Set<() => void>();
  private fileListeners = new Set<(event: { scopeKey: string; paths: string[]; rescan: boolean }) => void>();
  onFilesChanged(listener: (event: { scopeKey: string; paths: string[]; rescan: boolean }) => void) { this.fileListeners.add(listener); return () => { this.fileListeners.delete(listener); }; }
  private counter = 0;
  private generation = 0;
  private searchGeneration = 0;
  private historyGeneration = 0;
  private projects = new Map<string, ProjectDrafts>();
  private terminals = new Map<string, IdeTerminal>();
  private terminalStarts = new Set<string>();
  private terminalRequests = new Map<string, TerminalRequest>();
  private fileRequests = new Map<string, FileRequest>();
  private fileDiscovery = new Set<string>();
  private fileDiscovered = new Set<string>();
  private pendingReads = new Map<string, { stillCurrent: () => boolean }>();
  private selectedBindings = new Map<string, WorkingCopyBinding>();
  private copySelection=0;
  workingCopy:WorkingCopyBinding|null=null;
  workingCopyRoot:string|null=null;
  onWorkingCopyChange:((binding:WorkingCopyBinding)=>void)|undefined;
  private watcher: IdeWatch | null = null;
  private watcherGeneration = 0;
  private watching = false;
  private refreshing = false;
  readonly recovery: EditorRecovery;
  readonly development: DevelopmentServices;
  readonly processHistory: ProcessHistory;
  recoverableDrafts: EditorDraftCheckpoint[] = [];
  recoveryPreview: EditorDraftCheckpoint | null = null;
  watchError: string | null = null;
  get fileRequest() { return this.scopeKey ? this.fileRequests.get(this.scopeKey) ?? null : null; }
  get fileOperationBusy() { return !!this.scopeKey && this.fileDiscovery.has(this.scopeKey) || !!this.fileRequest && (this.fileRequest.pending || this.fileRequest.unconfirmed); }
  projectId: string | null = null;
  projectRevision = 0;
  directory: IdeDirectory | null = null;
  directoryLoading = false;
  directories = new Map<string, IdeDirectory>();
  expandedDirectories = new Set<string>([""]);
  error: string | null = null;
  searchQuery = "";
  searchResult: IdeSearchResult | null = null;
  searchLoading = false;
  searchError: string | null = null;
  history: IdeGitHistory | null = null;
  historyLoadingMore = false;
  workingCopies: ScmWorkingCopy[] = [];
  historyLoading = false;
  historyError: string | null = null;
  workingCopiesLoading = false;
  workingCopiesError: string | null = null;
  terminal: IdeTerminal | null = null;
  terminalStarting = false;
  terminalError: string | null = null;
  terminalVisible = false;
  closePending: string | null = null;
  reloadPending: string | null = null;
  onOpenFile: (() => void) | undefined;

  constructor(readonly api: IdeApi) {
    this.recovery = new EditorRecovery(api, () => this.emit(), documents => { this.recoverableDrafts = documents; this.restoreCurrentDrafts(); });
    this.development = new DevelopmentServices(api, this, () => this.emit());
    this.processHistory = new ProcessHistory(api, () => this.emit());
  }
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  snapshot = () => this.counter;
  private emit() { this.counter++; this.listeners.forEach(listener => listener()); }
  get scopeKey(){return this.projectId?ideScopeKey(this.projectId,this.workingCopy):null;}
  get drafts() { return this.scopeKey ? this.projects.get(this.scopeKey) ?? emptyDrafts() : emptyDrafts(); }
  get documents() { return this.drafts.documents; }
  get activeDocument() { return this.documents.find(document => document.path === this.drafts.activePath) ?? null; }
  get dirty() { return [...this.projects.values()].some(project => project.documents.some(document => document.content !== document.savedContent)); }
  get dirtyCount() { return this.documents.filter(document => document.content !== document.savedContent).length; }
  dirtyCountForProject(projectId: string) { return [...this.projects.values()].reduce((count,project)=>count+project.documents.filter(document=>document.projectId===projectId&&document.content!==document.savedContent).length,0); }
  async flushRecovery() { await this.recovery.flush(); return this.recovery.ready && (!this.recovery.available || !!this.recovery.view) && !this.recovery.error && !this.recovery.unsaved; }
  /** A baseline may only proceed if every draft was saved and no newer edit arrived. */
  async saveAll(projectId = this.projectId): Promise<boolean> {
    if (!projectId || projectId !== this.projectId) return false;
    const key=this.scopeKey;
    for (const document of [...this.documents]) {
      if (this.scopeKey !== key || document.saving) return false;
      if (document.content !== document.savedContent && !await this.saveFile(document.path)) return false;
    }
    await this.recovery.flush();
    return this.scopeKey === key && this.dirtyCount === 0;
  }
  async saveProjectFiles(projectId:string):Promise<boolean>{
    if(projectId!==this.projectId)return false;
    const revision=this.projectRevision;
    const documents=[...this.projects.values()].flatMap(project=>project.documents).filter(document=>document.projectId===projectId);
    for(const document of documents){
      if(this.projectId!==projectId||this.projectRevision!==revision||document.saving)return false;
      if(document.content===document.savedContent)continue;
      if(!document.binding&&!this.documents.includes(document)){this.error="Reopen the draft's working copy before saving it.";this.emit();return false;}
      const scope:IdeScope={expectedProjectId:projectId,expectedProjectRevision:revision,...(document.binding?{workingCopy:document.binding}:{})};
      if(!await this.saveDocument(document,scope))return false;
    }
    await this.recovery.flush();
    return this.projectId===projectId&&this.projectRevision===revision&&this.dirtyCountForProject(projectId)===0;
  }
  get recoveryReady() { return this.recovery.ready && !!this.recovery.view && !!this.workingCopy; }
  get terminalRequest() { return this.scopeKey ? this.terminalRequests.get(this.scopeKey) ?? null : null; }
  get terminalRecoveryRequired() { return !!this.terminalRequest?.unconfirmed || this.terminal?.evidence?.persistence === "pending"; }
  get terminalOwnsProject() { return !!this.terminal && ["running", "stopping", "unknown"].includes(this.terminal.phase); }
  get scope(): IdeScope | null { return this.projectId ? { expectedProjectId: this.projectId, expectedProjectRevision: this.projectRevision, ...(this.workingCopy?{workingCopy:this.workingCopy}:{}) } : null; }
  private current(scope: IdeScope, generation: number) { return this.generation === generation && this.projectId === scope.expectedProjectId && this.projectRevision === scope.expectedProjectRevision; }
  private checkProject(projectId: string, scope: IdeScope) { if (projectId !== scope.expectedProjectId) throw new Error("The desktop returned data for another project. Refresh the project before trying again."); }

  private checkpoint(document: IdeDocument) {
    const binding = document.binding; if (!binding) return;
    this.recovery.queue(document.content === document.savedContent
      ? { kind: "remove", binding, path: document.path }
      : { kind: "upsert", document: { binding, path: document.path, content: document.content, baseContent: document.savedContent, baseVersion: document.version, selectionLine: document.selectionLine } });
  }
  private restoreCurrentDrafts() {
    const binding = this.workingCopy; if (!binding) return;
    for (const saved of this.recoverableDrafts) {
      if (saved.binding.projectId !== binding.projectId || saved.binding.workingCopyId !== binding.workingCopyId || saved.binding.rootGeneration !== binding.rootGeneration || this.documents.some(file => file.path === saved.path)) continue;
      this.drafts.documents.push({ binding, projectId: binding.projectId, path: saved.path, content: saved.content, savedContent: saved.baseContent, version: saved.baseVersion, selectionLine: saved.selectionLine, saving: false, error: null, diskChanged: false, recovered: true });
      this.drafts.activePath ??= saved.path;
    }
    this.recoverableDrafts = this.recoverableDrafts.filter(saved => saved.binding.projectId !== binding.projectId || saved.binding.workingCopyId !== binding.workingCopyId || saved.binding.rootGeneration !== binding.rootGeneration);
    this.emit();
  }
  showRecovery(document: EditorDraftCheckpoint | null) { this.recoveryPreview = document; this.emit(); }
  discardRecovery(document: EditorDraftCheckpoint) {
    this.recovery.queue({ kind: "remove", binding: document.binding, path: document.path });
    this.recoverableDrafts = this.recoverableDrafts.filter(value => value !== document); this.recoveryPreview = null; this.emit();
  }
  async startWatching() {
    const scope = this.scope; if (!scope || !this.api.available || !this.api.watchStart || this.watcher) return;
    const generation = ++this.watcherGeneration;
    try {
      const watch = await this.api.watchStart(scope); this.checkProject(watch.binding.projectId, scope);
      if (generation !== this.watcherGeneration || this.projectId !== scope.expectedProjectId) { await this.api.watchStop?.({ watchId: watch.watchId }); return; }
      if(scope.workingCopy && ideScopeKey(scope.expectedProjectId,scope.workingCopy)!==ideScopeKey(watch.binding.projectId,watch.binding))throw Error("File watcher belongs to another working copy.");
      if(!this.workingCopy)this.adoptBinding(watch.binding);
      this.watcher = watch; this.watchError = null; this.restoreCurrentDrafts();
      for (const document of this.documents) if (document.content !== document.savedContent) this.checkpoint(document);
      await this.refreshFiles();
    } catch (error) { if (generation === this.watcherGeneration) { this.watchError = message(error); this.emit(); } }
  }
  async pollWatching() {
    if (this.watching || !this.watcher || !this.api.watchRead) return;
    const watch = this.watcher; this.watching = true;
    try {
      const next = await this.api.watchRead({ watchId: watch.watchId, afterSequence: watch.sequence });
      if (this.watcher !== watch) return;
      if (next.watchId !== watch.watchId || JSON.stringify(next.binding) !== JSON.stringify(watch.binding)) throw new Error("File watcher belongs to another working copy.");
      this.watcher = next; this.watchError = next.error;
      if (next.rescan || next.changes.length) {
        const event = { scopeKey: ideScopeKey(next.binding.projectId, next.binding), paths: next.changes.map(change => change.path), rescan: next.rescan };
        this.fileListeners.forEach(listener => listener(event));
        await this.refreshFiles();
      }
    } catch (error) { if (this.watcher === watch) { this.watchError = message(error); this.emit(); } }
    finally { this.watching = false; }
  }
  stopWatching() { this.watcherGeneration++; const watch = this.watcher; this.watcher = null; if (watch) void this.api.watchStop?.({ watchId: watch.watchId }).catch(() => {}); }

  private adoptBinding(binding:WorkingCopyBinding,rootPath?:string){
    if(binding.projectId!==this.projectId)throw Error("Working copy belongs to another project.");
    const oldKey=this.scopeKey!,newKey=ideScopeKey(binding.projectId,binding);
    if(!this.workingCopy && this.projects.has(oldKey) && !this.projects.has(newKey)){
      const drafts=this.projects.get(oldKey)!;for(const document of drafts.documents)document.binding=binding;
      this.projects.set(newKey,drafts);this.projects.delete(oldKey);
      const request=this.fileRequests.get(oldKey);if(request){this.fileRequests.set(newKey,request);this.fileRequests.delete(oldKey);}
    }
    this.workingCopy=binding;this.workingCopyRoot=rootPath??this.workingCopyRoot;this.selectedBindings.set(binding.projectId,binding);
    if(!this.projects.has(newKey))this.projects.set(newKey,emptyDrafts());
    this.development.bind();this.processHistory.bind(this.projectId, this.workingCopy);this.onWorkingCopyChange?.(binding);this.emit();
  }
  async selectWorkingCopy(workingCopyId:string,force=false,stillCurrent:()=>boolean=()=>true):Promise<boolean>{
    const projectId=this.projectId,revision=this.projectRevision;
    if(!stillCurrent()||!projectId||!this.api.resolveWorkingCopy)return false;
    if(!force&&this.workingCopy?.workingCopyId===workingCopyId)return true;
    const selection=++this.copySelection;
    try{
      if(!this.workingCopy&&workingCopyId!=="original"&&this.documents.length){
        const original=await this.api.resolveWorkingCopy({expectedProjectId:projectId,expectedProjectRevision:revision,workingCopyId:"original"});
        if(!stillCurrent()||selection!==this.copySelection||this.projectId!==projectId||this.projectRevision!==revision)return false;
        if(original.binding.projectId!==projectId||original.binding.workingCopyId!=="original")throw Error("Original working-copy response did not match the project.");
        this.adoptBinding(original.binding,original.rootPath);
      }
      if(!stillCurrent())return false;
      const resolved=await this.api.resolveWorkingCopy({expectedProjectId:projectId,expectedProjectRevision:revision,workingCopyId});
      if(!stillCurrent()||selection!==this.copySelection||this.projectId!==projectId||this.projectRevision!==revision)return false;
      if(resolved.binding.projectId!==projectId||resolved.binding.workingCopyId!==workingCopyId)throw Error("Working-copy response did not match the selection.");
      this.bind(projectId,revision,resolved.binding);
      if(!stillCurrent())return false;
      this.workingCopyRoot=resolved.rootPath;this.onWorkingCopyChange?.(resolved.binding);
      if(!stillCurrent())return false;
      this.emit();return true;
    }catch(error){if(stillCurrent()&&selection===this.copySelection&&this.projectId===projectId){this.error=message(error);this.emit();}return false;}
  }
  bind(projectId: string | null, projectRevision: number, binding:WorkingCopyBinding|null=projectId===this.projectId?this.workingCopy:this.selectedBindings.get(projectId??"")??null) {
    const nextKey=projectId?ideScopeKey(projectId,binding):null;
    if (projectId === this.projectId && projectRevision === this.projectRevision && nextKey===this.scopeKey) return;
    const differentProject = nextKey !== this.scopeKey;
    if(projectId===this.projectId&&!this.workingCopy&&binding?.workingCopyId==="original"&&this.scopeKey&&nextKey&&!this.projects.has(nextKey)){
      const drafts=this.projects.get(this.scopeKey);if(drafts){for(const document of drafts.documents)document.binding=binding;this.projects.set(nextKey,drafts);this.projects.delete(this.scopeKey);}
      const request=this.fileRequests.get(this.scopeKey);if(request){this.fileRequests.set(nextKey,request);this.fileRequests.delete(this.scopeKey);}
    }
    if (differentProject) {this.stopWatching();this.copySelection++;}
    this.projectId = projectId; this.projectRevision = projectRevision;this.workingCopy=binding;this.workingCopyRoot=null; this.generation++; this.searchGeneration++;
    if(binding){this.selectedBindings.set(binding.projectId,binding);}
    if (nextKey && !this.projects.has(nextKey)) this.projects.set(nextKey, emptyDrafts());
    this.development.bind();
    this.processHistory.bind(this.projectId, this.workingCopy);
    this.pendingReads.clear(); this.directory = null; this.directories.clear(); this.directoryLoading = false;
    this.expandedDirectories = new Set([""]); this.error = null; this.searchResult = null; this.searchLoading = false;
    this.searchError = null; this.history = null; this.historyGeneration++; this.historyLoadingMore = false; this.historyLoading = false; this.historyError = null;
    this.workingCopies = []; this.workingCopiesLoading = false; this.workingCopiesError = null;
    this.closePending = null; this.reloadPending = null;
    this.terminalStarting = !!nextKey && this.terminalStarts.has(nextKey);
    if (differentProject) { this.searchQuery = ""; this.terminal = nextKey ? this.terminals.get(nextKey) ?? null : null; this.terminalError = this.terminalRequest?.error ?? null; this.terminalVisible = this.terminalOwnsProject || this.terminalStarting || this.terminalRecoveryRequired; }
    this.emit();
  }

  async loadDirectory(path = "") {
    const scope = this.scope; if (!scope || !this.api.available) return;
    const generation = this.generation;
    this.directoryLoading = true; this.error = null; this.emit();
    try {
      const directory = await this.api.listDirectory({ ...scope, path });
      this.checkProject(directory.projectId, scope);
      if (directory.path !== path) throw new Error("The folder response did not match the requested path.");
      if (!this.current(scope, generation)) return;
      this.directories.set(path, directory); if (!path) this.directory = directory;
    } catch (error) { if (this.current(scope, generation)) this.error = message(error); }
    finally { if (this.current(scope, generation)) { this.directoryLoading = false; this.emit(); } }
  }
  async toggleDirectory(path: string) {
    if (this.expandedDirectories.has(path)) this.expandedDirectories.delete(path);
    else { this.expandedDirectories.add(path); if (!this.directories.has(path)) void this.loadDirectory(path); }
    this.emit();
  }
  async refreshFiles() {
    if (this.refreshing) return; this.refreshing = true;
    try { await Promise.all([...this.expandedDirectories].map(path => this.loadDirectory(path))); await Promise.all(this.documents.map(document => this.refreshDocument(document))); }
    finally { this.refreshing = false; }
  }
  async openFile(path: string, line = 1, stillCurrent: () => boolean = () => true) {
    const scope = this.scope; if (!stillCurrent() || !scope || !this.api.available) return;
    const existing = this.documents.find(document => document.path === path);
    if (existing) { this.drafts.activePath = path; existing.selectionLine = line; this.emit(); if (stillCurrent()) this.onOpenFile?.(); return; }
    if (this.pendingReads.get(path)?.stillCurrent()) return;
    const generation = this.generation, pending = { stillCurrent }; this.pendingReads.set(path, pending); this.error = null; this.emit();
    try {
      if (!stillCurrent()) return;
      const file = await this.api.readFile({ ...scope, path });
      if (!stillCurrent() || !this.current(scope, generation)) return;
      this.checkProject(file.projectId, scope);
      if (file.path !== path) throw new Error("The file response did not match the requested path.");
      this.drafts.documents.push({ ...file, binding:scope.workingCopy??this.workingCopy??undefined, savedContent: file.content, saving: false, error: null, diskChanged: false, selectionLine: line });
      this.drafts.activePath = path; if (stillCurrent()) this.onOpenFile?.();
    } catch (error) { if (stillCurrent() && this.current(scope, generation)) this.error = message(error); }
    finally {
      if (this.pendingReads.get(path) === pending) this.pendingReads.delete(path);
      if (stillCurrent() && this.current(scope, generation)) this.emit();
    }
  }
  selectFile(path: string) { if (this.documents.some(document => document.path === path)) { this.drafts.activePath = path; this.closePending = null; this.reloadPending = null; this.emit(); } }
  editFile(path: string, content: string) { const document = this.documents.find(file => file.path === path); if (!document) return; document.content = content; this.checkpoint(document); this.development.scheduleDiagnostics(); this.emit(); }
  async applyLanguageEdits(groups: RenameGroup[]) {
    const scope = this.scope, generation = this.generation; if (!scope || groups.length > 64) return false;
    const prepared: { document: IdeDocument; content: string; original: string; fresh: boolean }[] = [];
    try {
      for (const group of groups) {
        let document = this.documents.find(file => file.path === group.path); const fresh = !document;
        if (!document) { const file = await this.api.readFile({ ...scope, path: group.path }); this.checkProject(file.projectId, scope); if (file.path !== group.path) throw Error("Rename returned another path."); document = { ...file, binding:scope.workingCopy??this.workingCopy??undefined, savedContent: file.content, saving: false, error: null, diskChanged: false, selectionLine: 1 }; }
        if (!this.current(scope, generation) || document.saving || document.content !== group.content) throw Error("A file changed during rename. Run rename again against the current buffers.");
        let content = document.content, previous = content.length;
        for (const edit of [...group.edits].sort((a, b) => b.start - a.start)) {
          if (!Number.isInteger(edit.start) || !Number.isInteger(edit.length) || edit.start < 0 || edit.length < 0 || edit.start + edit.length > previous) throw Error("Rename contained overlapping or invalid edits.");
          content = content.slice(0, edit.start) + edit.text + content.slice(edit.start + edit.length); previous = edit.start;
        }
        prepared.push({ document, content, original: document.content, fresh });
      }
      if (!this.current(scope, generation) || prepared.some(item => item.document.saving || item.document.content !== item.original)) throw Error("A buffer changed during rename. No rename edits were applied.");
      for (const item of prepared) { if (item.fresh) this.documents.push(item.document); item.document.content = item.content; this.checkpoint(item.document); }
      this.development.scheduleDiagnostics(); this.emit(); return true;
    } catch (error) { if (this.current(scope, generation)) { this.error = message(error); this.emit(); } return false; }
  }
  requestClose(path: string) {
    const document = this.documents.find(file => file.path === path); if (!document || document.saving) return;
    if (document.content !== document.savedContent) { this.closePending = path; this.emit(); }
    else this.closeFile(path);
  }
  cancelClose() { this.closePending = null; this.emit(); }
  closeFile(path: string) {
    const drafts = this.drafts, index = drafts.documents.findIndex(file => file.path === path);
    if (index < 0 || drafts.documents[index].saving) return;
    const document = drafts.documents[index], binding = document.binding;
    if (binding) this.recovery.queue({ kind: "remove", binding, path });
    drafts.documents.splice(index, 1);
    if (drafts.activePath === path) drafts.activePath = drafts.documents[Math.min(index, drafts.documents.length - 1)]?.path ?? null;
    this.closePending = null; this.emit();
  }
  async saveFile(path: string) {
    const scope = this.scope, document = this.documents.find(file => file.path === path);
    if(!scope||!document)return false;
    return this.saveDocument(document,scope);
  }
  private async saveDocument(document:IdeDocument,scope:IdeScope){
    if (document.saving || document.content === document.savedContent) return false;
    const path=document.path;
    const content = document.content, expectedVersion = document.version;
    document.saving = true; document.error = null; this.emit();
    try {
      const file = await this.api.saveFile({ ...scope, path, content, expectedVersion }); this.checkProject(file.projectId, scope);
      if (file.path !== path || file.content !== content) throw new Error("Save confirmation did not match this file. Reload the disk version before saving again.");
      document.savedContent = file.content; document.version = file.version; document.diskChanged = false; document.recovered = false; this.checkpoint(document);
      return true;
    } catch (error) { document.error = message(error); return false; }
    finally { document.saving = false; this.emit(); }
  }
  async saveAndClose(path: string) { const key = this.scopeKey; if (await this.saveFile(path) && this.scopeKey === key) { const document = this.documents.find(file => file.path === path); if (document && document.content === document.savedContent) this.closeFile(path); } }
  async refreshActiveFile() {
    if (this.activeDocument) await this.refreshDocument(this.activeDocument);
  }
  private async refreshDocument(document: IdeDocument) {
    const scope = this.scope, generation = this.generation;
    if (!scope || !document || document.saving || !this.api.available) return;
    const versionAtRequest = document.version;
    try {
      const disk = await this.api.readFile({ ...scope, path: document.path }); this.checkProject(disk.projectId, scope);
      if (!this.current(scope, generation) || disk.path !== document.path || document.saving || document.version !== versionAtRequest) return;
      if (disk.version !== document.version) {
        if (document.content === document.savedContent) { document.content = disk.content; document.savedContent = disk.content; document.version = disk.version; document.diskChanged = false; }
        else document.diskChanged = true;
        this.emit();
      }
    } catch (error) { if (this.current(scope, generation)) { document.diskChanged = true; document.error = `The disk file is unavailable. Your buffer is kept. ${message(error)}`; this.emit(); } }
  }
  requestReload(path: string) { this.reloadPending = path; this.emit(); }
  cancelReload() { this.reloadPending = null; this.emit(); }
  async reloadFile(path: string) {
    const scope = this.scope, document = this.documents.find(file => file.path === path), generation = this.generation;
    if (!scope || !document || document.saving) return;
    const contentAtRequest = document.content, versionAtRequest = document.version;
    try {
      const disk = await this.api.readFile({ ...scope, path }); this.checkProject(disk.projectId, scope);
      if (disk.path !== path) throw new Error("The file response did not match the requested path.");
      if (!this.current(scope, generation) || document.content !== contentAtRequest || document.saving || document.version !== versionAtRequest) return;
      Object.assign(document, disk, { savedContent: disk.content, diskChanged: false, error: null }); this.reloadPending = null;
      this.checkpoint(document);
    } catch (error) { if (this.current(scope, generation)) document.error = message(error); }
    finally { if (this.current(scope, generation)) this.emit(); }
  }
  async changeEntry(operation: IdeEntryOperation) {
    operation={...operation};
    const scope = this.scope; if (!scope || !this.api.changeEntry || this.fileOperationBusy) return false;
    const originalGeneration=this.generation;
    if(this.api.entryChangeRecovery&&!this.fileDiscovered.has(this.scopeKey!)){
      await this.discoverFileOperation();
      if(!this.current(scope,originalGeneration)||!this.fileDiscovered.has(this.scopeKey!)||this.fileOperationBusy)return false;
    }
    const affected = this.documents.filter(document => document.path === operation.path || document.path.startsWith(`${operation.path}/`));
    if (affected.some(document => document.saving || document.content !== document.savedContent)) { this.error = "Save or close the unsaved files in this entry before moving or deleting it."; this.emit(); return false; }
    const generation = this.generation, commandId = crypto.randomUUID(), key=this.scopeKey!;
    const original: FileRequest = { input: {...scope,...(scope.workingCopy?{workingCopy:{...scope.workingCopy}}:{}),commandId,operation}, pending:true, unconfirmed:true, inspecting:false, confirmed:false, applied:false, view:null, error:null, drafts:this.drafts };
    this.fileRequests.set(key,original); this.error = null; this.emit();
    try {
      const result = await this.api.changeEntry(original.input);
      if("status" in result){
        const request=result.request,input=original.input;
        if(result.status!=="notAdmitted"||typeof result.detail!=="string"||!request||request.projectId!==input.expectedProjectId||request.commandId!==input.commandId||request.originalProjectRevision!==input.expectedProjectRevision||!sameFileOperation(request.operation,input.operation)||!sameFileBinding(request.requestedBinding,input.workingCopy))throw Error("The non-admission response did not match the original file request.");
        // Only this live, exact native response establishes non-admission. An
        // absent receipt or a rejected/lost IPC promise never takes this path.
        if(original.view)throw Error("The non-admission response conflicts with observed file evidence.");
        original.confirmed=true;original.pending=false;original.unconfirmed=false;original.error=result.detail;
        for(const [scopeKey,retained] of this.fileRequests)if(retained===original){this.fileRequests.delete(scopeKey);this.fileDiscovered.delete(scopeKey);}
        if(this.current(scope,generation))this.error=result.detail;
        return false;
      }
      this.acceptFileResult(original,result);
      if (this.current(scope, generation)) {
        this.expandedDirectories = new Set([""]); await this.refreshFiles();
        if (operation.kind === "createFile") await this.openFile(operation.path);
      }
      return true;
    } catch (error) {
      if (!original.confirmed) { original.error=message(error); original.unconfirmed=true; if(this.current(scope,generation))this.error=original.error; }
      return original.confirmed;
    }
    finally { original.pending=false; this.emit(); }
  }
  private acceptFileResult(original:FileRequest,result:IdeEntryChange) {
    const {operation,commandId,expectedProjectId}=original.input;
    if(result.projectId!==expectedProjectId||result.commandId!==commandId||result.path!==operation.path||result.destination!==(operation.kind==="rename"?operation.destination:null))throw Error("The file-operation acknowledgment did not match the original request. Inspect it before continuing.");
    if(original.applied)return;
    const drafts=original.drafts;
    if(drafts&&operation.kind==="rename"){
      for(const file of drafts.documents)if(file.path===operation.path||file.path.startsWith(`${operation.path}/`))file.path=operation.destination+file.path.slice(operation.path.length);
      if(drafts.activePath===operation.path||drafts.activePath?.startsWith(`${operation.path}/`))drafts.activePath=operation.destination+drafts.activePath.slice(operation.path.length);
    }else if(drafts&&operation.kind==="trash"){
      drafts.documents=drafts.documents.filter(file=>{
        if(file.path!==operation.path&&!file.path.startsWith(`${operation.path}/`))return true;
        if(file.saving||file.content!==file.savedContent){file.error="The disk entry moved to Trash. Your newer unsaved buffer is retained.";file.diskChanged=true;return true;}
        return false;
      });
      if(!drafts.documents.some(file=>file.path===drafts.activePath))drafts.activePath=drafts.documents[0]?.path??null;
    }
    original.applied=true;original.confirmed=true;original.pending=false;original.unconfirmed=false;original.error=null;
  }
  private validateFileRecovery(original:FileRequest,view:IdeEntryRecovery) {
    const input=original.input,request=view.request;
    if(view.executionAvailable!==false||!Number.isSafeInteger(view.revision)||view.revision<1||!request||request.projectId!==input.expectedProjectId||request.commandId!==input.commandId||request.originalProjectRevision!==input.expectedProjectRevision||!sameFileOperation(request.operation,input.operation)||!view.binding||view.binding.projectId!==input.expectedProjectId||!sameFileBinding(request.requestedBinding,input.workingCopy)||(input.workingCopy&&!sameFileBinding(view.binding,input.workingCopy))||typeof view.writeFenceRetained!=="boolean"||typeof view.originalCoreMatches!=="boolean"||!["prepared","running","completed","rejected","unknown"].includes(view.phase)||(!view.writeFenceRetained&&view.phase!=="completed"&&view.phase!=="rejected"))throw Error("The file recovery did not match the retained original request.");
    if(view.phase==="completed"){
      const result=view.result,operation=input.operation;
      if(!result||result.projectId!==input.expectedProjectId||result.commandId!==input.commandId||result.path!==operation.path||result.destination!==(operation.kind==="rename"?operation.destination:null))throw Error("The saved file result did not match the original request.");
    }else if(view.result!==null)throw Error("The file recovery contained an unexpected result.");
    if(original.view&&view.revision<original.view.revision)throw Error("File recovery returned an older receipt.");
  }
  async inspectFileOperation() {
    const original=this.fileRequest;if(!original||original.inspecting||!this.api.inspectEntryChange)return;
    original.inspecting=true;this.emit();
    try{
      const view=await this.api.inspectEntryChange({projectId:original.input.expectedProjectId,commandId:original.input.commandId});
      if(!view)throw Error("The original file request is not yet recorded. Keep this request; no new operation was submitted.");
      this.validateFileRecovery(original,view);original.view=view;
      if(view.phase==="completed"&&!view.writeFenceRetained){if(!view.result)throw Error("The saved file result is missing.");this.acceptFileResult(original,view.result);}
      else if(view.phase==="rejected"&&!view.writeFenceRetained){original.confirmed=true;original.pending=false;original.unconfirmed=false;original.error=view.detail;}
      else {original.unconfirmed=true;original.error=view.detail??"The original file request remains pending or uncertain. Its write fence is retained.";}
      if(this.fileRequest===original){this.error=original.error;await this.refreshFiles();}
    }catch(error){if(!original.confirmed)original.error=message(error);if(this.fileRequest===original)this.error=original.error;}
    finally{original.inspecting=false;this.emit();}
  }
  async discoverFileOperation() {
    const scope=this.scope,key=this.scopeKey,generation=this.generation;
    if(!scope||!key||!this.api.entryChangeRecovery)return;
    if(this.fileRequests.has(key)){this.fileDiscovered.add(key);return;}
    if(this.fileDiscovery.has(key))return;
    this.fileDiscovery.add(key);this.emit();
    try{
      const view=await this.api.entryChangeRecovery(scope);
      if(!this.current(scope,generation)||this.fileRequests.has(key))return;
      if(!view){this.fileDiscovered.add(key);return;}
      const request=view.request;
      const original:FileRequest={input:{expectedProjectId:request.projectId,expectedProjectRevision:request.originalProjectRevision,...(request.requestedBinding?{workingCopy:request.requestedBinding}:{}),commandId:request.commandId,operation:request.operation},pending:false,unconfirmed:view.writeFenceRetained,inspecting:false,confirmed:!view.writeFenceRetained,applied:false,view:null,error:view.detail,drafts:null};
      if(view.binding.projectId!==scope.expectedProjectId||(scope.workingCopy&&!sameFileBinding(view.binding,scope.workingCopy)))throw Error("File recovery belongs to another working copy.");
      this.validateFileRecovery(original,view);original.view=view;this.fileRequests.set(key,original);this.fileDiscovered.add(key);
    }catch(error){if(this.current(scope,generation))this.error=message(error);}
    finally{this.fileDiscovery.delete(key);this.emit();}
  }
  dismissFileOperation() {const original=this.fileRequest;if(!original||original.pending||original.unconfirmed)return;this.fileRequests.delete(this.scopeKey!);this.emit();}
  setSearchQuery(query: string) { this.searchQuery = query; this.searchGeneration++; this.searchLoading = false; this.searchResult = null; this.emit(); }
  async search(caseSensitive: boolean) {
    const scope = this.scope, query = this.searchQuery.trim(), generation = this.generation;
    if (!scope || !query || !this.api.available) return;
    const searchGeneration = ++this.searchGeneration; this.searchLoading = true; this.searchError = null; this.searchResult = null; this.emit();
    try {
      const result = await this.api.search({ ...scope, query, caseSensitive }); this.checkProject(result.projectId, scope);
      if (this.current(scope, generation) && this.searchGeneration === searchGeneration) this.searchResult = result;
    } catch (error) { if (this.current(scope, generation) && this.searchGeneration === searchGeneration) this.searchError = message(error); }
    finally { if (this.current(scope, generation) && this.searchGeneration === searchGeneration) { this.searchLoading = false; this.emit(); } }
  }
  async refreshHistory() {
    const scope = this.scope, generation = this.generation; if (!scope || !this.api.available || this.historyLoading) return;
    const historyGeneration = ++this.historyGeneration;
    this.historyLoading = true; this.historyLoadingMore = false; this.historyError = null; this.emit();
    try {
      const history = await this.api.gitHistory(scope);
      if (!this.current(scope, generation) || historyGeneration !== this.historyGeneration) return;
      this.checkHistory(history, scope);
      this.history = history;
    } catch (error) {
      if (this.current(scope, generation) && historyGeneration === this.historyGeneration) { this.history = null; this.historyError = message(error); }
    } finally {
      if (this.current(scope, generation) && historyGeneration === this.historyGeneration) { this.historyLoading = false; this.emit(); }
    }
  }
  async refreshWorkingCopies() {
    const scope = this.scope, generation = this.generation;
    if (!scope || !this.api.available || this.workingCopiesLoading) return;
    this.workingCopiesLoading = true; this.workingCopiesError = null; this.emit();
    try {
      const copies = await this.api.worktrees(scope);
      if (!this.current(scope, generation)) return;
      this.checkProject(copies.projectId, scope);
      this.workingCopies = copies.workingCopies;
    } catch (error) {
      if (this.current(scope, generation)) this.workingCopiesError = message(error);
    } finally {
      if (this.current(scope, generation)) { this.workingCopiesLoading = false; this.emit(); }
    }
  }
  private checkHistory(page: IdeGitHistory, scope: IdeScope, previous?: IdeGitHistory) {
    if (page.projectId !== scope.expectedProjectId || page.workingCopy.projectId !== scope.expectedProjectId) throw new Error("History belongs to another project.");
    const expected = scope.workingCopy ?? this.workingCopy;
    if (expected ? ideScopeKey(page.projectId, page.workingCopy) !== ideScopeKey(scope.expectedProjectId, expected) : page.workingCopy.workingCopyId !== "original") throw new Error("History belongs to another working copy. Refresh the graph.");
    if (!page.workingCopy.rootGeneration || !page.repositoryId || !page.refsToken) throw new Error("History is missing its repository identity. Refresh the graph.");
    if (previous && (page.repositoryId !== previous.repositoryId || page.refsToken !== previous.refsToken || ideScopeKey(page.projectId, page.workingCopy) !== ideScopeKey(previous.projectId, previous.workingCopy))) throw new Error("Repository history changed. Refresh the graph before loading more commits.");
    const commits = [...(previous?.commits ?? []), ...page.commits];
    if (new Set(commits.map(commit => commit.id)).size !== commits.length || (page.nextCursor && (page.nextCursor.refsToken !== page.refsToken || page.nextCursor.offset !== commits.length))) throw new Error("History pages no longer match. Refresh the graph before loading more commits.");
  }
  async loadOlderHistory() {
    const scope = this.scope, generation = this.generation, previous = this.history;
    if (!scope || !this.api.available || this.historyLoading || this.historyLoadingMore || !previous?.nextCursor) return;
    const historyGeneration = this.historyGeneration;
    this.historyLoadingMore = true; this.historyError = null; this.emit();
    try {
      const page = await this.api.gitHistory({ ...scope, workingCopy: previous.workingCopy, cursor: previous.nextCursor });
      if (!this.current(scope, generation) || historyGeneration !== this.historyGeneration || this.history !== previous) return;
      this.checkHistory(page, scope, previous);
      this.history = { ...page, commits: [...previous.commits, ...page.commits] };
    } catch (error) {
      if (this.current(scope, generation) && historyGeneration === this.historyGeneration) this.historyError = message(error);
    } finally {
      if (this.current(scope, generation) && historyGeneration === this.historyGeneration) { this.historyLoadingMore = false; this.emit(); }
    }
  }
  setTerminalVisible(visible: boolean) { this.terminalVisible = visible; this.emit(); }
  async startTerminal() {
    const selectedProject = this.projectId;
    if(this.api.resolveWorkingCopy&&!this.workingCopy&&!await this.selectWorkingCopy("original"))return;
    // Resolution may adopt the original binding; a switch to another project must not launch there.
    if (selectedProject !== this.projectId) return;
    const scope=this.scope,key=this.scopeKey;
    if(!scope||!key||!this.api.available||this.terminalStarts.has(key)||this.terminalOwnsProject||this.terminalRecoveryRequired)return;
    const input: TerminalStartInput = {...scope, ...(scope.workingCopy ? {workingCopy: {...scope.workingCopy}} : {}), requestId: crypto.randomUUID(), rows:24, cols:80};
    const attempt: TerminalRequest = {input, pending:false, unconfirmed:true, error:null, dispatchEpoch:0, inspectEpoch:0, inspecting:false, recovering:false, inspectionStatus:null, stopEpoch:0, stopStatus:null, failedStart:null};
    this.terminalRequests.set(key,attempt);
    await this.dispatchTerminal(key,attempt);
  }
  async recoverTerminalStart() {
    const key=this.scopeKey,attempt=this.terminalRequest;
    if(!key||!attempt||!this.terminalRecoveryRequired)return;
    // Recovery can only reconcile the original owner and saved metadata. It must
    // never fall back to start, including after a restart or a lost recovery reply.
    if(!this.api.recoverTerminalRequest){attempt.inspectionStatus="Original terminal recovery is unavailable.";this.emit();return;}
    await this.readOriginalTerminalRequest(true);
  }
  async inspectTerminalRequest() { await this.readOriginalTerminalRequest(false); }
  private async readOriginalTerminalRequest(recover: boolean) {
    const key=this.scopeKey,attempt=this.terminalRequest,generation=this.generation;
    if(!key||!attempt||!(recover?this.api.recoverTerminalRequest:this.api.inspectTerminalRequest))return;
    const input=attempt.input,epoch=++attempt.inspectEpoch;
    const current=()=>this.scopeKey===key&&this.generation===generation&&this.terminalRequests.get(key)===attempt&&attempt.inspectEpoch===epoch;
    attempt.inspecting=true;attempt.recovering=recover;attempt.inspectionStatus=null;attempt.failedStart=null;this.emit();
    try{
      const result=recover?await this.api.recoverTerminalRequest!(input):await this.api.inspectTerminalRequest!({projectId:input.expectedProjectId,requestId:input.requestId});
      if(!current())return;
      if(result.projectId!==input.expectedProjectId||result.requestId!==input.requestId||result.executionAvailable!==false)throw Error("Inspection belongs to another terminal request.");
      const history=result.history&&validateProcessHistory(result.history,{projectId:input.expectedProjectId,requestId:input.requestId,binding:input.workingCopy,projectRevision:input.expectedProjectRevision,kind:'ptyShell'});
      if(result.terminal){
        if(!history||!history.liveCoreMatches||history.intent.processRunId!==result.terminal.sessionId||
          !result.terminal.binding||!sameProcessCopy(history.intent.descriptor.binding,result.terminal.binding))throw Error("Inspection has no matching live terminal record.");
        if(recover&&result.terminal.phase==='exited')this.validateRecoveredTerminalExit(result.terminal,history);
        this.adoptTerminal(key,attempt,result.terminal,recover);
        // A confirmed native handle supersedes a lost start reply. A late error
        // from that invocation must not remove Stop or reclassify it as unknown.
        attempt.dispatchEpoch++;attempt.pending=false;attempt.error=null;
        this.terminalStarts.delete(key);this.terminalStarting=false;this.terminalError=null;
        attempt.inspectionStatus=recover?"Original terminal recovery inspected. Unresolved effects remain blocked.":"Original terminal found.";
      }else{
        if(result.failedStartSettled===true&&history?.liveCoreMatches&&!history.observationPending&&['launchNotStarted','spawnFailed'].includes(history.phase)){
          attempt.failedStart={processRunId:history.intent.processRunId,revision:history.receipt.revision};
          attempt.inspectionStatus="The original start failed. Acknowledge this result before requesting another terminal.";
        }else attempt.inspectionStatus=history?"Saved record found. No live terminal is available.":"No result observed yet. The original request remains unresolved.";
      }
    }catch(error){if(current()){attempt.inspectionStatus=message(error);}}
    finally{if(attempt.inspectEpoch===epoch){attempt.inspecting=false;attempt.recovering=false;if(this.scopeKey===key&&this.terminalRequests.get(key)===attempt)this.emit();}}
  }
  private validateRecoveredTerminalExit(terminal: IdeTerminal, history: NativeProcessHistory) {
    const evidence=terminal.evidence, last=history.observations.at(-1), observed=terminal.observation;
    if(!evidence||evidence.persistence!=='retained'||evidence.pendingObservations!==0||history.observationPending||
      history.phase!=='leaderExited'||last?.source!=='nativeWaitid'||last.data.kind!=='leaderExited'||!observed)
      throw Error("Recovery has no retained native exit observation.");
    const data=last.data;
    const receiptKeys=['projectId','processRunId','commandId','eventId','revision','projectSequence','requestDigest','executionAvailable'] as const;
    if(receiptKeys.some(key=>evidence.receipt[key]!==history.receipt[key])||history.receipt.eventId!==last.eventId||history.receipt.commandId!==last.eventId||history.receipt.revision!==last.sequence+1||
      data.startedAtMs!==observed.startedAtMs||data.endedAtMs!==observed.endedAtMs||data.durationMs!==observed.durationMs||
      data.exitCode!==observed.exitCode||data.signal!==observed.signal||
      !(data.exitCode!==null&&Number.isSafeInteger(data.exitCode)&&data.exitCode>=0&&data.signal===null||
        data.exitCode===null&&typeof data.signal==='string'&&data.signal.length>0))
      throw Error("Recovery exit does not match its original saved native evidence.");
  }
  acknowledgeTerminalStartFailure() {
    const key=this.scopeKey,attempt=this.terminalRequest;
    if(!key||!attempt?.failedStart||attempt.inspecting||this.terminals.get(key)?.evidence?.requestId===attempt.input.requestId)return;
    // Dismiss only a native, terminal failed-start observation. This changes no
    // native owner or receipt and never launches; a new click gets fresh admission.
    attempt.dispatchEpoch++;attempt.inspectEpoch++;attempt.stopEpoch++;
    this.terminalRequests.delete(key);this.terminalStarts.delete(key);
    this.terminalStarting=false;this.terminalError=null;this.emit();
  }
  async stopOriginalTerminalRequest() {
    const key=this.scopeKey,attempt=this.terminalRequest,generation=this.generation;
    if(!key||!attempt||!this.api.stopTerminalRequest)return;
    const epoch=++attempt.stopEpoch,input=attempt.input;
    const current=()=>this.scopeKey===key&&this.generation===generation&&this.terminalRequests.get(key)===attempt&&attempt.stopEpoch===epoch;
    attempt.stopStatus="Requesting Stop for the original terminal…";this.emit();
    try{
      const result=await this.api.stopTerminalRequest({projectId:input.expectedProjectId,requestId:input.requestId});
      if(!current())return;
      if(result.projectId!==input.expectedProjectId||result.requestId!==input.requestId||result.executionAvailable!==false||
        typeof result.found!=='boolean'||typeof result.stopRequested!=='boolean'||result.stopRequested&&!result.found)throw Error("Stop acknowledgment does not match the original terminal request.");
      attempt.stopStatus=result.stopRequested?"Stop requested. Inspect the original request for its outcome.":"No running terminal confirmed. The original request remains unresolved.";
    }catch(error){if(current())attempt.stopStatus=message(error);}
    finally{if(current())this.emit();}
  }
  private adoptTerminal(key:string,attempt:TerminalRequest,terminal:IdeTerminal,reconcileOriginal=false) {
    const input=attempt.input;this.checkProject(terminal.projectId,input);
    if(input.workingCopy&&(!terminal.binding||!sameProcessCopy(input.workingCopy,terminal.binding)))throw Error("Terminal belongs to another working copy.");
    const evidence=terminal.evidence;
    if(!evidence||evidence.requestId!==input.requestId||evidence.processRunId!==terminal.sessionId||evidence.executionAvailable!==false||!Number.isSafeInteger(evidence.pendingObservations)||evidence.pendingObservations<0)throw Error("Terminal response does not identify the original request and native session.");
    validateProcessReceipt(evidence.receipt,input.expectedProjectId,evidence.processRunId);
    const previous=this.terminals.get(key);
    if(previous?.evidence?.requestId===input.requestId&&previous.sessionId!==terminal.sessionId)throw Error("Original terminal request changed its native session.");
    if(previous?.sessionId===terminal.sessionId){
      if(!this.updateTerminal(terminal,reconcileOriginal))throw Error("Terminal recovery conflicts with its previous native observation.");
    }else{this.terminals.set(key,terminal);if(this.scopeKey===key)this.terminal=terminal;}
    attempt.unconfirmed=false;
  }
  private async dispatchTerminal(key:string,attempt:TerminalRequest) {
    const input=attempt.input,epoch=++attempt.dispatchEpoch;
    this.terminalStarts.add(key);attempt.pending=true;attempt.error=null;
    if(this.scopeKey===key){this.terminalStarting=true;this.terminalVisible=true;this.terminalError=null;this.emit();}
    try{
      const terminal=await this.api.startTerminal(input);
      if(attempt.dispatchEpoch===epoch)this.adoptTerminal(key,attempt,terminal);
    }catch(error){if(attempt.dispatchEpoch===epoch){attempt.unconfirmed=true;attempt.error=message(error);if(this.scopeKey===key)this.terminalError=attempt.error;}}
    finally{if(attempt.dispatchEpoch===epoch){attempt.pending=false;this.terminalStarts.delete(key);if(this.scopeKey===key){this.terminalStarting=false;this.emit();}}}
  }
  updateTerminal(terminal:IdeTerminal,reconcileOriginal=false){
    const pair=[...this.terminals].find(([,value])=>value.projectId===terminal.projectId&&value.sessionId===terminal.sessionId);if(!pair)return false;
    const [key,previous]=pair;if(previous.binding&&(!terminal.binding||!sameProcessCopy(terminal.binding,previous.binding)))return false;
    if(previous.evidence){
      const next=terminal.evidence;
      if(!next||next.processRunId!==terminal.sessionId||next.requestId!==previous.evidence.requestId||next.processRunId!==previous.evidence.processRunId||next.receipt.revision<previous.evidence.receipt.revision)return false;
      try{validateProcessReceipt(next.receipt,previous.projectId,previous.evidence.processRunId);}catch{return false;}
    }
    // Only explicit metadata recovery may resolve a pending exit.
    // Its native waiter must already have confirmed settlement; reads cannot do so.
    const recoveredExit=reconcileOriginal&&previous.phase==='unknown'&&terminal.phase==='exited'&&
      previous.evidence?.persistence==='pending'&&terminal.evidence?.persistence==='retained'&&
      terminal.evidence.receipt.revision>previous.evidence.receipt.revision&&
      Number.isSafeInteger(terminal.observation?.endedAtMs)&&Number.isSafeInteger(terminal.observation?.durationMs);
    if((previous.phase==='exited'||previous.phase==='unknown')&&terminal.phase!==previous.phase&&!recoveredExit)return false;
    if(previous.observation&&terminal.observation){
      const before=previous.observation,after=terminal.observation;
      if(before.startedAtMs!==after.startedAtMs||
        before.endedAtMs!==null&&before.endedAtMs!==after.endedAtMs||
        before.durationMs!==null&&before.durationMs!==after.durationMs||
        before.exitCode!==null&&before.exitCode!==after.exitCode||
        before.signal!==null&&before.signal!==after.signal)return false;
    }else if(previous.observation)return false;
    if(previous.phase===terminal.phase&&previous.message===terminal.message&&JSON.stringify(previous.observation)===JSON.stringify(terminal.observation)&&JSON.stringify(previous.evidence)===JSON.stringify(terminal.evidence))return true;
    const updated={...terminal,output:previous.output,nextSequence:previous.nextSequence,reset:previous.reset};this.terminals.set(key,updated);
    if(this.scopeKey===key){this.terminal=updated;this.emit();}
    return true;
  }
  reportTerminalError(error: unknown) { const next = message(error); if (this.terminalError !== next) { this.terminalError = next; this.emit(); } }
  async stopTerminal() {
    const terminal = this.terminal; if (!terminal || !this.terminalOwnsProject) return;
    this.terminalError = null;
    try { const stopped = await this.api.stopTerminal({ projectId: terminal.projectId, sessionId: terminal.sessionId }); this.updateTerminal(stopped); }
    catch (error) { if (terminal.sessionId === this.terminal?.sessionId) this.reportTerminalError(error); }
  }
}

export function useIdeWorkspace({ api, runtimeReady, projectId, projectRevision, onOpenFile, onWorkingCopyChange }: { api: IdeApi; runtimeReady: boolean; projectId: string | null; projectRevision: number; onOpenFile?: () => void; onWorkingCopyChange?:(binding:WorkingCopyBinding)=>void }) {
  const workspace = useMemo(() => new IdeWorkspace(api), [api]);
  useSyncExternalStore(workspace.subscribe, workspace.snapshot, workspace.snapshot);
  workspace.onOpenFile = onOpenFile;workspace.onWorkingCopyChange=onWorkingCopyChange;
  useLayoutEffect(() => { workspace.bind(projectId, projectRevision); }, [workspace, projectId, projectRevision]);
  useLayoutEffect(() => { workspace.recovery.setReady(runtimeReady); }, [workspace, runtimeReady]);
  useEffect(() => () => workspace.recovery.dispose(), [workspace]);
  useEffect(() => { const timer = window.setInterval(() => void workspace.development.poll(), 400); return () => { clearInterval(timer); workspace.development.dispose(); }; }, [workspace]);
  useEffect(() => {
    void workspace.startWatching();
    const timer = window.setInterval(() => { void workspace.pollWatching(); }, 600);
    const focus = () => { void workspace.refreshFiles(); if (!workspace.recovery.error) void workspace.recovery.flush(); };
    window.addEventListener("focus", focus);
    return () => { clearInterval(timer); window.removeEventListener("focus", focus); workspace.stopWatching(); };
  }, [workspace, projectId, projectRevision, workspace.scopeKey]);
  useEffect(() => {
    const preventLoss = (event: BeforeUnloadEvent) => { if (workspace.dirty) { event.preventDefault(); event.returnValue = ""; } };
    window.addEventListener("beforeunload", preventLoss);
    return () => { window.removeEventListener("beforeunload", preventLoss); };
  }, [workspace]);
  return workspace;
}
