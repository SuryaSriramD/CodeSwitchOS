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
function deferred<T>(){let resolve!:(value:T)=>void;const promise=new Promise<T>(yes=>resolve=yes);return{resolve,promise};}
describe('read-only process history',()=>{
 it('pins pagination, filters exact copy identities and preserves progress across switching',async()=>{
  const first=history(),peer=history();peer.intent.processRunId='peer-run';peer.receipt.processRunId='peer-run';peer.intent.descriptor.binding={...binding,workingCopyId:'peer',rootGeneration:'peer-root'};
  const api={terminalEvidencePage:vi.fn().mockResolvedValueOnce(page(first,1,2)).mockResolvedValueOnce(page(peer,2,2)),terminalHistory:vi.fn(async request=>request.processRunId==='peer-run'?peer:first)} as unknown as IdeApi;
  const owner=new ProcessHistory(api,()=>{});owner.bind('one',binding);await owner.loadMore();
  expect(owner.view.entries).toEqual([first]);owner.bind('two',null);expect(owner.view.entries).toEqual([]);owner.bind('one',binding);await owner.loadMore();
  expect(api.terminalEvidencePage).toHaveBeenLastCalledWith({projectId:'one',afterRevision:1,throughRevision:2,limit:16});expect(owner.view.entries).toEqual([first]);expect(owner.view.hasMore).toBe(false);
 });
 it('retains a late page only in its original project and never invokes execution APIs',async()=>{
  const pending=deferred<NativeProcessPage>(),record=history();
  const api={terminalEvidencePage:vi.fn(()=>pending.promise),terminalHistory:vi.fn(async()=>record),startTerminal:vi.fn(),startTask:vi.fn()} as unknown as IdeApi;
  const owner=new ProcessHistory(api,()=>{});owner.bind('one',binding);const read=owner.loadMore();owner.bind('two',null);pending.resolve(page(record));await read;
  expect(owner.view.entries).toEqual([]);owner.bind('one',binding);expect(owner.view.entries).toEqual([record]);expect(api.startTerminal).not.toHaveBeenCalled();expect(api.startTask).not.toHaveBeenCalled();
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
 it('accepts legacy lifecycle generation zero but requires unknown state for incomplete records from an older core',()=>{
  const record=history();expect(validateProcessHistory(record,{projectId:'one',processRunId:'run-one'})).toBe(record);
  record.liveCoreMatches=false;expect(()=>validateProcessHistory(record,{projectId:'one'})).toThrow(/recovery state/);
  record.phase='unknown';expect(validateProcessHistory(record,{projectId:'one'}).executionAvailable).toBe(false);
 });
});
