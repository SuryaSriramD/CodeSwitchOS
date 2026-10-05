import { useSyncExternalStore } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import type { IdeApi } from './api';
import { DevelopmentPanel } from './DevelopmentPanel';
import { IdeWorkspace } from './workspace';
import { taskHistory } from './process-evidence.fixtures';

afterEach(cleanup);
function Panel({workspace}:{workspace:IdeWorkspace}){
 useSyncExternalStore(workspace.subscribe,workspace.snapshot,workspace.snapshot);
 return <DevelopmentPanel workspace={workspace} onClose={()=>{}}/>;
}
it('highlights the selected stack frame and evaluates it through the owned console',async()=>{
 const api={available:true,serviceStart:vi.fn(async()=>({sessionId:'tools',binding:{projectId:'one',workingCopyId:'original',rootGeneration:'one'},mode:'tools',phase:'running',error:null})),serviceRequest:vi.fn(async(request:{payload:unknown})=>{
  const payload=request.payload as {method:string;command?:string;arguments?:Record<string,unknown>};
  if(payload.method==='debugStart')return {sessionId:'target'};
  if(payload.method==='events')return {sequence:1,reset:false,events:[{sequence:1,kind:'debug',event:'stopped',sessionId:'target',body:{threadId:1}}]};
  if(payload.command==='stackTrace')return {stackFrames:[{id:11,name:'inner',line:8},{id:22,name:'outer',line:3}]};
  if(payload.command==='scopes')return {scopes:[]};
  if(payload.command==='evaluate')return {result:`frame ${payload.arguments?.frameId}`};
  return {};
 })} as unknown as IdeApi;
 const workspace=new IdeWorkspace(api);workspace.bind('one',1);
 vi.spyOn(workspace.development,'refresh').mockResolvedValue();
 await workspace.development.startDebug('main.js');await workspace.development.poll();
 render(<Panel workspace={workspace}/>);fireEvent.click(screen.getByRole('button',{name:'Debug'}));
 expect(screen.getByRole('button',{name:'inner :8'})).toHaveAttribute('aria-pressed','true');
 fireEvent.click(screen.getByRole('button',{name:'outer :3'}));
 await waitFor(()=>expect(screen.getByRole('button',{name:'outer :3'})).toHaveAttribute('aria-pressed','true'));
 fireEvent.change(screen.getByRole('textbox',{name:'Debug console'}),{target:{value:'answer'}});
 fireEvent.click(screen.getByRole('button',{name:'Evaluate'}));
 await screen.findByText('frame 22');
 expect(api.serviceRequest).toHaveBeenCalledWith(expect.objectContaining({payload:expect.objectContaining({command:'evaluate',arguments:{threadId:1,expression:'answer',frameId:22,context:'repl'}})}));
 await act(async()=>workspace.bind('two',2));expect(screen.queryByText('frame 22')).not.toBeInTheDocument();
});

it('shows structured task status and bounded retention without deriving success from output',()=>{
 const workspace=new IdeWorkspace({available:true} as IdeApi);workspace.bind('one',1);
 vi.spyOn(workspace.development,'refresh').mockResolvedValue();
 workspace.development.output='all checks passed';
 workspace.development.taskObservations=[{taskRunId:'run-one',taskId:'package:test',taskVersion:'reviewed-hash',label:'test',command:'npm',args:['run','test'],cwd:'/copy',phase:'exited',startedAtMs:1000,endedAtMs:2500,durationMs:1500,exitCode:7,signal:null,commandCoverage:'structuredTask',outputCoverage:'partial',serviceSessionId:'tools',binding:{projectId:'one',workingCopyId:'original',rootGeneration:'one'}}];
 render(<Panel workspace={workspace}/>);fireEvent.click(screen.getByRole('button',{name:'Output'}));
 expect(screen.getByText('Observed tasks in this app session (1)')).toBeInTheDocument();
 expect(screen.getByText('exited · Exit code: 7 · 1.50 s')).toBeInTheDocument();
 expect(screen.getByText(/Up to 100 recent task runs/)).toHaveTextContent('Output is partial. Process exit status does not establish that a check passed.');
 expect(screen.getByText('Run run-one · Task version reviewed-hash')).toBeInTheDocument();
 expect(screen.getByText('"npm" "run" "test"')).toBeInTheDocument();
});


it('shows original task recovery after a lost reply and does not offer a replacement launch',async()=>{
 const binding={projectId:'one',workingCopyId:'original',rootGeneration:'root'};
 let workspace:IdeWorkspace;
 const api={available:true,serviceStart:vi.fn(async()=>({sessionId:'tools',binding,mode:'tools',phase:'running',error:null})),startTask:vi.fn(async()=>{throw Error('Reply lost after dispatch');}),terminalHistory:vi.fn(async()=>taskHistory(workspace.development.taskRequest!.input)),serviceRequest:vi.fn(),serviceStop:vi.fn()} as unknown as IdeApi;
 workspace=new IdeWorkspace(api);workspace.bind('one',1,binding);vi.spyOn(workspace.development,'refresh').mockResolvedValue();
 const task={id:'test',label:'test',command:'npm',args:[],preview:'npm test',version:'reviewed'};workspace.development.tasks=[task];
 render(<Panel workspace={workspace}/>);fireEvent.click(screen.getByRole('button',{name:'Tasks'}));fireEvent.click(screen.getByRole('button',{name:'Run'}));
 await screen.findByText('Task request: Reply unconfirmed');expect(screen.getByRole('button',{name:'Recover original task request'})).toBeEnabled();
 fireEvent.click(screen.getByRole('button',{name:'Tasks'}));expect(screen.getByRole('button',{name:'Run'})).toBeDisabled();
 const request=vi.mocked(api.startTask!).mock.calls[0][0];fireEvent.click(screen.getByRole('button',{name:'Recover original task request'}));
 await waitFor(()=>expect(api.startTask).toHaveBeenCalledTimes(2));expect(vi.mocked(api.startTask!).mock.calls[1][0]).toEqual(request);
});
