import {describe,expect,it,vi} from 'vitest';
import type {IdeApi} from './api';
import type {DevelopmentSession} from './services';
import {IdeWorkspace} from './workspace';
import type {NativeProcessHistory, TaskStartResult} from '@codeswitchos/shared';
import {taskHistory,processReceipt} from './process-evidence.fixtures';
const binding=(projectId:string)=>({projectId,workingCopyId:'original',rootGeneration:'generation'});
const session=(projectId:string,mode:'language'|'tools'):DevelopmentSession=>({sessionId:`${projectId}-${mode}`,binding:binding(projectId),mode,phase:'running',error:null});
function deferred<T>(){let resolve!:(value:T)=>void;const promise=new Promise<T>(yes=>resolve=yes);return{promise,resolve};}
function fixture(){
 let workspace:IdeWorkspace;
 const histories=new Map<string,NativeProcessHistory>();
 const api={available:true,serviceStart:vi.fn(async request=>session(request.expectedProjectId,request.mode)),serviceRequest:vi.fn(async()=>[]),serviceStop:vi.fn(async request=>({...session(request.binding.projectId,'tools'),phase:'exited'})),
  startTask:vi.fn(async request=>{
   const task=workspace.development.taskRequest!.task,history=taskHistory(request,task.command,task.args);
   history.intent.processRunId=`run-${request.sessionId}`;history.receipt.processRunId=history.intent.processRunId;
   histories.set(history.intent.processRunId,history);
   return{taskRunId:history.intent.processRunId,receipt:history.receipt,persistence:'retained',duplicate:false,executionAvailable:false};
  }),terminalHistory:vi.fn(async request=>histories.get(request.processRunId)!),
 } as unknown as IdeApi;
 workspace=new IdeWorkspace(api);workspace.bind('one',1);return {api,workspace,development:workspace.development,histories};
}
describe('project development sessions',()=>{
 it('does not send the newly selected project buffers to a late previous language session',async()=>{const {api,workspace,development}=fixture(),start=deferred<DevelopmentSession>();vi.mocked(api.serviceStart!).mockReturnValueOnce(start.promise);const request=development.languageRequest({method:'diagnostics'});workspace.bind('two',2);start.resolve(session('one','language'));await expect(request).rejects.toThrow(/Project changed/);expect(api.serviceRequest).not.toHaveBeenCalled();expect(api.serviceStop).toHaveBeenCalledWith({sessionId:'one-language',binding:binding('one')});});
 it('keeps running tasks tied to their original project and retains displayed output on return',async()=>{const {api,workspace,development}=fixture();vi.mocked(api.serviceRequest!).mockImplementation(async request=>{const payload=request.payload as {method:string};return payload.method==='events'?{sequence:1,reset:false,events:[{sequence:1,kind:'output',text:'one output'}]}:{started:true};});await development.runTask({id:'package:test',label:'test',command:'npm',args:['run','test'],preview:'node test.js',version:'v1'});await development.poll();expect(development.output).toContain('one output');workspace.bind('two',2);expect(development.toolsActive).toBe(false);expect(development.output).toBe('');expect(api.serviceStop).not.toHaveBeenCalled();workspace.bind('one',3);expect(development.toolsActive).toBe(true);expect(development.output).toContain('one output');await development.stopTools();expect(api.serviceStop).toHaveBeenCalledWith({sessionId:'one-tools',binding:binding('one')});expect(development.toolsActive).toBe(false);});
 it('retains uncertain process ownership rather than reporting processes stopped',async()=>{const {api,development}=fixture();await development.runTask({id:'test',label:'test',command:'npm',args:[],preview:'npm test',version:'v1'});vi.mocked(api.serviceStop!).mockResolvedValue({...session('one','tools'),phase:'exited',error:'Process ownership is uncertain'});await development.stopTools();expect(development.toolsActive).toBe(true);expect(development.error).toMatch(/uncertain/);});
});

describe('working-copy development services',()=>{
 it('retains separate running tasks and output for two copies of the same project',async()=>{
  const {api,workspace,development}=fixture();const original=binding('one'),peer={...original,workingCopyId:'agent:peer',rootGeneration:'peer-root'};
  vi.mocked(api.serviceStart!).mockImplementation(async request=>({...session('one',request.mode),binding:request.workingCopy!,sessionId:`${request.workingCopy!.workingCopyId}-${request.mode}`}));
  vi.mocked(api.serviceRequest!).mockImplementation(async request=>(request.payload as {method:string}).method==='events'?{sequence:1,reset:false,events:[{sequence:1,kind:'output',text:request.sessionId}]}:{started:true});
  workspace.bind('one',1,original);const task={id:'test',label:'test',command:'node',args:[],preview:'node test',version:'v1'};
  await development.runTask(task);await development.poll();expect(development.output).toContain('original-tools');
  workspace.bind('one',1,peer);expect(development.toolsActive).toBe(false);expect(development.output).toBe('');await development.runTask(task);await development.poll();expect(development.output).toContain('agent:peer-tools');expect(development.output).not.toContain('original-tools');
  workspace.bind('one',1,original);expect(development.toolsActive).toBe(true);expect(development.output).toContain('original-tools');await development.stopTools();expect(api.serviceStop).toHaveBeenLastCalledWith({sessionId:'original-tools',binding:original});
  workspace.bind('one',1,peer);expect(development.toolsActive).toBe(true);expect(development.output).toContain('agent:peer-tools');
 });
 it('rejects a late language session from another copy of the same project',async()=>{
  const {api,workspace,development}=fixture(),start=deferred<DevelopmentSession>(),original=binding('one');workspace.bind('one',1,original);vi.mocked(api.serviceStart!).mockReturnValueOnce(start.promise);
  const pending=development.languageRequest({method:'definition',path:'src/main.rs',offset:1});workspace.bind('one',1,{...original,workingCopyId:'agent:peer',rootGeneration:'peer-root'});start.resolve(session('one','language'));
  await expect(pending).rejects.toThrow(/changed/);expect(api.serviceRequest).not.toHaveBeenCalled();
 });
 it('routes Rust requests and only Rust overlays to the Rust language host',async()=>{
  const {api,workspace,development}=fixture();api.readFile=vi.fn(async request=>({projectId:'one',path:request.path,content:'pub fn answer() -> i32 { 42 }',version:'v1'}));await workspace.openFile('src/lib.rs');await development.languageRequest({method:'hover',path:'src/lib.rs',offset:8});
  expect(api.serviceRequest).toHaveBeenNthCalledWith(1,expect.objectContaining({payload:{method:'sync',language:'rust',documents:[{path:'src/lib.rs',content:'pub fn answer() -> i32 { 42 }'}]}}));expect(api.serviceRequest).toHaveBeenNthCalledWith(2,expect.objectContaining({payload:{method:'hover',path:'src/lib.rs',offset:8,language:'rust'}}));
 });
});

const frames=[{id:11,name:'inner',line:8},{id:22,name:'outer',line:3}];
const debugPayload=(request:{payload:unknown})=>request.payload as {method:string;command?:string;afterSequence?:number;sessionId?:string;arguments?:Record<string,unknown>};
async function debugFixture(){
 const value=fixture();
 vi.mocked(value.api.serviceRequest!).mockImplementation(async request=>{
  const payload=debugPayload(request);
  if(payload.method==='debugStart')return {sessionId:'launch-target'};
  if(payload.method==='events')return {sequence:1,reset:false,events:payload.afterSequence?[]:[{sequence:1,kind:'debug',event:'stopped',sessionId:'paused-target',body:{threadId:7}}]};
  if(payload.command==='stackTrace')return {stackFrames:frames};
  if(payload.command==='scopes')return {scopes:[{variablesReference:100+Number(payload.arguments?.frameId)}]};
  if(payload.command==='variables')return {variables:[{name:'current',value:'safe',variablesReference:0}]};
  if(payload.command==='evaluate')return {result:'42'};
  return {};
 });
 await value.development.startDebug('main.js');return value;
}

describe('debug request ownership',()=>{
 for(const command of ['stackTrace','scopes','variables','evaluate'])for(const returnToOriginal of [false,true]){
  it(`fences delayed ${command} after A → B${returnToOriginal?' → A':''}`,async()=>{
   const {api,workspace,development}=await debugFixture();
   if(command==='evaluate')await development.poll();
   const pending=deferred<Record<string,unknown>>(),original=vi.mocked(api.serviceRequest!).getMockImplementation()!;
   vi.mocked(api.serviceRequest!).mockImplementation(request=>debugPayload(request).command===command?pending.promise:original(request));
   const operation=command==='evaluate'?development.evaluate('answer'):development.poll();
   await vi.waitFor(()=>expect(api.serviceRequest).toHaveBeenCalledWith(expect.objectContaining({sessionId:'one-tools',binding:binding('one'),payload:expect.objectContaining({command,sessionId:'paused-target'})})));
   const count=vi.mocked(api.serviceRequest!).mock.calls.length;
   workspace.bind('two',2);
   if(returnToOriginal)workspace.bind('one',3);
   pending.resolve({stackFrames:[{id:999,name:'stale',line:1}],scopes:[{variablesReference:999}],variables:[{name:'stale',value:'wrong',variablesReference:0}],result:'stale evaluation'});
   await operation;
   expect(api.serviceRequest).toHaveBeenCalledTimes(count);
   expect(development.frames.some(frame=>frame.id===999)).toBe(false);
   expect(development.variables.some(variable=>variable.name==='stale')).toBe(false);
   expect(development.evaluation).not.toBe('stale evaluation');
   expect(development.evaluating).toBe(false);expect(development.error).toBeNull();
  });
 }
 it('fences a same-project copy switch and refreshes a paused stack after returning',async()=>{
  const {api,workspace,development}=await debugFixture(),pending=deferred<Record<string,unknown>>();
  const original=vi.mocked(api.serviceRequest!).getMockImplementation()!;
  vi.mocked(api.serviceRequest!).mockImplementationOnce(request=>original(request)).mockImplementationOnce(()=>pending.promise);
  const operation=development.poll();await vi.waitFor(()=>expect(api.serviceRequest).toHaveBeenCalledWith(expect.objectContaining({payload:expect.objectContaining({command:'stackTrace'})})));
  workspace.bind('one',1,{...binding('one'),workingCopyId:'agent:peer',rootGeneration:'peer-root'});
  pending.resolve({stackFrames:[{id:999,name:'stale',line:1}]});await operation;
  expect(development.frames).toEqual([]);expect(development.debugSessionId).toBeNull();
  workspace.bind('one',2,null);await development.poll();
  expect(development.frames).toEqual(frames);expect(development.variables[0].name).toBe('current');
 });
 it('invalidates a pending variables reply as soon as Stop is requested',async()=>{
  const {api,development}=await debugFixture();await development.poll();
  const pending=deferred<Record<string,unknown>>(),stopping=deferred<DevelopmentSession>(),original=vi.mocked(api.serviceRequest!).getMockImplementation()!;
  vi.mocked(api.serviceRequest!).mockImplementation(request=>debugPayload(request).command==='variables'?pending.promise:original(request));
  const inspection=development.inspectFrame(frames[1]);await vi.waitFor(()=>expect(api.serviceRequest).toHaveBeenLastCalledWith(expect.objectContaining({payload:expect.objectContaining({command:'variables'})})));
  vi.mocked(api.serviceStop!).mockReturnValueOnce(stopping.promise);const stop=development.stopTools();
  pending.resolve({variables:[{name:'stale',value:'wrong',variablesReference:0}]});await inspection;
  expect(development.debugPhase).toBe('stopping');expect(development.variables).toEqual([]);
  stopping.resolve({...session('one','tools'),phase:'exited'});await stop;
  expect(development.debugPhase).toBe('stopped');expect(development.debugSessionId).toBeNull();
 });
 it('does not pass a superseded frame scope handle into a variables request',async()=>{
  const {api,development}=await debugFixture();await development.poll();
  const pending=deferred<Record<string,unknown>>(),original=vi.mocked(api.serviceRequest!).getMockImplementation()!;
  vi.mocked(api.serviceRequest!).mockImplementation(request=>debugPayload(request).command==='scopes'&&debugPayload(request).arguments?.frameId===11?pending.promise:original(request));
  const first=development.inspectFrame(frames[0]);await development.inspectFrame(frames[1]);
  pending.resolve({scopes:[{variablesReference:999}]});await first;
  expect(development.selectedFrameId).toBe(22);
  expect(api.serviceRequest).not.toHaveBeenCalledWith(expect.objectContaining({payload:expect.objectContaining({command:'variables',arguments:expect.objectContaining({variablesReference:999})})}));
 });
 it('evaluates the selected frame and discards a result when the frame changes',async()=>{
  const {api,development}=await debugFixture();await development.poll();await development.inspectFrame(frames[1]);
  const pending=deferred<Record<string,unknown>>(),original=vi.mocked(api.serviceRequest!).getMockImplementation()!;
  vi.mocked(api.serviceRequest!).mockImplementation(request=>debugPayload(request).command==='evaluate'?pending.promise:original(request));
  const evaluation=development.evaluate('answer');
  expect(api.serviceRequest).toHaveBeenLastCalledWith({sessionId:'one-tools',binding:binding('one'),payload:{method:'debugCommand',sessionId:'paused-target',command:'evaluate',arguments:{threadId:7,expression:'answer',frameId:22,context:'repl'}}});
  await development.inspectFrame(frames[0]);pending.resolve({result:'stale'});await evaluation;
  expect(development.selectedFrameId).toBe(11);expect(development.evaluation).toBe('');expect(development.evaluating).toBe(false);
 });
 it('invalidates pending evaluation on Continue and on target replacement',async()=>{
  const {api,development}=await debugFixture();await development.poll();
  const pending=deferred<Record<string,unknown>>(),original=vi.mocked(api.serviceRequest!).getMockImplementation()!;
  vi.mocked(api.serviceRequest!).mockImplementation(request=>debugPayload(request).command==='evaluate'?pending.promise:original(request));
  const evaluation=development.evaluate('answer');await development.debugCommand('continue');
  expect(development.frames).toEqual([]);expect(development.selectedFrameId).toBeNull();
  vi.mocked(api.serviceRequest!).mockImplementation(request=>debugPayload(request).method==='events'?Promise.resolve({sequence:2,reset:false,events:[{sequence:2,kind:'debug',event:'stopped',sessionId:'replacement',body:{threadId:8}}]}):original(request));
  await development.poll();pending.resolve({result:'old target'});await evaluation;
  expect(development.debugSessionId).toBe('replacement');expect(development.evaluation).toBe('');
  expect(api.serviceRequest).toHaveBeenCalledWith(expect.objectContaining({payload:{method:'debugCommand',sessionId:'replacement',command:'stackTrace',arguments:{threadId:8}}}));
 });
 it('rejects stale poll batches after A → B → A without consuming their cursor',async()=>{
  const {api,workspace,development}=await debugFixture(),pending=deferred<Record<string,unknown>>();
  vi.mocked(api.serviceRequest!).mockReturnValueOnce(pending.promise);
  const operation=development.poll();workspace.bind('two',2);workspace.bind('one',3);
  pending.resolve({sequence:99,reset:false,events:[{sequence:99,kind:'output',text:'stale poll'}]});await operation;
  expect(development.output).not.toContain('stale poll');await development.poll();
  expect(api.serviceRequest).toHaveBeenCalledWith(expect.objectContaining({payload:{method:'events',afterSequence:0}}));
  expect(development.frames).toEqual(frames);
 });
 it('retains a stopped inactive target with its original view',async()=>{
  const {api,workspace,development}=await debugFixture();await development.poll();
  const pending=deferred<DevelopmentSession>();vi.mocked(api.serviceStop!).mockReturnValueOnce(pending.promise);
  const operation=development.stopTools();workspace.bind('two',2);
  pending.resolve({...session('one','tools'),phase:'exited'});await operation;
  expect(development.debugPhase).toBe('idle');workspace.bind('one',3);
  expect(development.debugPhase).toBe('stopped');expect(development.toolsActive).toBe(false);
 });
});

it('rejects a stale frame button after a target reuses the same numeric frame ID',async()=>{
 const {api,development}=await debugFixture();await development.poll();const stale=development.frames[0];
 const original=vi.mocked(api.serviceRequest!).getMockImplementation()!;
 vi.mocked(api.serviceRequest!).mockImplementation(request=>{
  const payload=debugPayload(request);
  if(payload.method==='events')return Promise.resolve({sequence:2,reset:false,events:[{sequence:2,kind:'debug',event:'stopped',sessionId:'new-target',body:{threadId:9}}]});
  if(payload.command==='stackTrace')return Promise.resolve({stackFrames:frames.map(frame=>({...frame}))});
  return original(request);
 });
 await development.poll();const calls=vi.mocked(api.serviceRequest!).mock.calls.length;
 await development.inspectFrame(stale);expect(api.serviceRequest).toHaveBeenCalledTimes(calls);
 expect(development.debugSessionId).toBe('new-target');
});

it('retains exact structured task observations with their original service and copy',async()=>{
 const {api,workspace,development}=fixture();
 const observation={taskRunId:'run-one-tools',taskId:'package:test',taskVersion:'reviewed-hash',label:'test',command:'npm',args:['run','test'],cwd:'/one',phase:'exited',startedAtMs:1000,endedAtMs:2000,durationMs:1000,exitCode:7,signal:null,commandCoverage:'structuredTask',outputCoverage:'partial'};
 vi.mocked(api.serviceRequest!).mockImplementation(async request=>debugPayload(request).method==='events'?{sequence:2,reset:false,events:[{sequence:1,kind:'output',text:'all checks passed'},{sequence:2,kind:'task',phase:'exited',exitCode:7,observation}]}:{started:true});
 await development.runTask({id:'package:test',label:'test',command:'npm',args:['run','test'],preview:'node test.js',version:'reviewed-hash'});
 const input=vi.mocked(api.startTask!).mock.calls[0][0],retained=taskHistory(input,'npm',['run','test'],'leaderExited');retained.intent.processRunId='run-one-tools';retained.receipt.processRunId='run-one-tools';vi.mocked(api.terminalHistory!).mockResolvedValue(retained);await development.poll();
 expect(development.taskObservations).toEqual([{...observation,serviceSessionId:'one-tools',binding:binding('one')}]);
 workspace.bind('two',2);expect(development.taskObservations).toEqual([]);
 workspace.bind('one',3);expect(development.taskObservations[0].exitCode).toBe(7);expect(development.taskObservations[0].taskRunId).toBe('run-one-tools');
});


const reviewedTask={id:'test',label:'test',command:'npm',args:['test'],preview:'npm test',version:'reviewed-v1'};
describe('native task request retention',()=>{
 it('does not infer running from an acknowledgment or use generic taskStart',async()=>{
  const {api,development}=fixture();await development.runTask(reviewedTask);
  expect(development.taskPhase).toBe('awaitingObservation');expect(development.taskBlocked).toBe(true);
  expect(api.startTask).toHaveBeenCalledWith(expect.objectContaining({requestId:expect.any(String),sessionId:'one-tools',binding:binding('one'),expectedProjectId:'one',expectedProjectRevision:1,taskId:'test',version:'reviewed-v1'}));
  expect(api.serviceRequest).not.toHaveBeenCalledWith(expect.objectContaining({payload:expect.objectContaining({method:'taskStart'})}));
 });
 it('preserves request, service, revision and reviewed task after a lost reply and copy switches',async()=>{
  const {api,workspace,development}=fixture();workspace.bind('one',1,binding('one'));
  vi.mocked(api.startTask!).mockRejectedValueOnce(Error('Reply lost after dispatch'));
  const task={...reviewedTask,args:[...reviewedTask.args]};await development.runTask(task);
  const original=vi.mocked(api.startTask!).mock.calls[0][0];expect(development.taskPhase).toBe('unconfirmed');
  task.version='changed';task.args.push('--changed');await development.runTask(task);expect(api.startTask).toHaveBeenCalledOnce();
  workspace.bind('one',2,{...binding('one'),workingCopyId:'peer',rootGeneration:'peer'});expect(development.taskRequest).toBeNull();
  workspace.bind('one',8,binding('one'));await development.recoverTaskRequest();
  expect(vi.mocked(api.startTask!).mock.calls[1][0]).toEqual(original);
  expect(development.taskRequest?.task).toEqual(reviewedTask);expect(development.taskPhase).toBe('awaitingObservation');
 });
 it('retains a late acknowledgment in its original view without contaminating another project',async()=>{
  const {api,workspace,development}=fixture(),reply=deferred<TaskStartResult>();vi.mocked(api.startTask!).mockReturnValueOnce(reply.promise);
  const pending=development.runTask(reviewedTask);await vi.waitFor(()=>expect(api.startTask).toHaveBeenCalledOnce());
  const input=vi.mocked(api.startTask!).mock.calls[0][0],history=taskHistory(input,'npm',['test']);vi.mocked(api.terminalHistory!).mockResolvedValue(history);
  workspace.bind('two',2);reply.resolve({taskRunId:'run-one',receipt:history.receipt,persistence:'retained',duplicate:false,executionAvailable:false});await pending;
  expect(development.taskRequest).toBeNull();expect(development.taskPhase).toBe('idle');expect(development.error).toBeNull();
  workspace.bind('one',3);expect(development.taskRequest?.input).toEqual(input);expect(development.taskPhase).toBe('awaitingObservation');
 });
 it('stops the original tools service while its launch reply is pending and retains unknown outcome',async()=>{
  const {api,development}=fixture(),reply=deferred<TaskStartResult>();vi.mocked(api.startTask!).mockReturnValueOnce(reply.promise);
  const pending=development.runTask(reviewedTask);await vi.waitFor(()=>expect(api.startTask).toHaveBeenCalledOnce());
  const input=vi.mocked(api.startTask!).mock.calls[0][0],history=taskHistory(input,'npm',['test']);vi.mocked(api.terminalHistory!).mockResolvedValue(history);
  await development.stopTools();expect(api.serviceStop).toHaveBeenCalledWith({sessionId:input.sessionId,binding:input.binding});
  reply.resolve({taskRunId:'run-one',receipt:history.receipt,persistence:'retained',duplicate:false,executionAvailable:false});await pending;
  expect(development.taskPhase).toBe('unknown');expect(development.taskBlocked).toBe(true);expect(development.toolsActive).toBe(false);
 });
 it('rejects history from another service even when the project and run match',async()=>{
  const {api,development}=fixture();vi.mocked(api.terminalHistory!).mockImplementation(async()=>{
   const history=taskHistory(vi.mocked(api.startTask!).mock.calls[0][0],'npm',['test'],'spawnObserved');history.intent.processRunId='run-one-tools';history.receipt.processRunId='run-one-tools';history.intent.descriptor.nativeServiceSessionId='other-service';return history;
  });await development.runTask(reviewedTask);
  expect(development.error).toContain('another request, service, or working copy');expect(development.taskPhase).toBe('unconfirmed');expect(development.taskBlocked).toBe(true);
 });
 it('keeps pending delivery blocked after a retained exit until original acknowledgment is recovered',async()=>{
  const {api,development}=fixture();let pending=true;
  vi.mocked(api.startTask!).mockImplementation(async input=>({taskRunId:'run-one',receipt:processReceipt(input.expectedProjectId),persistence:pending?'pending':'retained',duplicate:!pending,executionAvailable:false}));
  vi.mocked(api.terminalHistory!).mockImplementation(async()=>taskHistory(vi.mocked(api.startTask!).mock.calls[0][0],'npm',['test'],'leaderExited'));
  await development.runTask(reviewedTask);expect(development.taskPhase).toBe('exited');expect(development.taskBlocked).toBe(true);
  pending=false;await development.recoverTaskRequest();expect(development.taskBlocked).toBe(false);
  expect(vi.mocked(api.startTask!).mock.calls[1][0]).toEqual(vi.mocked(api.startTask!).mock.calls[0][0]);
 });
 it('fails explicitly when native task APIs are unavailable without falling back',async()=>{
  const {api,development}=fixture();api.startTask=undefined;await development.runTask(reviewedTask);
  expect(development.error).toContain('unavailable');expect(api.serviceRequest).not.toHaveBeenCalled();expect(api.serviceStart).not.toHaveBeenCalled();
 });
});

it('waits for retained native metadata without consuming or duplicating the original event batch',async()=>{
 const {api,development,histories}=fixture();await development.runTask(reviewedTask);
 const observation={taskRunId:'run-one-tools',taskId:'test',taskVersion:'reviewed-v1',label:'test',command:'npm',args:['test'],cwd:'/one',phase:'running',startedAtMs:1000,endedAtMs:null,durationMs:null,exitCode:null,signal:null,commandCoverage:'structuredTask',outputCoverage:'partial'};
 vi.mocked(api.serviceRequest!).mockResolvedValue({sequence:2,reset:false,events:[{sequence:1,kind:'output',text:'once-only-output'},{sequence:2,kind:'task',phase:'running',observation}]});
 await development.poll();expect(development.error).toContain('not retained yet');expect(development.output).not.toContain('once-only-output');expect(development.taskObservations).toEqual([]);
 const retained=taskHistory(vi.mocked(api.startTask!).mock.calls[0][0],'npm',['test'],'spawnObserved');retained.intent.processRunId='run-one-tools';retained.receipt.processRunId='run-one-tools';histories.set('run-one-tools',retained);
 await development.poll();expect(api.serviceRequest).toHaveBeenLastCalledWith(expect.objectContaining({payload:{method:'events',afterSequence:0}}));
 expect(development.taskPhase).toBe('running');expect(development.taskObservations).toHaveLength(1);expect(development.output.match(/once-only-output/g)).toHaveLength(1);expect(development.error).toBeNull();
});

it('attributes an earlier task exit without replacing the newer task request or stopping its service',async()=>{
 const {api,development}=fixture(),records=new Map<string,NativeProcessHistory>();
 vi.mocked(api.startTask!).mockImplementation(async input=>{
  const task=development.taskRequest!.task,first=input.taskId==='test';
  const retained=taskHistory(input,task.command,task.args,first?'leaderExited':'launchIssued'),runId=first?'run-first':'run-second';
  retained.intent.processRunId=runId;retained.receipt.processRunId=runId;records.set(runId,retained);
  return{taskRunId:runId,receipt:retained.receipt,persistence:'retained',duplicate:false,executionAvailable:false};
 });
 vi.mocked(api.terminalHistory!).mockImplementation(async input=>records.get(input.processRunId)!);
 await development.runTask(reviewedTask);expect(development.taskBlocked).toBe(false);
 await development.runTask({...reviewedTask,id:'next',version:'next-version'});const second=development.taskRequest;
 vi.mocked(api.serviceRequest!).mockResolvedValue({sequence:1,reset:false,events:[{sequence:1,kind:'task',phase:'exited',observation:{taskRunId:'run-first',taskId:'test',taskVersion:'reviewed-v1',label:'test',command:'npm',args:['test'],cwd:'/one',phase:'exited',startedAtMs:1000,endedAtMs:2000,durationMs:1000,exitCode:7,signal:null,commandCoverage:'structuredTask',outputCoverage:'partial'}}]});
 await development.poll();expect(development.taskRequest).toBe(second);expect(development.taskPhase).toBe('awaitingObservation');expect(development.taskObservations[0].taskRunId).toBe('run-first');expect(api.serviceStop).not.toHaveBeenCalled();
});
