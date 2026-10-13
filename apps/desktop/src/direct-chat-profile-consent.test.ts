import { createElement } from "react";
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { DirectConversation } from "./DirectConversation";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DirectChatApi, DirectChatStatus } from "./direct-chat-api";
import { directChatOwner } from "./direct-chat-owner";
import { originalProfileAuthorization, profileAuthorizationRequest, type OriginalProfileAuthorization } from "./direct-chat-profile-consent";
afterEach(cleanup);
const ids = Array.from({length:6},(_,i)=>`00000000-0000-4000-8000-${String(i+1).padStart(12,"0")}`);
function status(): DirectChatStatus {
  const [projectId,conversationId,turnId,originalCommandId,id,policyProfileId] = ids;
  return {runtimeAvailable:true,signedIn:true,runtimeVersion:"0.153.4",error:null,conversations:[],conversation:null,provider:"codex",
    viewState:{version:2,projectId,conversationId,provider:"codex",active:{state:"held",request:{commandId:originalCommandId,turnId,state:"recoveryRequired",reason:"unavailable"}},
      originalControl:{commandId:originalCommandId,turnId,stopRequested:false,canRequestStop:true,canReply:false},latest:{state:"recoveryRequired",reason:"unavailable"},requested:null,history:{state:"recoveryRequired",reason:"unavailable"}},
    originalProfileAuthorization:{version:1,projectId,conversationId,turnId,originalCommandId,state:"pending",replyCommandId:null,decision:null,
      preview:{id,projectId,projectName:"Project",workingCopyId:"original",provider:"codex",accountLabel:"Account",accountFingerprint:"a".repeat(64),runtimeVersion:"0.153.4",runtimeSha256:"b".repeat(64),policyProfileId,policyRevision:1,
        projectLimits:{maxActiveAttempts:1,maxTotalAttempts:10},accountLimits:{maxActiveAttempts:1,maxTotalAttempts:20},allowUnattended:false}}};
}
function fixture() {
  const value = status();
  const api: DirectChatApi = {status:vi.fn(async()=>structuredClone(value)),prepare:vi.fn(),send:vi.fn(),stop:vi.fn(async()=>{const out=structuredClone(value);if(out.viewState?.version===2)out.viewState.originalControl!.stopRequested=true;return out;}),reply:vi.fn()};
  const owner = directChatOwner(api,{projectId:ids[0],conversationId:ids[1]}); owner.adopt(value);
  return {value,api,owner};
}
const approve = {kind:"approval",decision:"approveOnce"} as const;
function ack(request: Parameters<NonNullable<DirectChatApi["reply"]>>[0], state: OriginalProfileAuthorization["state"] = "queued") {
  const value = status(); value.originalProfileAuthorization = {...value.originalProfileAuthorization!,state,replyCommandId:request.commandId,decision:"approveOnce"}; return value;
}
describe("original native profile consent",()=>{
  it("validates only exact native active tuple and retains finite preview",()=>{
    const value=status(), original=originalProfileAuthorization(value)!;
    expect(profileAuthorizationRequest(original).text).toContain("1 active, 10 total");
    for(const mutate of [(c:OriginalProfileAuthorization)=>{c.turnId=ids[5];},(c:OriginalProfileAuthorization)=>{c.originalCommandId=ids[5];},(c:OriginalProfileAuthorization)=>{c.preview.projectLimits.maxTotalAttempts=Infinity;},(c:OriginalProfileAuthorization)=>{c.preview.accountFingerprint="";}]){
      const crossed=structuredClone(value);mutate(crossed.originalProfileAuthorization!);expect(()=>originalProfileAuthorization(crossed)).toThrow();
    }
  });
  it("retains original answer command after lost reply and rejects changed decision",async()=>{
    const f=fixture();vi.mocked(f.api.reply!).mockRejectedValueOnce(Error("lost")).mockImplementationOnce(async r=>ack(r));
    await f.owner.replyProfileAuthorization(approve);
    await f.owner.replyProfileAuthorization({kind:"approval",decision:"decline"});expect(f.api.reply).toHaveBeenCalledTimes(1);
    await f.owner.replyProfileAuthorization(approve);expect(f.api.reply).toHaveBeenCalledTimes(2);
    expect(vi.mocked(f.api.reply!).mock.calls[1][0]).toEqual(vi.mocked(f.api.reply!).mock.calls[0][0]);
    expect(f.api.send).not.toHaveBeenCalled();expect(f.api.prepare).not.toHaveBeenCalled();
  });
  it("status and Stop remain available while exact answer promise is pending",async()=>{
    const f=fixture();let resolve!:(s:DirectChatStatus)=>void;
    vi.mocked(f.api.reply!).mockImplementation(r=>new Promise(done=>{resolve=done;vi.mocked(f.api.status).mockResolvedValue(ack(r,"applied"));}));
    const pending=f.owner.replyProfileAuthorization(approve);
    await f.owner.refresh();expect(f.api.status).toHaveBeenCalledTimes(1);expect(f.owner.snapshot().value?.originalProfileAuthorization?.state).toBe("applied");
    await f.owner.stop();expect(f.api.stop).toHaveBeenCalledWith({projectId:ids[0],conversationId:ids[1],turnId:ids[2]});
    resolve(ack(vi.mocked(f.api.reply!).mock.calls[0][0],"queued"));await pending;expect(f.api.reply).toHaveBeenCalledTimes(1);expect(f.owner.snapshot().value?.originalProfileAuthorization?.state).toBe("applied");
  });
  it("original status and Stop keep frozen ports after source replacement",async()=>{
    const f=fixture(), oldStatus=f.api.status, oldStop=f.api.stop;
    let resolve!:(s:DirectChatStatus)=>void;
    vi.mocked(f.api.reply!).mockImplementation(r=>new Promise(done=>{resolve=done;vi.mocked(oldStatus).mockResolvedValue(ack(r,"applied"));}));
    const pending=f.owner.replyProfileAuthorization(approve);
    f.api.status=vi.fn();f.api.stop=vi.fn();f.api.reply=vi.fn();
    await f.owner.refresh();expect(oldStatus).toHaveBeenCalledTimes(1);expect(f.api.status).not.toHaveBeenCalled();
    await f.owner.stop();expect(oldStop).toHaveBeenCalledTimes(1);expect(f.api.stop).not.toHaveBeenCalled();
    const native=status();native.originalProfileAuthorization={...native.originalProfileAuthorization!,state:"queued",replyCommandId:f.owner.snapshot().value!.originalProfileAuthorization!.replyCommandId,decision:"approveOnce"};
    resolve(native);await pending;expect(f.owner.snapshot().value?.originalProfileAuthorization?.state).toBe("applied");
  });
  it("freezes native preview bytes before presenting or answering",async()=>{
    const f=fixture();f.value.originalProfileAuthorization!.preview.projectLimits.maxTotalAttempts=999;
    expect(f.owner.snapshot().value?.originalProfileAuthorization?.preview.projectLimits.maxTotalAttempts).toBe(10);
    vi.mocked(f.api.reply!).mockImplementation(async r=>ack(r));await f.owner.replyProfileAuthorization(approve);
    expect(f.api.reply).toHaveBeenCalledTimes(1);
  });
  it("method replacement and stopped current owner refuse a new positive answer",async()=>{
    const f=fixture(), replacement=vi.fn();f.api.reply=replacement;
    await f.owner.replyProfileAuthorization(approve);expect(replacement).not.toHaveBeenCalled();
    const other=fixture(), stopped=status();if(stopped.viewState?.version===2)stopped.viewState.originalControl!.stopRequested=true;other.owner.adopt(stopped);
    await other.owner.replyProfileAuthorization(approve);expect(other.api.reply).not.toHaveBeenCalled();
  });
  it("an archived generic provider request still cannot be replied to",async()=>{
    const f=fixture();await f.owner.reply(ids[2],ids[4],approve);expect(f.api.reply).not.toHaveBeenCalled();
    await f.owner.replyProfileAuthorization({kind:"questions",answers:{yes:"yes"}});expect(f.api.reply).not.toHaveBeenCalled();
  });
  it("a crossed acknowledgment cannot replace original consent",async()=>{
    const f=fixture();vi.mocked(f.api.reply!).mockImplementation(async r=>{const out=ack(r);out.originalProfileAuthorization!.replyCommandId=ids[5];return out;});
    await f.owner.replyProfileAuthorization(approve);expect(f.owner.snapshot().value?.originalProfileAuthorization?.state).toBe("pending");expect(f.owner.snapshot().error).toContain("interrupted");
  });
});

describe("provider profile decision card",()=>{
  it.each(["codex","claude"] as const)("renders exact %s consent separately from usage and retains the original answer",async provider=>{
    const value=status();value.provider=provider;if(value.viewState?.version===2)value.viewState.provider=provider;
    value.originalProfileAuthorization!.preview.provider=provider;
    const api:DirectChatApi={status:vi.fn(async()=>structuredClone(value)),prepare:vi.fn(),send:vi.fn(),stop:vi.fn(),reply:vi.fn(async request=>{
      const response=structuredClone(value);response.originalProfileAuthorization={...response.originalProfileAuthorization!,state:"queued",replyCommandId:request.commandId,decision:"approveOnce"};return response;
    })};
    render(createElement(DirectConversation,{api,project:{id:ids[0],name:"Project",rootPath:"/unused"},conversationId:ids[1],onConversationCreated:vi.fn(),onCatalog:vi.fn(),onChooseProject:vi.fn()}));
    const button=await screen.findByRole("button",{name:"Authorize this provider profile"});
    expect(screen.getByText(/Project attempts: 1 active, 10 total/)).toHaveTextContent("Runtime SHA-256: "+"b".repeat(64));
    expect(screen.queryByRole("button",{name:"Approve this turn"})).not.toBeInTheDocument();
    await userEvent.click(button);
    await screen.findByText("Your provider decision is being applied to this message.");
    expect(api.reply).toHaveBeenCalledExactlyOnceWith({projectId:ids[0],conversationId:ids[1],turnId:ids[2],requestId:ids[4],commandId:expect.any(String),response:approve});
    expect(api.prepare).not.toHaveBeenCalled();expect(api.send).not.toHaveBeenCalled();
  });
});
