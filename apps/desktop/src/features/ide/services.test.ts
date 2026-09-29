import {describe,expect,it,vi} from 'vitest';
import type {IdeApi} from './api';
import type {DevelopmentSession} from './services';
import {IdeWorkspace} from './workspace';
const binding=(projectId:string)=>({projectId,workingCopyId:'original',rootGeneration:'generation'});
const session=(projectId:string,mode:'language'|'tools'):DevelopmentSession=>({sessionId:`${projectId}-${mode}`,binding:binding(projectId),mode,phase:'running',error:null});
function deferred<T>(){let resolve!:(value:T)=>void;const promise=new Promise<T>(yes=>resolve=yes);return{promise,resolve};}
function fixture(){const api={available:true,serviceStart:vi.fn(async request=>session(request.expectedProjectId,request.mode)),serviceRequest:vi.fn(async()=>[]),serviceStop:vi.fn(async request=>({...session(request.binding.projectId,'tools'),phase:'exited'}))} as unknown as IdeApi;const workspace=new IdeWorkspace(api);workspace.bind('one',1);return {api,workspace,development:workspace.development};}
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
