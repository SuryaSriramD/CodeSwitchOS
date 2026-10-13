import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SupportPanel, type SupportApi, type SupportPreview } from "./SupportPanel";

import { createHash, webcrypto } from "node:crypto";
function report(id="12345678-1234-4123-8123-123456789abc"):SupportPreview {
 const content=JSON.stringify({format:"codeswitch.support",version:1,reportId:id,inclusions:[],omissions:["private content"],delivery:{localOnly:true,automaticUpload:false}});
 return {reportId:id,content,sha256:createHash("sha256").update(content).digest("hex"),byteLength:new TextEncoder().encode(content).length,phase:"preview"};
}
const preview=report();
function deferred<T>(){let resolve!:(value:T)=>void;let reject!:(reason:unknown)=>void;const promise=new Promise<T>((r,j)=>{resolve=r;reject=j;});return {promise,resolve,reject};}
beforeEach(()=>vi.stubGlobal("crypto",webcrypto));afterEach(()=>{cleanup();vi.unstubAllGlobals();});
function api(): SupportApi { return {
  preview: vi.fn().mockResolvedValue(preview),
  save: vi.fn().mockResolvedValue({ reportId: preview.reportId, phase: "saved", fileName: "report.json", detail: null }),
  inspect: vi.fn().mockResolvedValue({ reportId: preview.reportId, phase: "saved", fileName: "report.json", detail: null }),
}; }
describe("SupportPanel", () => {
  it("does no collection on mount and saves only the exact reviewed native handle", async () => {
    const a=api(); render(<SupportPanel api={a} />);
    expect(a.preview).not.toHaveBeenCalled(); expect(a.save).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Preview support report" }));
    expect(await screen.findByText(preview.content)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Save reviewed report…" }));
    expect(await screen.findByText("Saved report.json.")).toBeTruthy();
    expect(a.save).toHaveBeenCalledWith({reportId:preview.reportId,sha256:preview.sha256});
    fireEvent.click(screen.getByRole("button", { name: "Save reviewed report…" }));
    expect(a.save).toHaveBeenCalledTimes(1);
  });
  it("recovers a lost reply with original status reads and no second save", async () => {
    const a=api(); a.save=vi.fn().mockRejectedValue(new Error("secret raw error")); render(<SupportPanel api={a} />);
    fireEvent.click(screen.getByRole("button", { name: "Preview support report" }));
    await screen.findByText(preview.content);
    fireEvent.click(screen.getByRole("button", { name: "Save reviewed report…" }));
    await screen.findByRole("alert"); expect(screen.queryByText("secret raw error")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Check save status" }));
    await screen.findByText("Saved report.json.");
    expect(a.inspect).toHaveBeenCalledWith(preview.reportId); expect(a.save).toHaveBeenCalledTimes(1);
  });
  it("never accepts a status belonging to another report", async () => {
    const a=api(); a.inspect=vi.fn().mockResolvedValue({reportId:"other",phase:"saved",fileName:"wrong.json",detail:null});
    render(<SupportPanel api={a} />); fireEvent.click(screen.getByRole("button", {name:"Preview support report"}));
    await screen.findByText(preview.content); fireEvent.click(screen.getByRole("button",{name:"Check save status"}));
    await screen.findByRole("alert"); expect(screen.queryByText("Saved wrong.json.")).toBeNull();
  });
  it("bounds repeated clicks while the preview is loading", async () => {
    const a=api(); let resolve!: (v:SupportPreview)=>void;
    a.preview=vi.fn(()=>new Promise<SupportPreview>(r=>{resolve=r;})); render(<SupportPanel api={a} />);
    const button=screen.getByRole("button",{name:"Preview support report"}); fireEvent.click(button); fireEvent.click(button);
    expect(a.preview).toHaveBeenCalledTimes(1); resolve(preview);
    await waitFor(()=>expect(screen.getByText(preview.content)).toBeTruthy());
  });
 it("keeps status independent while the original save reply remains pending",async()=>{
  const a=api(),pending=deferred<Awaited<ReturnType<SupportApi["save"]>>>();a.save=vi.fn(()=>pending.promise);render(<SupportPanel api={a}/>);
  fireEvent.click(screen.getByRole("button",{name:"Preview support report"}));await screen.findByText(preview.content);fireEvent.click(screen.getByRole("button",{name:"Save reviewed report…"}));
  fireEvent.click(screen.getByRole("button",{name:"Check save status"}));await screen.findByText("Saved report.json.");expect(a.inspect).toHaveBeenCalledWith(preview.reportId);expect(a.save).toHaveBeenCalledTimes(1);
  pending.resolve({reportId:preview.reportId,phase:"choosingDestination",fileName:null,detail:null});await waitFor(()=>expect(screen.getByText("Saved report.json.")).toBeTruthy());
 });
 it("preserves the original ports across API replacement, unmount and remount",async()=>{
  const a=api(),pending=deferred<Awaited<ReturnType<SupportApi["save"]>>>();a.save=vi.fn(()=>pending.promise);const ui=render(<SupportPanel api={a}/>);
  fireEvent.click(screen.getByRole("button",{name:"Preview support report"}));await screen.findByText(preview.content);fireEvent.click(screen.getByRole("button",{name:"Save reviewed report…"}));
  const other=api();ui.rerender(<SupportPanel api={other}/>);ui.unmount();render(<SupportPanel api={other}/>);fireEvent.click(screen.getByRole("button",{name:"Check save status"}));await screen.findByText("Saved report.json.");expect(a.inspect).toHaveBeenCalledWith(preview.reportId);expect(other.inspect).not.toHaveBeenCalled();expect(other.save).not.toHaveBeenCalled();
  pending.resolve({reportId:preview.reportId,phase:"saved",fileName:"report.json",detail:null});
 });
 it("rejects saving an old preview after method replacement",async()=>{
  const a=api(),ui=render(<SupportPanel api={a}/>);fireEvent.click(screen.getByRole("button",{name:"Preview support report"}));await screen.findByText(preview.content);
  const old=a.save;a.save=vi.fn();ui.rerender(<SupportPanel api={a}/>);fireEvent.click(screen.getByRole("button",{name:"Save reviewed report…"}));expect(old).not.toHaveBeenCalled();expect(a.save).not.toHaveBeenCalled();
 });
 it("does not accept altered digest, mismatched length or oversized preview content",async()=>{
  for(const bad of [{...preview,sha256:"0".repeat(64)},{...preview,byteLength:1},{...preview,content:"x".repeat(32769),byteLength:32769}]){
   const a=api();a.preview=vi.fn().mockResolvedValue(bad);const ui=render(<SupportPanel api={a}/>);fireEvent.click(screen.getByRole("button",{name:"Preview support report"}));await screen.findByRole("alert");expect(screen.queryByRole("button",{name:"Save reviewed report…"})).toBeNull();expect(a.save).not.toHaveBeenCalled();ui.unmount();
  }
 });
 it("keeps uncertain original recovery instead of starting or forgetting another report",async()=>{
  const a=api();a.save=vi.fn().mockResolvedValue({reportId:preview.reportId,phase:"uncertain",fileName:null,detail:"raw secret error"});render(<SupportPanel api={a}/>);
  fireEvent.click(screen.getByRole("button",{name:"Preview support report"}));await screen.findByText(preview.content);fireEvent.click(screen.getByRole("button",{name:"Save reviewed report…"}));await screen.findByText(/save outcome is uncertain/);
  fireEvent.click(screen.getByRole("button",{name:"Create new preview"}));expect(a.preview).toHaveBeenCalledTimes(1);expect(screen.queryByRole("button",{name:"Close report"})).toBeNull();expect(screen.queryByText("raw secret error")).toBeNull();
 });
 it("a late old save reply cannot replace a new explicitly reviewed report after known completion",async()=>{
  const a=api(),pending=deferred<Awaited<ReturnType<SupportApi["save"]>>>();a.save=vi.fn(()=>pending.promise);render(<SupportPanel api={a}/>);fireEvent.click(screen.getByRole("button",{name:"Preview support report"}));await screen.findByText(preview.content);fireEvent.click(screen.getByRole("button",{name:"Save reviewed report…"}));fireEvent.click(screen.getByRole("button",{name:"Check save status"}));await screen.findByText("Saved report.json.");
  const next=report("12345678-1234-4123-8123-123456789abd");vi.mocked(a.preview).mockResolvedValueOnce(next);fireEvent.click(screen.getByRole("button",{name:"Create new preview"}));await screen.findByText(next.content);
  await act(async()=>pending.resolve({reportId:preview.reportId,phase:"uncertain",fileName:null,detail:null}));expect(screen.getByText(next.content)).toBeTruthy();expect(screen.queryByText(/save outcome is uncertain/)).toBeNull();
 });

 it("a late original rejection cannot label a new explicitly reviewed report as failed",async()=>{
  const a=api(),pending=deferred<Awaited<ReturnType<SupportApi["save"]>>>();a.save=vi.fn(()=>pending.promise);render(<SupportPanel api={a}/>);
  fireEvent.click(screen.getByRole("button",{name:"Preview support report"}));await screen.findByText(preview.content);fireEvent.click(screen.getByRole("button",{name:"Save reviewed report…"}));fireEvent.click(screen.getByRole("button",{name:"Check save status"}));await screen.findByText("Saved report.json.");
  const next=report("12345678-1234-4123-8123-123456789abe");vi.mocked(a.preview).mockResolvedValueOnce(next);fireEvent.click(screen.getByRole("button",{name:"Create new preview"}));await screen.findByText(next.content);
  await act(async()=>pending.reject(Error("late original transport failure")));expect(screen.getByText(next.content)).toBeTruthy();expect(screen.queryByRole("alert")).toBeNull();expect(screen.queryByText(/save outcome is uncertain/)).toBeNull();expect(a.save).toHaveBeenCalledTimes(1);
 });

});
