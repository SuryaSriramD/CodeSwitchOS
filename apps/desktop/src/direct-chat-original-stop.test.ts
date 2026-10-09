import { describe, expect, it, vi } from "vitest";
import type { DirectChatApi, DirectChatStatus, DirectChatTurn } from "./direct-chat-api";
import type { ArchivedOperationView } from "./direct-chat-operation-view";
import { directChatOwner, directChatCanReply, directChatOperationBlocked, directChatStopRequested, directChatStopTarget } from "./direct-chat-owner";
import { preparedMessageFixture } from "./direct-chat-test-fixtures";

const projectId = "10000000-0000-4000-8000-000000000001";
const conversationId = "20000000-0000-4000-8000-000000000002";
const turnId = "30000000-0000-4000-8000-000000000003";
const commandId = "40000000-0000-4000-8000-000000000004";
const scope = {projectId,conversationId};
const originalControl = (id = commandId) => ({commandId:id,turnId,stopRequested:false,canRequestStop:true as const,canReply:false as const});
function observation(id = commandId, phase: DirectChatTurn["phase"] = "stopping"): DirectChatStatus & {viewState: ArchivedOperationView} {
  const turn: DirectChatTurn = {id:turnId,commandId:id,prompt:"Original task",phase,events:[],usage:null,error:null,
    requests:[{id:"permission",kind:"command",text:"Recorded permission",questions:[],state:"awaiting",response:null,commandId:null}]};
  return {runtimeAvailable:false,signedIn:false,runtimeVersion:null,provider:"codex",error:null,conversations:[],
    conversation:{id:conversationId,projectId,title:"Original",updatedAt:1,provider:"codex",turns:[]},
    viewState:{version:2,projectId,conversationId,provider:"codex",originalControl:originalControl(id),
      active:{state:"held",request:{state:"available",commandId:id,turnId,turn}},latest:{state:"available",turn},requested:null,
      history:{state:"available",throughOrdinal:0,nextCursor:null}}};
}
function acknowledgement(value: ReturnType<typeof observation>): ReturnType<typeof observation> {
  return {...value,conversation:null,viewState:{...value.viewState,originalControl:{...value.viewState.originalControl!,stopRequested:true},
    active:{state:"held",request:{state:"recoveryRequired",commandId:value.viewState.originalControl!.commandId,turnId,reason:"unavailable"}},
    latest:{state:"recoveryRequired",reason:"unavailable"},history:{state:"recoveryRequired",reason:"unavailable"}}};
}
function fixture(value = observation()) {
  const api = {status:vi.fn<DirectChatApi["status"]>().mockResolvedValue(value),
    prepare:vi.fn<DirectChatApi["prepare"]>().mockImplementation(async input => preparedMessageFixture(input)),
    send:vi.fn<DirectChatApi["send"]>().mockRejectedValue(Error("lost")),
    stop:vi.fn<DirectChatApi["stop"]>().mockResolvedValue(value.viewState.originalControl ? acknowledgement(value) : value),
    reply:vi.fn<NonNullable<DirectChatApi["reply"]>>().mockResolvedValue(value)};
  const owner = directChatOwner(api,scope); owner.adopt(value);
  return {api,owner,value};
}
const deferred = <T,>() => { let resolve!: (value:T) => void; const promise = new Promise<T>(done => {resolve=done;}); return {promise,resolve}; };

describe("retained native Stop controls", () => {
  it("does not mint cancellation authority from archived held identity", async () => {
    const value = observation(); delete value.viewState.originalControl;
    const {owner,api} = fixture(value);
    expect(directChatStopTarget(value)).toBeUndefined(); expect(directChatOperationBlocked(value)).toBe(true);
    await owner.stop(); await owner.reply(turnId,"permission",{kind:"approval",decision:"approveOnce"});
    expect(api.stop).not.toHaveBeenCalled(); expect(api.reply).not.toHaveBeenCalled();
  });
  it.each(["queued","preparing","running","stopping","completed","failed","stopped","interrupted"] as const)(
    "retains only Stop for a %s protocol observation while disconnected", async phase => {
      const {owner,api,value} = fixture(observation(commandId,phase));
      expect(directChatCanReply(value,turnId)).toBe(false);
      await owner.reply(turnId,"permission",{kind:"approval",decision:"approveOnce"}); await owner.stop();
      expect(api.stop).toHaveBeenCalledExactlyOnceWith({...scope,turnId}); expect(api.reply).not.toHaveBeenCalled();
      expect(directChatStopRequested(owner.snapshot().value)).toBe(true); expect(directChatOperationBlocked(owner.snapshot().value)).toBe(true);
      expect(owner.snapshot()).toMatchObject({busy:false,stopPending:false});
      owner.setDraft("New task"); await owner.send(); expect(api.prepare).not.toHaveBeenCalled(); expect(api.send).not.toHaveBeenCalled();
  });
  it.each(["foreign-command","foreign-turn","missing-field","extra-field","reply-capability","stop-disabled","not-boolean","null","empty-owner"])(
    "refuses %s control without replacing the prior observation", kind => {
      const {owner,value} = fixture(); const bad = observation();
      const control = bad.viewState.originalControl! as unknown as Record<string,unknown>;
      if(kind === "foreign-command") control.commandId=projectId;
      if(kind === "foreign-turn") control.turnId=projectId;
      if(kind === "missing-field") delete control.stopRequested;
      if(kind === "extra-field") control.run={};
      if(kind === "reply-capability") control.canReply=true;
      if(kind === "stop-disabled") control.canRequestStop=false;
      if(kind === "not-boolean") control.stopRequested="false";
      if(kind === "null") (bad.viewState as unknown as Record<string,unknown>).originalControl=null;
      if(kind === "empty-owner") bad.viewState.active={state:"empty"};
      expect(() => owner.adopt(bad)).toThrow(); expect(owner.snapshot().value).toBe(value);
  });
  it("refuses a bodyless original control whose native provider is missing", () => {
    const {owner,value}=fixture(); const bad=acknowledgement(observation());
    bad.viewState.provider=null;
    expect(() => owner.adopt(bad)).toThrow(); expect(owner.snapshot().value).toBe(value);
  });
  it("coalesces in-flight Stop and preserves acknowledgement across an older status reply", async () => {
    const {owner,api,value} = fixture(); const pending=deferred<DirectChatStatus>(); api.stop.mockReturnValue(pending.promise);
    const stopping=owner.stop(); await owner.stop();
    expect(owner.snapshot()).toMatchObject({busy:false,stopPending:true}); expect(api.stop).toHaveBeenCalledTimes(1);
    pending.resolve(acknowledgement(value)); await stopping; await owner.refresh(); await owner.stop();
    expect(api.stop).toHaveBeenCalledTimes(1); expect(directChatStopRequested(owner.snapshot().value)).toBe(true);
    expect(directChatOperationBlocked(owner.snapshot().value)).toBe(true); expect(value.viewState.originalControl!.stopRequested).toBe(false);
  });
  it("allows an exact negative retry after a lost acknowledgement without positive work", async () => {
    const {owner,api} = fixture(); api.stop.mockRejectedValueOnce(Error("lost ack"));
    await owner.stop(); expect(owner.snapshot().error).toContain("ownership remains held");
    expect(directChatStopRequested(owner.snapshot().value)).toBe(false);
    await owner.stop(); expect(api.stop.mock.calls).toEqual([[{...scope,turnId}],[{...scope,turnId}]]);
    expect(directChatStopRequested(owner.snapshot().value)).toBe(true); expect(api.send).not.toHaveBeenCalled(); expect(api.reply).not.toHaveBeenCalled();
  });
  it("refuses an acknowledgement for another original and retains the old fence", async () => {
    const {owner,api,value}=fixture(); api.stop.mockResolvedValue(acknowledgement(observation(projectId)));
    await owner.stop(); expect(owner.snapshot().value).toBe(value); expect(owner.snapshot().error).toContain("interrupted");
    expect(directChatOperationBlocked(owner.snapshot().value)).toBe(true); expect(directChatStopRequested(owner.snapshot().value)).toBe(false);
  });
  it("does not latch Stop from a rejected pending receipt", async () => {
    const initial=observation();initial.runtimeAvailable=true;initial.signedIn=true;initial.viewState.active={state:"empty"};
    initial.viewState.latest={state:"available",turn:null};delete initial.viewState.originalControl;
    const {owner,api}=fixture(initial);const sent=deferred<DirectChatStatus>();api.send.mockReturnValue(sent.promise);
    owner.setDraft("Original task");const sending=owner.send();await vi.waitFor(() => expect(api.send).toHaveBeenCalledTimes(1));
    const original=api.send.mock.calls[0][0],retained=observation(original.commandId);owner.adopt(retained);
    const active=retained.viewState.active;
    if(active.state !== "held" || active.request.state !== "available") throw Error("missing fixture original");
    const receipt={...active.request.turn,requestedSettings:original.settings};
    const rejected={...retained,viewState:{...retained.viewState,originalControl:{...retained.viewState.originalControl!,stopRequested:true},
      requested:{state:"available" as const,turnId,commandId:original.commandId,turn:{...receipt,prompt:"Another input"}}}};
    expect(() => owner.adopt(rejected)).toThrow("original execution settings");owner.adopt(retained);
    expect(directChatStopRequested(owner.snapshot().value)).toBe(false);
    retained.viewState.requested={state:"available",turnId,commandId:original.commandId,turn:receipt};sent.resolve(retained);await sending;
    expect(directChatStopRequested(owner.snapshot().value)).toBe(false);expect(api.stop).not.toHaveBeenCalled();
  });
  it("signals the original while its send response is pending and cannot release that send", async () => {
    const initial=observation(); initial.runtimeAvailable=true;initial.signedIn=true;initial.viewState.active={state:"empty"};
    initial.viewState.latest={state:"available",turn:null};delete initial.viewState.originalControl;
    const {owner,api}=fixture(initial);const sent=deferred<DirectChatStatus>();api.send.mockReturnValue(sent.promise);
    owner.setDraft("Original task");const sending=owner.send(); await vi.waitFor(() => expect(api.send).toHaveBeenCalledTimes(1));
    const original=api.send.mock.calls[0][0]; const retained=observation(original.commandId);
    owner.adopt(retained);api.stop.mockResolvedValue(acknowledgement(retained));await owner.stop();
    expect(owner.snapshot()).toMatchObject({busy:true,stopPending:false,pending:{commandId:original.commandId}});
    expect(api.stop).toHaveBeenCalledExactlyOnceWith({...scope,turnId});
    const active=retained.viewState.active;
    if(active.state !== "held" || active.request.state !== "available") throw Error("missing fixture original");
    const receipt={...active.request.turn,requestedSettings:original.settings};
    retained.viewState.requested={state:"available",turnId,commandId:original.commandId,turn:receipt};sent.resolve(retained);await sending;
    expect(owner.snapshot()).toMatchObject({busy:false,pending:null,uncertain:false});
    expect(directChatStopRequested(owner.snapshot().value)).toBe(true); expect(directChatOperationBlocked(owner.snapshot().value)).toBe(true);
    expect(api.send).toHaveBeenCalledTimes(1); expect(api.prepare).toHaveBeenCalledTimes(1);
  });
});
