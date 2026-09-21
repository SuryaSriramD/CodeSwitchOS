import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { CancelUnstartedWorkspaceRequest, WorkspaceRecoveryCancellation, WorkspaceRecoveryPage, WorkspaceRecoveryReceiptView, WorkspaceRecoveryRequest } from "@codeswitchos/shared";
import { WorkspaceRecovery } from "./WorkspaceRecovery";
const uuid = (n: number) => `11111111-1111-1111-1111-${String(n).padStart(12, "0")}`;
const project = uuid(1);
function page(): WorkspaceRecoveryPage { return {
  scope: { projectId: project, projectRevision: 4, selectionRevision: 1, teamId: uuid(2), teamRevision: 4, supervisorGeneration: 1, approvedPlanRevision: 1, approvedPlanHash: "a".repeat(64), coreInstance: uuid(3), coreGeneration: 2 },
  unavailableReason: null, indexRevision: 1, scannedJobs: 1, totalJobs: 1, omittedJobs: 0, missingOperations: 0,
  items: [{ jobId: uuid(4), jobRevision: 2, assignmentId: uuid(5), assignmentGeneration: 1, assignmentTitle: "Worker One", operationId: uuid(6), kind: "provision", operationRevision: 1, lifecycleRevision: 7, originatingCore: uuid(7), originatingGeneration: 1, state: "originalUnstartedIntent", cancelAvailable: true, cancellation: null, executionAvailable: false }],
  nextCursor: null, executionAvailable: false,
}; }
function request(): CancelUnstartedWorkspaceRequest { const view=page(), item=view.items[0]; return { scope: view.scope!, jobId:item.jobId, jobRevision:item.jobRevision, assignmentId:item.assignmentId, assignmentGeneration:item.assignmentGeneration, operationId:item.operationId, operationRevision:item.operationRevision, lifecycleRevision:item.lifecycleRevision }; }
function receipt(input=request()): WorkspaceRecoveryCancellation { return { commandId:`desktop-workspace-cancel:${input.jobId}:${input.operationId}`, operationId:input.operationId, originalRevision:input.operationRevision, settledRevision:input.operationRevision+1, lifecycleRevision:input.lifecycleRevision+1, coreInstance:input.scope.coreInstance, coreGeneration:input.scope.coreGeneration, originDigest:"b".repeat(64), executionAvailable:false }; }
const result=(input=request(), found=true):WorkspaceRecoveryReceiptView => ({ request:input,cancellation:found?receipt(input):null,executionAvailable:false });
function api() { return { transport:"native" as const,
  getWorkspaceRecovery:vi.fn<(request:WorkspaceRecoveryRequest)=>Promise<WorkspaceRecoveryPage>>().mockResolvedValue(page()),
  getWorkspaceRecoveryReceipt:vi.fn<(request:CancelUnstartedWorkspaceRequest)=>Promise<WorkspaceRecoveryReceiptView>>().mockImplementation(async r=>result(r,false)),
  cancelUnstartedWorkspace:vi.fn<(request:CancelUnstartedWorkspaceRequest)=>Promise<WorkspaceRecoveryReceiptView>>().mockImplementation(async r=>result(r)),
}; }
function deferred<T>() { let resolve!:(value:T)=>void; let reject!:(error:unknown)=>void; const promise=new Promise<T>((yes,no)=>{resolve=yes;reject=no;}); return {promise,resolve,reject}; }
const cancel=async()=>userEvent.click(await screen.findByRole("button",{name:"Cancel never-started intent"}));
const refresh=async()=>userEvent.click(screen.getByRole("button",{name:"Refresh workspace recovery"}));
describe("scoped workspace intent recovery",()=>{
  it("reads current saved facts without mutation and browser preview stays unavailable",async()=>{
    const native=api(); const mounted=render(<WorkspaceRecovery api={native} projectId={project} projectRevision={4}/>);
    await screen.findByText("Original intent — never started"); expect(native.getWorkspaceRecovery).toHaveBeenCalledExactlyOnceWith({expectedProjectId:project,expectedProjectRevision:4,cursor:null});
    expect(native.cancelUnstartedWorkspace).not.toHaveBeenCalled(); mounted.rerender(<WorkspaceRecovery api={{...native,transport:"browser-preview"}} projectId={project} projectRevision={4}/>);
    expect(screen.getByRole("status")).toHaveTextContent(/unavailable in browser preview/); expect(native.getWorkspaceRecovery).toHaveBeenCalledOnce();
  });
  it("submits exact observed scope without actor, physical paths or renderer command identity",async()=>{
    const native=api(); render(<WorkspaceRecovery api={native} projectId={project} projectRevision={4}/>); await cancel();
    await screen.findByText(/Saved cancellation confirmed/); expect(native.cancelUnstartedWorkspace).toHaveBeenCalledExactlyOnceWith(request());
    const sent=native.cancelUnstartedWorkspace.mock.calls[0][0]; expect(sent).not.toHaveProperty("commandId");expect(sent).not.toHaveProperty("actor");expect(sent).not.toHaveProperty("path");
    expect(screen.queryByRole("button",{name:"Cancel never-started intent"})).not.toBeInTheDocument();
    await refresh(); await screen.findByText("Original never-started intent cancelled — saved history"); // stale source cannot revive the button
    expect(screen.queryByRole("button",{name:"Cancel never-started intent"})).not.toBeInTheDocument();
  });
  it("preserves a lost reply across navigation and reconciles receipt before any new mutation",async()=>{
    const native=api(); native.cancelUnstartedWorkspace.mockRejectedValue("lost reply");
    const first=render(<WorkspaceRecovery api={native} projectId={project} projectRevision={4}/>); await cancel(); await screen.findByText(/Cancellation was not acknowledged/); first.unmount();
    native.getWorkspaceRecoveryReceipt.mockImplementation(async r=>result(r));
    render(<WorkspaceRecovery api={native} projectId={project} projectRevision={4}/>);
    await screen.findByText(/Saved cancellation confirmed/); expect(native.getWorkspaceRecoveryReceipt).toHaveBeenCalledExactlyOnceWith(request()); expect(native.cancelUnstartedWorkspace).toHaveBeenCalledOnce();
    expect(screen.queryByRole("button",{name:"Cancel never-started intent"})).not.toBeInTheDocument();
  });
  it("allows only the retained exact retry after an explicit absent-receipt read",async()=>{
    const native=api();native.cancelUnstartedWorkspace.mockRejectedValueOnce("uncertain");
    render(<WorkspaceRecovery api={native} projectId={project} projectRevision={4}/>);await cancel();await screen.findByText(/Cancellation was not acknowledged/);
    expect(screen.queryByRole("button",{name:"Retry exact cancellation"})).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button",{name:"Check cancellation receipt"}));await screen.findByText(/No committed cancellation receipt was found/);
    await userEvent.click(screen.getByRole("button",{name:"Retry exact cancellation"}));await screen.findByText(/Saved cancellation confirmed/);
    expect(native.cancelUnstartedWorkspace.mock.calls).toEqual([[request()],[request()]]);
  });
  it("does not requeue while the original promise is in flight even after remount",async()=>{
    const native=api(), pending=deferred<WorkspaceRecoveryReceiptView>();native.cancelUnstartedWorkspace.mockReturnValue(pending.promise);
    const first=render(<WorkspaceRecovery api={native} projectId={project} projectRevision={4}/>);await cancel();first.unmount();
    render(<WorkspaceRecovery api={native} projectId={project} projectRevision={4}/>);await screen.findByText(/Cancellation is awaiting acknowledgment/);
    expect(screen.getByRole("button",{name:"Check cancellation receipt"})).toBeDisabled();
    expect(screen.queryByRole("button",{name:"Retry exact cancellation"})).not.toBeInTheDocument();
    await act(async()=>pending.resolve(result()));await refresh(); await screen.findByText(/Saved cancellation confirmed/);expect(native.cancelUnstartedWorkspace).toHaveBeenCalledOnce();
  });
  it("never offers cancellation for active, started, recovered, legacy or settled work",async()=>{
    const native=api();const view=page();view.totalJobs=5;view.scannedJobs=5;view.items=["ownerActive","requiresQuiescence","observationRecoveryRequired","legacyQuarantined","alreadySettled"].map((state,i)=>({...page().items[0],jobId:uuid(20+i),operationId:uuid(40+i),state:state as typeof view.items[number]["state"],cancelAvailable:false}));native.getWorkspaceRecovery.mockResolvedValue(view);
    render(<WorkspaceRecovery api={native} projectId={project} projectRevision={4}/>);await screen.findByText(/Owner is active/); expect(screen.queryByRole("button",{name:"Cancel never-started intent"})).not.toBeInTheDocument();expect(native.cancelUnstartedWorkspace).not.toHaveBeenCalled();
  });
  it("rejects forged scope, duplicate IDs, oversized pages and contradictory action flags",async()=>{
    const invalids:WorkspaceRecoveryPage[]=[];
    const wrong=page();wrong.scope!.projectId=uuid(99);invalids.push(wrong);
    const duplicated=page();duplicated.items.push({...duplicated.items[0]});invalids.push(duplicated);
    const tooMany=page();tooMany.scannedJobs=17;invalids.push(tooMany);
    const active=page();active.items[0].state="ownerActive";invalids.push(active);
    const badReceipt=page();badReceipt.items[0].cancellation=receipt();invalids.push(badReceipt);
    for(const invalid of invalids){const native=api();native.getWorkspaceRecovery.mockResolvedValue(invalid);const mounted=render(<WorkspaceRecovery api={native} projectId={project} projectRevision={4}/>);expect(await screen.findByRole("alert")).toHaveTextContent(/could not be verified/);expect(screen.queryByRole("button",{name:"Cancel never-started intent"})).not.toBeInTheDocument();mounted.unmount();}
  });
  it("rejects mismatched receipt responses and keeps uncertainty until an exact read",async()=>{
    const native=api();native.cancelUnstartedWorkspace.mockResolvedValue({...result(),request:{...request(),assignmentGeneration:999}});
    render(<WorkspaceRecovery api={native} projectId={project} projectRevision={4}/>);await cancel();await screen.findByText(/Cancellation was not acknowledged/);expect(screen.queryByText(/Saved cancellation confirmed/)).not.toBeInTheDocument();
    native.getWorkspaceRecoveryReceipt.mockResolvedValue({...result(),cancellation:{...receipt(),operationId:uuid(99)}});
    await userEvent.click(screen.getByRole("button",{name:"Check cancellation receipt"}));expect(await screen.findByRole("alert")).toHaveTextContent(/exact receipt could not be checked/);expect(screen.queryByRole("button",{name:"Retry exact cancellation"})).not.toBeInTheDocument();
  });
  it("fences delayed replies on project revision and API changes",async()=>{
    const native=api(),pending=deferred<WorkspaceRecoveryPage>();native.getWorkspaceRecovery.mockReturnValue(pending.promise);
    const mounted=render(<WorkspaceRecovery api={native} projectId={project} projectRevision={4}/>);const replacement=api();const next=page();next.scope!.projectRevision=5;next.items=[];replacement.getWorkspaceRecovery.mockResolvedValue(next);
    mounted.rerender(<WorkspaceRecovery api={replacement} projectId={project} projectRevision={5}/>);await screen.findByText(/No recorded operations matched/);await act(async()=>pending.resolve(page()));expect(screen.queryByRole("button",{name:"Cancel never-started intent"})).not.toBeInTheDocument();
  });
  it("shows truthful empty filtered pages and sends the exact bounded cursor",async()=>{
    const native=api(),first=page();first.items=[];first.totalJobs=18;first.scannedJobs=16;first.omittedJobs=16;first.nextCursor={coreInstance:first.scope!.coreInstance,coreGeneration:2,scopeDigest:"c".repeat(64),indexRevision:1,position:16};
    const last={...page(),items:[],totalJobs:18,scannedJobs:2,omittedJobs:2};native.getWorkspaceRecovery.mockResolvedValueOnce(first).mockResolvedValueOnce(last);
    render(<WorkspaceRecovery api={native} projectId={project} projectRevision={4}/>);await screen.findByText(/No recorded operations matched/);await userEvent.click(screen.getByRole("button",{name:"Read next recovery page"}));await waitFor(()=>expect(native.getWorkspaceRecovery).toHaveBeenCalledTimes(2));expect(native.getWorkspaceRecovery.mock.calls[1][0].cursor).toEqual(first.nextCursor);await screen.findByText(/Read 2 of 18/);
  });
  it("retains a foreign-project uncertainty without submitting its request in the current project",async()=>{
    const native=api();native.cancelUnstartedWorkspace.mockRejectedValue("lost");const mounted=render(<WorkspaceRecovery api={native} projectId={project} projectRevision={4}/>);await cancel();await screen.findByText(/Cancellation was not acknowledged/);
    const foreign=page();foreign.scope!.projectId=uuid(99);native.getWorkspaceRecovery.mockResolvedValue(foreign);mounted.rerender(<WorkspaceRecovery api={native} projectId={uuid(99)} projectRevision={4}/>);
    await screen.findByText(/another project awaits receipt review/);expect(screen.getByRole("button",{name:"Check cancellation receipt"})).toBeDisabled();expect(native.getWorkspaceRecoveryReceipt).not.toHaveBeenCalled();expect(native.cancelUnstartedWorkspace).toHaveBeenCalledOnce();
  });
  it("bounds retained history and fails closed rather than evicting settled operation memory",async()=>{
    const native=api();let batch=0;
    native.getWorkspaceRecovery.mockImplementation(async()=>{
      const next=page();next.totalJobs=64;next.scannedJobs=16;
      next.items=Array.from({length:48},(_,i)=>{
        const jobId=uuid(1000+batch*16+Math.floor(i/3)),operationId=uuid(10000+batch*48+i);
        const item={...page().items[0],jobId,operationId,operationRevision:2,lifecycleRevision:8,state:"alreadySettled" as const,cancelAvailable:false};
        return {...item,cancellation:{...receipt(),commandId:`desktop-workspace-cancel:${jobId}:${operationId}`,operationId}};
      }); batch+=1;return next;
    });
    render(<WorkspaceRecovery api={native} projectId={project} projectRevision={4}/>);
    await waitFor(()=>expect(screen.getAllByRole("article")).toHaveLength(48));
    for(let i=0;i<3;i++){await refresh();await waitFor(()=>expect(native.getWorkspaceRecovery).toHaveBeenCalledTimes(i+2));await waitFor(()=>expect(screen.getAllByRole("article")).toHaveLength(48));}
    await refresh();expect(await screen.findByRole("alert")).toHaveTextContent(/could not be verified/);
    expect(screen.queryByRole("article")).not.toBeInTheDocument();expect(native.cancelUnstartedWorkspace).not.toHaveBeenCalled();
  });

  it("retires only retry memory after a fresh changed-scope assessment and uses the new exact request",async()=>{
    const native=api();native.cancelUnstartedWorkspace.mockRejectedValueOnce("lost reply");
    const mounted=render(<WorkspaceRecovery api={native} projectId={project} projectRevision={4}/>);await cancel();await screen.findByText(/Cancellation was not acknowledged/);
    expect(screen.queryByRole("button",{name:"Retire this retry"})).not.toBeInTheDocument();
    native.getWorkspaceRecoveryReceipt.mockRejectedValue("old scope");const current=page();current.scope!.projectRevision=5;current.items[0].lifecycleRevision=8;native.getWorkspaceRecovery.mockResolvedValue(current);
    mounted.rerender(<WorkspaceRecovery api={native} projectId={project} projectRevision={5}/>);
    await userEvent.click(await screen.findByRole("button",{name:"Retire this retry"}));
    expect(screen.getByText(/Unresolved history: retry retired/)).toBeVisible();expect(screen.getByText(/cancellation outcome remains unknown/)).toBeVisible();
    await cancel();await screen.findByText(/Saved cancellation confirmed/);
    expect(native.cancelUnstartedWorkspace.mock.calls[1][0]).toEqual({...request(),scope:current.scope,lifecycleRevision:8});
  });
  it("does not unlock retirement after an error or unavailable read",async()=>{
    const native=api();native.cancelUnstartedWorkspace.mockRejectedValue("lost");
    render(<WorkspaceRecovery api={native} projectId={project} projectRevision={4}/>);await cancel();await screen.findByText(/Cancellation was not acknowledged/);
    native.getWorkspaceRecovery.mockRejectedValueOnce("unavailable");await refresh();await screen.findByRole("alert");expect(screen.queryByRole("button",{name:"Retire this retry"})).not.toBeInTheDocument();
    native.getWorkspaceRecovery.mockResolvedValue({...page(),scope:null,unavailableReason:"noApprovedPlan",items:[],scannedJobs:0,totalJobs:0});
    await refresh();await screen.findByText(/A current approved plan is required/);expect(screen.queryByRole("button",{name:"Retire this retry"})).not.toBeInTheDocument();expect(native.cancelUnstartedWorkspace).toHaveBeenCalledOnce();
  });

});
