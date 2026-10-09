import { describe, expect, it, vi } from "vitest";
import type { DirectChatApi, DirectChatStatus, DirectChatTurn } from "./direct-chat-api";
import type { ArchivedOperationView } from "./direct-chat-operation-view";
import { directChatOwner, directChatOperationBlocked, directChatStopTarget } from "./direct-chat-owner";
import { preparedMessageFixture } from "./direct-chat-test-fixtures";

const projectId = "10000000-0000-4000-8000-000000000001";
const conversationId = "20000000-0000-4000-8000-000000000002";
const turnId = "30000000-0000-4000-8000-000000000003";
const commandId = "40000000-0000-4000-8000-000000000004";
const scope = { projectId, conversationId };
const originalControl = () => ({ commandId, turnId, stopRequested:false, canRequestStop:true as const, canReply:false as const });
const turn = (fields: Partial<DirectChatTurn> = {}): DirectChatTurn => ({ id:turnId, commandId, prompt:"Original task", phase:"completed",
  events:[], usage:null, error:null, ...fields });
const view = (): ArchivedOperationView => ({ version:2, projectId, conversationId, provider:"codex", active:{state:"empty"},
  latest:{state:"available",turn:null}, requested:null, history:{state:"available",throughOrdinal:0,nextCursor:null} });
const status = (): DirectChatStatus => ({ runtimeAvailable:true, signedIn:true, runtimeVersion:"test", provider:"codex", error:null,
  conversations:[], conversation:{id:conversationId,projectId,title:"Page",updatedAt:1,provider:"codex",turns:[]}, viewState:view() });
function fixture(observation: ArchivedOperationView = view()) {
  const value = status(); value.viewState = observation;
  if(observation.history.state !== "available") value.conversation = null;
  const api = {
    status:vi.fn<DirectChatApi["status"]>().mockResolvedValue(value),
    prepare:vi.fn<DirectChatApi["prepare"]>().mockImplementation(async input => preparedMessageFixture(input)),
    send:vi.fn<DirectChatApi["send"]>().mockRejectedValue(Error("lost reply")),
    stop:vi.fn<DirectChatApi["stop"]>().mockImplementation(async () => ({...value,viewState:{...observation,
      ...(observation.originalControl ? {originalControl:{...observation.originalControl,stopRequested:true}} : {})}})),
  };
  const owner = directChatOwner(api, scope); owner.adopt(value);
  return { api, owner, value };
}

describe("archived operation recovery", () => {
  it.each(["available", "redacted", "recoveryRequired"] as const)("retains Stop and fences new work with %s original content", state => {
    const observation = view();
    observation.active = { state:"held",request: state === "available" ? {state,turn:turn(),turnId,commandId}
      : state === "redacted" ? {state,turnId,commandId} : {state,turnId,commandId,reason:"unavailable"} };
    observation.originalControl = originalControl();
    const { owner, value } = fixture(observation);
    expect(directChatOperationBlocked(value)).toBe(true);
    expect(directChatStopTarget(value)).toEqual({conversationId,turnId});
    owner.setDraft("New task"); owner.setSettings({model:"different",effort:"high"}); owner.setParallelEnabled(true);
    expect(owner.snapshot()).toMatchObject({settings:{model:null,effort:null},parallelEnabled:false});
  });

  it("can stop a known original operation with no readable conversation and preserves its refresh scope", async () => {
    // Native control attachment retains its exact provider without a body.
    const observation = view();
    observation.history = {state:"recoveryRequired",reason:"invalidContent"};
    observation.latest = {state:"recoveryRequired",reason:"unavailable"};
    observation.active = {state:"held",request:{commandId,turnId,state:"recoveryRequired",reason:"unavailable"}};
    observation.originalControl = originalControl();
    const { owner, api, value } = fixture(observation);
    owner.setProvider("claude"); owner.setDraft("Do not send"); await owner.send(); await owner.stop(); await owner.refresh();
    expect(owner.snapshot().value).toMatchObject({...value,viewState:{...observation,originalControl:{...originalControl(),stopRequested:true}}}); expect(owner.snapshot().provider).toBe("codex");
    expect(api.stop).toHaveBeenCalledExactlyOnceWith({projectId,conversationId,turnId});
    expect(api.status).toHaveBeenCalledExactlyOnceWith({...scope,provider:"codex"});
    expect(api.prepare).not.toHaveBeenCalled(); expect(api.send).not.toHaveBeenCalled();
  });

  it("does not infer an original Stop target or settlement from a visible completed turn", async () => {
    const observation = view(); observation.active = {state:"recoveryRequired",reason:"unavailable"};
    const { owner, api, value } = fixture(observation); value.conversation!.turns = [turn()];
    owner.setDraft("Blocked"); await owner.send(); await owner.stop();
    expect(directChatOperationBlocked(value)).toBe(true); expect(directChatStopTarget(value)).toBeUndefined();
    expect(api.stop).not.toHaveBeenCalled(); expect(api.send).not.toHaveBeenCalled();
  });

  it.each(["redacted", "recoveryRequired"] as const)("does not settle a pending request from its page when the exact receipt is %s", async state => {
    const { owner, api } = fixture(); owner.setDraft("Original task"); await owner.send();
    const original = api.send.mock.calls[0][0], value = status(), observation = view();
    value.viewState = observation;
    value.conversation!.turns = [turn({commandId:original.commandId, requestedSettings:original.settings})];
    observation.requested = state === "redacted" ? {state,turnId,commandId:original.commandId}
      : {state,turnId,commandId:original.commandId,reason:"unavailable"};
    api.status.mockResolvedValue(value); await owner.refresh(); await owner.send();
    expect(owner.snapshot()).toMatchObject({uncertain:true,pending:{commandId:original.commandId},draft:"Original task"});
    expect(api.send).toHaveBeenCalledTimes(1); expect(api.prepare).toHaveBeenCalledTimes(1);
  });

  it("does not replace authoritative recovery with a prior loaded page during a lost send", async () => {
    const { owner, api } = fixture(); owner.setDraft("Original task"); await owner.send();
    const observation = view(); observation.provider = null;
    observation.history = {state:"recoveryRequired",reason:"unavailable"}; observation.latest = {state:"recoveryRequired",reason:"unavailable"};
    observation.active = {state:"recoveryRequired",reason:"unavailable"};
    const recovery = {...status(),conversation:null,viewState:observation};
    api.status.mockResolvedValue(recovery); await owner.refresh();
    expect(owner.snapshot().value).toBe(recovery); expect(owner.snapshot().pending).not.toBeNull();
    expect(owner.snapshot().uncertain).toBe(true); expect(api.send).toHaveBeenCalledTimes(1);
  });

  it("recovers an exact original receipt outside the loaded page without resending", async () => {
    const { owner, api } = fixture(); owner.setDraft("Original task"); await owner.send();
    const original = api.send.mock.calls[0][0], observation = view(), value = status();
    observation.requested = {state:"available",turnId,commandId:original.commandId,
      turn:turn({commandId:original.commandId,requestedSettings:original.settings})}; value.viewState = observation;
    api.status.mockResolvedValue(value); owner.setDraft("Later draft"); await owner.refresh();
    expect(owner.snapshot()).toMatchObject({pending:null,uncertain:false,draft:"Later draft"});
    expect(api.send).toHaveBeenCalledTimes(1); expect(value.conversation!.turns).toEqual([]);
  });

  it.each(["foreign-scope", "nil-id", "missing-active", "wrong-provider", "conflicting-turn"])("rejects %s while retaining the prior observation", kind => {
    const { owner, value } = fixture(), bad = status(), observation = view(); bad.viewState = observation;
    if(kind === "foreign-scope") { observation.projectId = commandId; bad.conversation!.projectId = commandId; }
    if(kind === "nil-id") observation.conversationId = "00000000-0000-0000-0000-000000000000";
    if(kind === "missing-active") delete (observation as Partial<ArchivedOperationView>).active;
    if(kind === "wrong-provider") observation.provider = "claude";
    if(kind === "conflicting-turn") {
      observation.active = {state:"held",request:{commandId,turnId,state:"redacted"}};
      observation.latest = {state:"available",turn:turn({id:projectId})};
    }
    expect(() => owner.adopt(bad)).toThrow(); expect(owner.snapshot().value).toBe(value);
  });
});
