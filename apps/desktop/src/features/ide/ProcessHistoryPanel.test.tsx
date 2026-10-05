import { useSyncExternalStore } from 'react';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import type { IdeApi } from './api';
import { IdeWorkspace } from './workspace';
import { ProcessHistoryPanel } from './ProcessHistoryPanel';
import { taskHistory } from './process-evidence.fixtures';
afterEach(cleanup);
it('shows retained outcome coverage and loads history without launching or granting authority',async()=>{
 const binding={projectId:'one',workingCopyId:'original',rootGeneration:'root'};
 const record=taskHistory({requestId:'original-request',sessionId:'tools',binding,expectedProjectId:'one',expectedProjectRevision:1,taskId:'test',version:'reviewed'},'npm',['test'],'leaderExited');
 const api={available:true,terminalHistory:vi.fn(async()=>record),terminalEvidencePage:vi.fn(async()=>({batches:[{format:1,receipt:{...record.receipt,projectSequence:1},intent:record.intent,observation:null}],nextRevision:1,throughRevision:1,hasMore:false,executionAvailable:false})),startTask:vi.fn(),startTerminal:vi.fn()} as unknown as IdeApi;
 const workspace=new IdeWorkspace(api);workspace.bind('one',1,binding);
 function Panel(){useSyncExternalStore(workspace.subscribe,workspace.snapshot,workspace.snapshot);return <ProcessHistoryPanel history={workspace.processHistory}/>;}
 render(<Panel/>);fireEvent.click(screen.getByText('Retained process history'));fireEvent.click(screen.getByRole('button',{name:'Refresh process history'}));
 await screen.findByText('Named task · Leader exited');expect(screen.getByText(/Leader exit: 7/)).toHaveTextContent('Duration: 1.00 s');
 expect(screen.getByText(/Read-only records/)).toHaveTextContent('A leader exit does not prove descendant cleanup');
 expect(screen.getByText(/Request original-request/)).toHaveTextContent('Run run-one');
 expect(api.startTask).not.toHaveBeenCalled();expect(api.startTerminal).not.toHaveBeenCalled();
});
it('keeps refresh available during a pending read and describes historical spawn evidence without claiming a live process',async()=>{
 const binding={projectId:'one',workingCopyId:'original',rootGeneration:'root'};
 const record=taskHistory({requestId:'original-request',sessionId:'tools',binding,expectedProjectId:'one',expectedProjectRevision:1,taskId:'test',version:'reviewed'},'npm',['test'],'spawnObserved');
 const page={batches:[{format:1,receipt:{...record.receipt,projectSequence:1},intent:record.intent,observation:null}],nextRevision:1,throughRevision:1,hasMore:false,executionAvailable:false};
 const api={available:true,terminalHistory:vi.fn(async()=>record),terminalEvidencePage:vi.fn().mockReturnValueOnce(new Promise(()=>{})).mockResolvedValue(page),startTask:vi.fn(),startTerminal:vi.fn()} as unknown as IdeApi;
 const workspace=new IdeWorkspace(api);workspace.bind('one',1,binding);
 function Panel(){useSyncExternalStore(workspace.subscribe,workspace.snapshot,workspace.snapshot);return <ProcessHistoryPanel history={workspace.processHistory}/>;}
 render(<Panel/>);fireEvent.click(screen.getByText('Retained process history'));
 const refresh=screen.getByRole('button',{name:'Refresh process history'});fireEvent.click(refresh);
 expect(screen.getByRole('status')).toHaveTextContent('Reading history');expect(refresh).toBeEnabled();fireEvent.click(refresh);
 await screen.findByText('Named task · Spawn observed');expect(screen.queryByText('Named task · Running')).not.toBeInTheDocument();
 expect(api.startTask).not.toHaveBeenCalled();expect(api.startTerminal).not.toHaveBeenCalled();
});
