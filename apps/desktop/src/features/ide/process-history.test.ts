import { describe, expect, it, vi } from 'vitest';
import type { NativeProcessHistory, NativeProcessPage, TaskStartInput } from '@codeswitchos/shared';
import type { IdeApi } from './api';
import { ProcessHistory, validateProcessHistory, validateProcessPage } from './process-history';
import { taskHistory } from './process-evidence.fixtures';
const binding={projectId:'one',workingCopyId:'original',rootGeneration:'root'};
const input:TaskStartInput={requestId:'request-one',sessionId:'tools-one',binding,expectedProjectId:'one',expectedProjectRevision:3,taskId:'test',version:'reviewed'};
const history=()=>taskHistory(input,'npm',['test']);
function batch(record:NativeProcessHistory,sequence:number){return{format:1,receipt:{...record.receipt,projectSequence:sequence},intent:record.intent,observation:null};}
function page(record:NativeProcessHistory,sequence=1,through=sequence):NativeProcessPage{return{batches:[batch(record,sequence)],nextRevision:sequence,throughRevision:through,hasMore:sequence<through,executionAvailable:false};}
function deferred<T>(){let resolve!:(value:T)=>void,reject!:(error:Error)=>void;const promise=new Promise<T>((yes,no)=>{resolve=yes;reject=no;});return{resolve,reject,promise};}
describe('read-only process history',()=>{
 it('pins pagination and filters exact copy identities within the active read session',async()=>{
  const first=history(),peer=history();peer.intent.processRunId='peer-run';peer.receipt.processRunId='peer-run';peer.intent.descriptor.binding={...binding,workingCopyId:'peer',rootGeneration:'peer-root'};
  const api={terminalEvidencePage:vi.fn().mockResolvedValueOnce(page(first,1,2)).mockResolvedValueOnce(page(peer,2,2)),terminalHistory:vi.fn(async request=>request.processRunId==='peer-run'?peer:first)} as unknown as IdeApi;
  const owner=new ProcessHistory(api,()=>{});owner.bind('one',binding);await owner.loadMore();
  expect(owner.view.entries).toEqual([first]);await owner.loadMore();
  expect(api.terminalEvidencePage).toHaveBeenLastCalledWith({projectId:'one',afterRevision:1,throughRevision:2,limit:16});expect(owner.view.entries).toEqual([first]);expect(owner.view.hasMore).toBe(false);
 });
 it('discards a late page after switching and requires fresh access when returning',async()=>{
  const pending=deferred<NativeProcessPage>(),record=history();
  const api={terminalEvidencePage:vi.fn(()=>pending.promise),terminalHistory:vi.fn(async()=>record),startTerminal:vi.fn(),startTask:vi.fn()} as unknown as IdeApi;
  const owner=new ProcessHistory(api,()=>{});owner.bind('one',binding);const read=owner.loadMore();owner.bind('two',null);pending.resolve(page(record));await read;
  expect(owner.view.entries).toEqual([]);owner.bind('one',binding);expect(owner.view.entries).toEqual([]);expect(owner.view.loading).toBe(false);
  expect(api.terminalHistory).not.toHaveBeenCalled();expect(api.startTerminal).not.toHaveBeenCalled();expect(api.startTask).not.toHaveBeenCalled();
 });
 for(const failure of ['page','exact'] as const)it(`clears previously displayed content when the ${failure} access check fails`,async()=>{
  const record=history();
  const api={terminalEvidencePage:vi.fn(async()=>page(record,1,2)),terminalHistory:vi.fn(async()=>record)} as unknown as IdeApi;
  const owner=new ProcessHistory(api,()=>{});owner.bind('one',binding);await owner.loadMore();expect(owner.view.entries).toEqual([record]);
  if(failure==='page')vi.mocked(api.terminalEvidencePage!).mockRejectedValueOnce(Error('Project access revoked'));
  else{vi.mocked(api.terminalEvidencePage!).mockResolvedValueOnce(page(record,2,2));vi.mocked(api.terminalHistory!).mockRejectedValueOnce(Error('Process content deleted'));}
  await owner.loadMore();
  expect(owner.view.entries).toEqual([]);expect(owner.view.loaded).toBe(false);expect(owner.view.loading).toBe(false);
  expect(owner.view.next).toBeNull();expect(owner.view.through).toBeNull();expect(owner.view.error).toMatch(/revoked|deleted/);
 });
 for(const stage of ['page','exact'] as const)it(`refresh supersedes a pending ${stage} read without waiting for its reply`,async()=>{
  const stale=history(),fresh=history(),pendingPage=deferred<NativeProcessPage>(),pendingExact=deferred<NativeProcessHistory>();
  fresh.intent.descriptor.program='fresh';
  const api={terminalEvidencePage:vi.fn(async()=>page(fresh)),terminalHistory:vi.fn(async()=>fresh)} as unknown as IdeApi;
  if(stage==='page')vi.mocked(api.terminalEvidencePage!).mockReturnValueOnce(pendingPage.promise);
  else vi.mocked(api.terminalHistory!).mockReturnValueOnce(pendingExact.promise);
  const owner=new ProcessHistory(api,()=>{});owner.bind('one',binding);const original=owner.loadMore();await Promise.resolve();
  expect(owner.view.loading).toBe(true);await owner.loadMore(true);
  expect(owner.view.entries).toEqual([fresh]);expect(owner.view.loading).toBe(false);
  if(stage==='page')pendingPage.resolve(page(stale));else pendingExact.resolve(stale);await original;
  expect(owner.view.entries).toEqual([fresh]);expect(owner.view.error).toBeNull();
 });
 it('hides prior details immediately on refresh and ignores an older finally while the new read is pending',async()=>{
  const record=history(),old=deferred<NativeProcessPage>(),current=deferred<NativeProcessPage>();
  const api={terminalEvidencePage:vi.fn().mockResolvedValueOnce(page(record)).mockReturnValueOnce(old.promise).mockReturnValueOnce(current.promise),terminalHistory:vi.fn(async()=>record)} as unknown as IdeApi;
  const owner=new ProcessHistory(api,()=>{});owner.bind('one',binding);await owner.loadMore();expect(owner.view.entries).toEqual([record]);
  const first=owner.loadMore(true);expect(owner.view.entries).toEqual([]);const second=owner.loadMore(true);
  old.reject(Error('Superseded access failure'));await first;expect(owner.view.loading).toBe(true);expect(owner.view.error).toBeNull();
  current.resolve(page(record));await second;expect(owner.view.entries).toEqual([record]);expect(owner.view.loading).toBe(false);
 });
 it('rejects A → B → A exact-read resurrection and obtains new native access',async()=>{
  const stale=history(),fresh=history(),pending=deferred<NativeProcessHistory>();fresh.intent.descriptor.program='fresh';
  const api={terminalEvidencePage:vi.fn(async()=>page(fresh)),terminalHistory:vi.fn().mockReturnValueOnce(pending.promise).mockResolvedValue(fresh)} as unknown as IdeApi;
  const owner=new ProcessHistory(api,()=>{});owner.bind('one',binding);const original=owner.loadMore();await Promise.resolve();
  owner.bind('two',null);owner.bind('one',binding);expect(owner.view.entries).toEqual([]);expect(owner.view.loading).toBe(false);
  await owner.loadMore();pending.resolve(stale);await original;
  expect(owner.view.entries).toEqual([fresh]);expect(api.terminalEvidencePage).toHaveBeenCalledTimes(2);
  expect(api.terminalEvidencePage).toHaveBeenLastCalledWith({projectId:'one',afterRevision:null,throughRevision:null,limit:16});
 });
 it('does not advance or render a mismatched project/run response',async()=>{
  const record=history(),wrong=history();wrong.intent.descriptor.projectId='other';
  const api={terminalEvidencePage:vi.fn(async()=>page(record)),terminalHistory:vi.fn(async()=>wrong)} as unknown as IdeApi;
  const owner=new ProcessHistory(api,()=>{});owner.bind('one',binding);await owner.loadMore();
  expect(owner.view.entries).toEqual([]);expect(owner.view.next).toBeNull();expect(owner.view.error).toContain('another request');
 });
 it('rejects changed watermarks, unsafe counters, repeated batches and non-advancing pagination',()=>{
  const record=history();expect(()=>validateProcessPage(page(record,2,4),'one',1,3)).toThrow(/boundary/);
  expect(()=>validateProcessPage({...page(record),nextRevision:Number.MAX_SAFE_INTEGER+1},'one',null,null)).toThrow();
  expect(()=>validateProcessPage({...page(record),batches:[batch(record,1),batch(record,1)]},'one',null,null)).toThrow(/repeated/);
  expect(()=>validateProcessPage({...page(record,1,3),batches:[],nextRevision:0},'one',null,null)).toThrow(/advance/);
 });
 for(const field of ['request','copy','root','service','task','version','revision','run'] as const)it(`rejects mismatched ${field} before rendering exact-request evidence`,()=>{
  const record=history();
  if(field==='request')record.intent.descriptor.requestId='other';
  if(field==='copy')record.intent.descriptor.binding={...binding,workingCopyId:'peer'};
  if(field==='root')record.intent.descriptor.binding={...binding,rootGeneration:'replacement'};
  if(field==='service')record.intent.descriptor.nativeServiceSessionId='replacement-service';
  if(field==='task')record.intent.descriptor.definition!.taskId='another-task';
  if(field==='version')record.intent.descriptor.definition!.version='unreviewed';
  if(field==='revision')record.intent.descriptor.originalProjectRevision=4;
  if(field==='run')record.intent.processRunId='other-run';
  expect(()=>validateProcessHistory(record,{projectId:'one',processRunId:'run-one',requestId:input.requestId,binding,kind:'namedTask',serviceSessionId:input.sessionId,projectRevision:3,taskId:input.taskId,version:input.version})).toThrow();
 });
 it('refuses a claimed leader exit without a retained exit observation',()=>{
  const record=history();record.phase='leaderExited';record.observationPending=false;
  expect(()=>validateProcessHistory(record,{projectId:'one'})).toThrow(/native observations/);
 });
 it('retains monotonic duration when the wall clock moved backwards before exit',()=>{
  const record=taskHistory(input,'npm',['test'],'leaderExited');
  const data=record.observations[0].data;if(data.kind!=='leaderExited')throw Error('fixture needs exit');
  data.startedAtMs=2000;data.endedAtMs=1000;data.durationMs=500;
  expect(validateProcessHistory(record,{projectId:'one'})).toBe(record);
  data.durationMs=-1;expect(()=>validateProcessHistory(record,{projectId:'one'})).toThrow(/timing/);
 });
 it('accepts legacy lifecycle generation zero but requires unknown state for incomplete records from an older core',()=>{
  const record=history();expect(validateProcessHistory(record,{projectId:'one',processRunId:'run-one'})).toBe(record);
  record.liveCoreMatches=false;expect(()=>validateProcessHistory(record,{projectId:'one'})).toThrow(/recovery state/);
  record.phase='unknown';expect(validateProcessHistory(record,{projectId:'one'}).executionAvailable).toBe(false);
 });
});
