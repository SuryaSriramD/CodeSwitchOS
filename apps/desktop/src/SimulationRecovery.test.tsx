import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, fireEvent, cleanup, act, waitFor } from "@testing-library/react";
import { webcrypto } from "node:crypto";
import type { AppSnapshot, CoordinatorApi, SimulationCommandView, SimulationCommandsApi, SimulationRequest } from "@codeswitchos/shared";
import { SimulationRecovery } from "./SimulationRecovery";
import { simulationOwner, simulationRequestDigest } from "./simulation-command-owner";
const project="12345678-1234-4123-8123-123456789abc",publication="12345678-1234-4123-8123-123456789abd";
const snapshot:AppSnapshot={revision:2,mode:"simulation",storage:"encrypted",project:{id:project,name:"Project",rootPath:"/tmp/project",createdAt:"2026-10-13T00:00:00Z"},team:null,events:[],deliveries:[],capabilities:[]};
function deferred<T>() { let resolve!:(v:T)=>void;let reject!:(e:unknown)=>void;const promise=new Promise<T>((a,b)=>{resolve=a;reject=b;});return {promise,resolve,reject}; }
function fixture(){let request:SimulationRequest|null=null;let joined=false;const pending=deferred<SimulationCommandView>();const api={transport:"native"} as CoordinatorApi;
 const view=async():Promise<SimulationCommandView>=>{if(!request)throw Error("not admitted");return {requestId:request.commandId,requestDigest:await simulationRequestDigest(request),returned:joined,joined,stopped:false,recoveryRequired:false,snapshot:joined?snapshot:null,error:null,publication:joined?publication:null};};
 const port:SimulationCommandsApi={submit:vi.fn((r)=>{request=r;return pending.promise;}),status:vi.fn(()=>view()),list:vi.fn(async()=>[]),stop:vi.fn(async()=>{}),acknowledge:vi.fn(async()=>{})};api.simulationCommands=port;
 return {api,port,pending,view,get request(){return request;},finish(){joined=true;}};}
beforeEach(()=>{vi.stubGlobal("crypto",webcrypto);});
afterEach(()=>{cleanup();vi.unstubAllGlobals();});
describe("retained simulation command",()=>{
 it("matches the fixed native Command digest codec",async()=>{
  expect(await simulationRequestDigest({commandId:project,expectedRevision:1,operation:{type:"proposeDemoPlan",objective:"Bounded source",supervisorProvider:"claude",workerProviders:["claude","codex"]}})).toBe("e41f7b909391e10c9eb7964d23df4272b55c7b287f73e24d09c0675a17183bc5");
 });

 it("retains UUID before await, observes a pending submit independently, and sends Stop to the same original",async()=>{
  const f=fixture(),owner=simulationOwner(f.api);const result=owner.run({type:"confirmPlan"},1).catch(()=>null);
  expect(owner.task?.id).toMatch(/^[0-9a-f-]{36}$/);await waitFor(()=>expect(f.port.submit).toHaveBeenCalledTimes(1));
  await owner.inspect();expect(f.port.status).toHaveBeenCalledWith(owner.task!.id);await owner.stop();expect(f.port.stop).toHaveBeenCalledWith(owner.task!.id);
  await expect(owner.run({type:"stopTeam"},1)).rejects.toThrow(/original/);f.finish();await owner.inspect();await result;expect(f.port.submit).toHaveBeenCalledTimes(1);f.pending.resolve(await f.view());
 });
 it("lost submit ACK recovers exact joined result and cannot start another action until metadata acknowledgment",async()=>{
  const f=fixture(),owner=simulationOwner(f.api);const result=owner.run({type:"confirmPlan"},1);await waitFor(()=>expect(f.port.submit).toHaveBeenCalledTimes(1));f.pending.reject(Error("reply lost"));await expect(result).rejects.toThrow("reply lost");
  f.finish();await owner.inspect();expect(owner.task?.view?.snapshot?.revision).toBe(2);await owner.acknowledge();expect(f.port.acknowledge).not.toHaveBeenCalled();owner.incorporate(owner.task!);await owner.acknowledge();expect(f.port.acknowledge).toHaveBeenCalledWith(owner.task!.id,publication);expect(owner.retained).toBe(false);
 });
 it("renders old status and Stop after native capability replacement without using new ports",async()=>{
  const f=fixture();const owner=simulationOwner(f.api);const result=owner.run({type:"confirmPlan"},1).catch(()=>null);await waitFor(()=>expect(f.port.submit).toHaveBeenCalledTimes(1));
  const ui=render(<SimulationRecovery api={f.api} onSnapshot={vi.fn()}/>);const other={transport:"browser-preview"} as CoordinatorApi;ui.rerender(<SimulationRecovery api={other} onSnapshot={vi.fn()}/>);
  fireEvent.click(screen.getByRole("button",{name:"Stop original action"}));await waitFor(()=>expect(f.port.stop).toHaveBeenCalledWith(owner.task!.id));expect(simulationOwner(other)).toBe(owner);
  f.finish();await act(()=>owner.inspect());await result;f.pending.resolve(await f.view());expect(f.port.submit).toHaveBeenCalledTimes(1);
 });
 it("rejects crossed result digests and changed snapshot revisions without forgetting the original",async()=>{
  const f=fixture(),owner=simulationOwner(f.api);const result=owner.run({type:"confirmPlan"},1).catch(()=>null);await waitFor(()=>expect(f.port.submit).toHaveBeenCalledTimes(1));
  f.finish();f.pending.resolve({...await f.view(),requestDigest:"0".repeat(64)});await result;expect(owner.task?.view?.snapshot ?? null).toBeNull();expect(owner.retained).toBe(true);
  vi.mocked(f.port.status).mockResolvedValueOnce({...await f.view(),snapshot:{...snapshot,revision:3}});await owner.inspect();expect(owner.task?.view?.snapshot ?? null).toBeNull();await owner.inspect();expect(owner.task?.view?.snapshot?.revision).toBe(2);
 });
 it("Stop before asynchronous digest completes never submits",async()=>{
  const f=fixture(),owner=simulationOwner(f.api);const result=owner.run({type:"confirmPlan"},1);await owner.stop();await expect(result).rejects.toThrow(/stopped/);expect(f.port.submit).not.toHaveBeenCalled();expect(owner.retained).toBe(false);
 });
 it("replays early failed negative Stop only after same-original existence is proven",async()=>{
  const f=fixture(),owner=simulationOwner(f.api);const result=owner.run({type:"confirmPlan"},1).catch(()=>null);vi.mocked(f.port.stop).mockRejectedValueOnce(Error("not admitted"));await waitFor(()=>expect(f.port.submit).toHaveBeenCalledTimes(1));
  await owner.stop();await owner.inspect();await waitFor(()=>expect(f.port.stop).toHaveBeenCalledTimes(2));expect(vi.mocked(f.port.stop).mock.calls.every(([id])=>id===owner.task!.id)).toBe(true);
  f.finish();await owner.inspect();await result;f.pending.resolve(await f.view());
 });
 it("waits for UI incorporation before the exact metadata ACK",async()=>{
  const f=fixture(),owner=simulationOwner(f.api),onSnapshot=vi.fn();const result=owner.run({type:"confirmPlan"},1);await waitFor(()=>expect(f.port.submit).toHaveBeenCalledTimes(1));f.finish();f.pending.resolve(await f.view());await result;expect(f.port.acknowledge).not.toHaveBeenCalled();
  render(<SimulationRecovery api={f.api} onSnapshot={onSnapshot}/>);await waitFor(()=>expect(f.port.acknowledge).toHaveBeenCalledWith(owner.task!.id,publication));expect(onSnapshot).toHaveBeenCalledWith(snapshot);expect(owner.retained).toBe(false);
 });
 it("retains an unknown original write and refuses metadata ACK or a downgraded recovery reply",async()=>{
  const f=fixture(),owner=simulationOwner(f.api);const result=owner.run({type:"confirmPlan"},1).catch(()=>null);await waitFor(()=>expect(f.port.submit).toHaveBeenCalledTimes(1));
  f.finish();const unknown={...await f.view(),snapshot:null,error:"Original write outcome is unavailable.",recoveryRequired:true};f.pending.resolve(unknown);await result;
  render(<SimulationRecovery api={f.api} onSnapshot={vi.fn()}/>);await waitFor(()=>expect(screen.getByText(/original write needs recovery/)).toBeTruthy());
  expect(screen.queryByRole("button",{name:"Dismiss completed action"})).toBeNull();owner.incorporate(owner.task!);await owner.acknowledge();expect(f.port.acknowledge).not.toHaveBeenCalled();
  vi.mocked(f.port.status).mockResolvedValueOnce({...unknown,recoveryRequired:false});await owner.inspect();expect(owner.task?.view?.recoveryRequired).toBe(true);expect(owner.retained).toBe(true);await expect(owner.run({type:"stopTeam"},2)).rejects.toThrow(/original/);
 });
 it("keeps the joined publication when a late submit reply is pending and retries only its lost metadata ACK",async()=>{
  const f=fixture(),owner=simulationOwner(f.api);const result=owner.run({type:"confirmPlan"},1);await waitFor(()=>expect(f.port.submit).toHaveBeenCalledTimes(1));const pending=await f.view();
  f.finish();await owner.inspect();await result;f.pending.resolve(pending);await waitFor(()=>expect(owner.task?.submitting).toBe(false));expect(owner.task?.view?.joined).toBe(true);
  owner.incorporate(owner.task!);vi.mocked(f.port.acknowledge).mockRejectedValueOnce(Error("acknowledgment reply lost"));await owner.acknowledge();expect(owner.retained).toBe(true);await owner.acknowledge();expect(owner.retained).toBe(false);
  expect(vi.mocked(f.port.acknowledge).mock.calls).toEqual([[owner.task!.id,publication],[owner.task!.id,publication]]);expect(f.port.submit).toHaveBeenCalledTimes(1);
 });

 it("keeps returned true when a late pending response arrives",async()=>{
  const f=fixture(),owner=simulationOwner(f.api);const result=owner.run({type:"confirmPlan"},1).catch(()=>null);await waitFor(()=>expect(f.port.submit).toHaveBeenCalledTimes(1));const pending=await f.view();
  vi.mocked(f.port.status).mockResolvedValueOnce({...pending,returned:true});await owner.inspect();expect(owner.task?.view?.returned).toBe(true);f.pending.resolve(pending);await waitFor(()=>expect(owner.task?.submitting).toBe(false));expect(owner.task?.view?.returned).toBe(true);f.finish();await owner.inspect();await result;
 });
 it("bounds unknown reply and request fields before shape traversal or cloning",async()=>{
  const f=fixture(),owner=simulationOwner(f.api);const huge={type:"confirmPlan",unused:"é".repeat(40000)} as const;await expect(owner.run(huge,1)).rejects.toThrow(/large/);expect(f.port.submit).not.toHaveBeenCalled();
  const result=owner.run({type:"confirmPlan"},1).catch(()=>null);await waitFor(()=>expect(f.port.submit).toHaveBeenCalledTimes(1));f.finish();const good=await f.view();const cyclic={...good,unused:null as unknown};cyclic.unused=cyclic;
  vi.mocked(f.port.status).mockResolvedValueOnce(cyclic);await owner.inspect();expect(owner.task?.view?.joined).not.toBe(true);
  vi.mocked(f.port.status).mockResolvedValueOnce({...good,unused:"é".repeat(1100000)} as SimulationCommandView);await owner.inspect();expect(owner.task?.view?.joined).not.toBe(true);
  let nested:unknown=null;for(let i=0;i<66;i++)nested={next:nested};vi.mocked(f.port.status).mockResolvedValueOnce({...good,unused:nested} as SimulationCommandView);await owner.inspect();expect(owner.task?.view?.joined).not.toBe(true);
  await owner.inspect();await result;expect(owner.task?.view?.snapshot?.revision).toBe(2);f.pending.resolve(good);
 });

});
