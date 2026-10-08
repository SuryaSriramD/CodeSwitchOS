import { act, renderHook } from "@testing-library/react";
import { useSyncExternalStore } from "react";
import { directChatOwner } from "./direct-chat-owner";
import { describe, expect, it, vi } from "vitest";
import type { DirectChatApi, DirectChatStatus, DirectChatTurn } from "./direct-chat-api";
import { useDirectHistory, validateHistoryPage, type DirectHistoryPage, type HistoryIdentity } from "./direct-chat-history";
const projectId = "10000000-0000-4000-8000-000000000001", conversationId = "20000000-0000-4000-8000-000000000002";
const identity: HistoryIdentity = { epoch:"30000000-0000-4000-8000-000000000003", lifecycleRevision:0, redactionGeneration:1 };
const turn = (n: number): DirectChatTurn => ({ id:`40000000-0000-4000-8000-${n.toString().padStart(12,"0")}`,
  commandId:`50000000-0000-4000-8000-${n.toString().padStart(12,"0")}`, prompt:`Turn ${n}`, phase:"completed", events:[], usage:null,error:null });
const status = (): DirectChatStatus => ({runtimeAvailable:true,signedIn:true,runtimeVersion:"test",error:null,provider:"codex",conversations:[],
  conversation:{id:conversationId,projectId,title:"Archive",updatedAt:1,provider:"codex",turns:[turn(99)]},
  viewState:{version:2,projectId,conversationId,provider:"codex",active:{state:"held",request:{state:"available",commandId:turn(100).commandId,turnId:turn(100).id,turn:{...turn(100),phase:"running"}}},
    originalControl:{commandId:turn(100).commandId,turnId:turn(100).id,stopRequested:false,canRequestStop:true,canReply:false},
    latest:{state:"available",turn:turn(100)},requested:null,history:{state:"available",throughOrdinal:100,nextCursor:"first-cursor",identity,pageSize:32}} });
const page = (n = 50): DirectHistoryPage => ({projectId,conversationId,provider:"codex",identity,throughOrdinal:100,nextCursor:"second-cursor",turns:[turn(n)]});
function fixture() {
  const api = { status:vi.fn(),prepare:vi.fn(),send:vi.fn(),stop:vi.fn(),historyPage:vi.fn<NonNullable<DirectChatApi["historyPage"]>>().mockResolvedValue(page()) } as DirectChatApi & {historyPage:ReturnType<typeof vi.fn<NonNullable<DirectChatApi["historyPage"]>>>};
  const value = status();
  const hook = renderHook(({value,active}:{value:DirectChatStatus;active:boolean})=>useDirectHistory(api,value,active,{valid:true,generation:1}),{initialProps:{value,active:true}});
  return {api,value,...hook};
}
function observedFixture(value = status()) {
  const api = { status:vi.fn<DirectChatApi["status"]>().mockResolvedValue(value), prepare:vi.fn<DirectChatApi["prepare"]>(),
    send:vi.fn<DirectChatApi["send"]>(), stop:vi.fn<DirectChatApi["stop"]>().mockRejectedValue(Error("Lost stop reply")),
    historyPage:vi.fn<NonNullable<DirectChatApi["historyPage"]>>().mockResolvedValue(page()) };
  const owner = directChatOwner(api,{projectId,conversationId}); owner.adopt(value);
  const hook = renderHook(()=>{
    const state=useSyncExternalStore(owner.subscribe,owner.snapshot,owner.snapshot);
    return useDirectHistory(api,state.value,true,state.historyObservation);
  });
  return {api,owner,value,...hook};
}
describe("bounded closed-history paging",()=>{
  it("reads only the selected closed page and never submits or replaces live ownership",async()=>{
    const f=fixture(); await act(()=>f.result.current.older());
    expect(f.api.historyPage).toHaveBeenCalledExactlyOnceWith({projectId,conversationId,cursor:"first-cursor",limit:32});
    expect(f.result.current.page?.turns).toEqual([turn(50)]);
    expect(f.value.viewState?.version===2 && f.value.viewState.active.state).toBe("held");
    expect(f.api.prepare).not.toHaveBeenCalled();expect(f.api.send).not.toHaveBeenCalled();expect(f.api.stop).not.toHaveBeenCalled();
  });
  it("replaces each bounded page and returns to the latest without retaining lifetime history",async()=>{
    const f=fixture();await act(()=>f.result.current.older());f.api.historyPage.mockResolvedValue({...page(1),nextCursor:null});
    await act(()=>f.result.current.older());expect(f.result.current.page?.turns).toEqual([turn(1)]);expect(f.result.current.canLoadOlder).toBe(false);
    act(()=>f.result.current.latest());expect(f.result.current.page).toBeNull();expect(f.result.current.canLoadOlder).toBe(true);
    expect(f.api.historyPage).toHaveBeenLastCalledWith({projectId,conversationId,cursor:"second-cursor",limit:32});
  });
  it.each(["epoch","lifecycleRevision","redactionGeneration"] as const)("invalidates loaded content immediately after %s changes",async field=>{
    const f=fixture();await act(()=>f.result.current.older());const value=status();
    if(value.viewState?.version===2 && value.viewState.history.state==="available") value.viewState.history.identity={...identity,[field]:field==="epoch"?projectId:2};
    f.rerender({value,active:true});expect(f.result.current.page).toBeNull();
  });
  it("discards late replies after scope loss or return to latest",async()=>{
    const f=fixture();let resolve!:(p:DirectHistoryPage)=>void;f.api.historyPage.mockImplementation(()=>new Promise(r=>{resolve=r;}));
    let pending!:Promise<void>;act(()=>{pending=f.result.current.older();});act(()=>f.result.current.latest());
    await act(async()=>{resolve(page());await pending;});expect(f.result.current.page).toBeNull();
    act(()=>{pending=f.result.current.older();});f.rerender({value:status(),active:false});
    await act(async()=>{resolve(page());await pending;});expect(f.result.current.page).toBeNull();expect(f.result.current.canLoadOlder).toBe(false);
  });
  it("clears a prior page when a later authenticated read fails",async()=>{
    const f=fixture();await act(()=>f.result.current.older());f.api.historyPage.mockRejectedValue(Error("redacted original"));
    await act(()=>f.result.current.older());expect(f.result.current.page).toBeNull();expect(f.result.current.error).toMatch(/could not be authenticated/);
  });
  it("does not expose paging for legacy observations or missing identity",()=>{
    const f=fixture();const value=status();delete value.viewState;
    f.rerender({value,active:true});expect(f.result.current.canLoadOlder).toBe(false);
    const missing=status();if(missing.viewState?.version===2 && missing.viewState.history.state==="available") delete missing.viewState.history.identity;
    f.rerender({value:missing,active:true});expect(f.result.current.canLoadOlder).toBe(false);
  });
  it.each(["foreign","repeated-cursor","duplicate-turn","active-turn","wrong-watermark","overflow"])("rejects %s without retaining it",kind=>{
    const p=page(),request={projectId,conversationId,cursor:"first-cursor",limit:32};
    if(kind==="foreign")p.projectId=conversationId;
    if(kind==="repeated-cursor")p.nextCursor=request.cursor;
    if(kind==="duplicate-turn")p.turns.push(p.turns[0]);
    if(kind==="active-turn")p.turns[0].phase="running";
    if(kind==="wrong-watermark")p.throughOrdinal++;
    if(kind==="overflow")p.turns=Array.from({length:33},(_,i)=>turn(i+1));
    expect(()=>validateHistoryPage(p,request,"codex",identity,100)).toThrow();
  });
});

describe("history observation boundaries",()=>{
  it.each([false,true])("invalidates page-size-bound cursors (pending: %s)",async pending=>{
    const f=fixture();let resolve!:(p:DirectHistoryPage)=>void;let read!:Promise<void>;
    if(pending){f.api.historyPage.mockImplementationOnce(()=>new Promise(r=>{resolve=r;}));act(()=>{read=f.result.current.older();});}
    else await act(()=>f.result.current.older());
    const value=status();if(value.viewState?.version===2 && value.viewState.history.state==="available")value.viewState.history.pageSize=16;
    f.rerender({value,active:true});expect(f.result.current.page).toBeNull();expect(f.result.current.busy).toBe(false);
    if(pending)await act(async()=>{resolve(page());await read;});
    expect(f.result.current.page).toBeNull();await act(()=>f.result.current.older());
    expect(f.api.historyPage).toHaveBeenLastCalledWith({projectId,conversationId,cursor:"first-cursor",limit:16});
  });
  it.each([false,true])("invalidates failed status without losing original Stop (pending: %s)",async pending=>{
    const f=observedFixture();let resolve!:(p:DirectHistoryPage)=>void;let read!:Promise<void>;
    if(pending){f.api.historyPage.mockImplementationOnce(()=>new Promise(r=>{resolve=r;}));act(()=>{read=f.result.current.older();});}
    else await act(()=>f.result.current.older());
    f.api.status.mockRejectedValueOnce(Error("History unavailable"));await act(()=>f.owner.refresh());
    expect(f.result.current.page).toBeNull();expect(f.result.current.canLoadOlder).toBe(false);
    expect(f.owner.snapshot().value).toBe(f.value);await act(()=>f.owner.stop());
    expect(f.api.stop).toHaveBeenCalledExactlyOnceWith({projectId,conversationId,turnId:turn(100).id});
    const restored={...status(),signedIn:false,runtimeAvailable:false,error:"Provider disconnected by policy"};
    f.api.status.mockResolvedValueOnce(restored);await act(()=>f.owner.refresh());
    expect(f.result.current.canLoadOlder).toBe(true);
    if(pending)await act(async()=>{resolve(page());await read;});
    expect(f.result.current.page).toBeNull();await act(()=>f.result.current.older());expect(f.result.current.page?.turns).toEqual([turn(50)]);
    expect(f.api.send).not.toHaveBeenCalled();expect(f.api.prepare).not.toHaveBeenCalled();
  });
  it("rejects an invalid observation and fences late replies even when restored before rendering",async()=>{
    const f=observedFixture();let resolve!:(p:DirectHistoryPage)=>void;let read!:Promise<void>;
    f.api.historyPage.mockImplementationOnce(()=>new Promise(r=>{resolve=r;}));act(()=>{read=f.result.current.older();});
    const malformed=status();malformed.viewState!.projectId=conversationId;
    act(()=>{expect(()=>f.owner.adopt(malformed)).toThrow();f.owner.adopt(status());});
    await act(async()=>{resolve(page());await read;});expect(f.result.current.page).toBeNull();expect(f.result.current.canLoadOlder).toBe(true);
  });
  it("keeps a loaded page through valid provider-disabled observations and lost Stop replies",async()=>{
    const f=observedFixture();await act(()=>f.result.current.older());const original=f.result.current.page;
    act(()=>f.owner.adopt({...status(),signedIn:false,error:"Provider policy disabled"}));
    expect(f.result.current.page).toBe(original);await act(()=>f.owner.stop());
    expect(f.owner.snapshot().error).toMatch(/Stop reply/);expect(f.result.current.page).toBe(original);
  });
  it("invalidates an observation scope round trip before rendering",async()=>{
    const f=observedFixture();await act(()=>f.result.current.older());const changed=status();
    if(changed.viewState?.version===2 && changed.viewState.history.state==="available")changed.viewState.history.pageSize=16;
    act(()=>{f.owner.adopt(changed);f.owner.adopt(status());});expect(f.result.current.page).toBeNull();
  });
  it("discards a late page after unmount",async()=>{
    const f=fixture();let resolve!:(p:DirectHistoryPage)=>void;let read!:Promise<void>;
    f.api.historyPage.mockImplementationOnce(()=>new Promise(r=>{resolve=r;}));act(()=>{read=f.result.current.older();});
    f.unmount();await act(async()=>{resolve(page());await read;});expect(f.result.current.page).toBeNull();
  });
});
