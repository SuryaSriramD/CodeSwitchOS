import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { SkillSaveHistoryPage, SkillSaveReceipt, SkillSaveRequest } from "@codeswitchos/shared";
import { SkillSaveHistory } from "./SkillSaveHistory";
import { createSkillsHubApi } from "./skills-hub-api";
import { acceptHistoryReceipt, validateSkillSaveHistory } from "./skills-save-history";
import { apiFixture, deferred, id, projectId, projectRevision, page as skillsPage, saveView } from "./skills-hub-test-fixtures";
const props = {projectId, projectRevision};
function request(): SkillSaveRequest { return {saveRequestId:id(444),scope:{expectedProjectId:projectId,expectedProjectRevision:projectRevision},reference:skillsPage(true).items[0].reference,expectedRegistryRevision:1}; }
function receipt(): SkillSaveReceipt { return saveView(request()).receipt!; }
function page(): SkillSaveHistoryPage { return {projectId,throughSequence:"30",nextCursor:null,entries:[{eventSequence:"12",receipt:receipt(),unavailable:false}],complete:false,executionAvailable:false}; }
async function open(api: ReturnType<typeof apiFixture>) {
  api.getSkillSaveHistory.mockResolvedValueOnce(page());
  fireEvent.click(screen.getByRole("button",{name:"Read save history"}));
  await screen.findByRole("button",{name:new RegExp(id(444))});
  fireEvent.click(screen.getByRole("button",{name:new RegExp(id(444))}));
}
describe("read-only Skills save history", () => {
  it("a fresh renderer discovers the stored original and only inspects that request", async () => {
    const api=apiFixture();render(<SkillSaveHistory api={api} {...props}/>);await open(api);
    api.inspectSkillSaveHistory.mockResolvedValue(receipt());
    fireEvent.click(screen.getByRole("button",{name:"Check this save"}));
    await waitFor(()=>expect(api.inspectSkillSaveHistory).toHaveBeenCalledWith(request()));
    expect(api.saveSkillBundle).not.toHaveBeenCalled();expect(api.inspectSkillBundleSave).not.toHaveBeenCalled();
    expect(screen.getByLabelText("Selected historical save")).toHaveTextContent("Saved chosen-skill.json");
    expect(screen.getByText(/does not verify the current exported file/)).toBeInTheDocument();
  });
  it("missing and damaged receipts stay unavailable without a replacement save",async()=>{
    const api=apiFixture();render(<SkillSaveHistory api={api} {...props}/>);await open(api);
    api.inspectSkillSaveHistory.mockResolvedValue(null);fireEvent.click(screen.getByRole("button",{name:"Check this save"}));
    await screen.findByText(/original save receipt is unavailable/);expect(api.saveSkillBundle).not.toHaveBeenCalled();
    api.getSkillSaveHistory.mockResolvedValue({...page(),entries:[{eventSequence:"12",receipt:null,unavailable:true}]});
    fireEvent.click(screen.getByRole("button",{name:"Read save history"}));await screen.findByText("Saved record 12 is unavailable.");
    expect(screen.queryByRole("button",{name:"Check this save"})).not.toBeInTheDocument();
  });
  it("empty examined pages continue with the exact frozen cursor and replace the bounded page",async()=>{
    const api=apiFixture();const next={projectId,afterSequence:"8",throughSequence:"30"};
    api.getSkillSaveHistory.mockResolvedValueOnce({...page(),entries:[],nextCursor:next}).mockResolvedValueOnce(page());
    render(<SkillSaveHistory api={api} {...props}/>);fireEvent.click(screen.getByRole("button",{name:"Read save history"}));
    await screen.findByText("No save receipt on this page.");fireEvent.click(screen.getByRole("button",{name:"Next save history page"}));
    await screen.findByRole("button",{name:new RegExp(id(444))});expect(api.getSkillSaveHistory.mock.calls[1][0]).toEqual({projectId,cursor:next});
    expect(api.getSkillSaveHistory).toHaveBeenCalledTimes(2);expect(screen.getByText(/empty page does not prove/)).toBeInTheDocument();
  });
  it("rejects late prior-project responses including an A to B to A round trip",async()=>{
    const api=apiFixture(),pending=deferred<SkillSaveHistoryPage>();api.getSkillSaveHistory.mockReturnValue(pending.promise);
    const view=render(<SkillSaveHistory api={api} {...props}/>);fireEvent.click(screen.getByRole("button",{name:"Read save history"}));
    view.rerender(<SkillSaveHistory api={api} projectId={id(9)} projectRevision={9}/>);
    view.rerender(<SkillSaveHistory api={api} {...props}/>);await act(async()=>pending.resolve(page()));
    expect(screen.queryByRole("button",{name:new RegExp(id(444))})).not.toBeInTheDocument();expect(screen.getByRole("button",{name:"Read save history"})).toBeEnabled();
  });
  it("late exact status cannot repopulate an invalidated selected project",async()=>{
    const api=apiFixture(),pending=deferred<SkillSaveReceipt|null>();const view=render(<SkillSaveHistory api={api} {...props}/>);await open(api);
    api.inspectSkillSaveHistory.mockReturnValue(pending.promise);fireEvent.click(screen.getByRole("button",{name:"Check this save"}));
    view.rerender(<SkillSaveHistory api={api} projectId={id(9)} projectRevision={9}/>);await act(async()=>pending.resolve(receipt()));
    expect(screen.queryByLabelText("Selected historical save")).not.toBeInTheDocument();expect(api.saveSkillBundle).not.toHaveBeenCalled();
  });
  it("browser preview and no-project views issue no discovery calls",()=>{
    const api={...apiFixture(),transport:"browser-preview" as const};const view=render(<SkillSaveHistory api={api} {...props}/>);
    expect(screen.getByRole("button",{name:"Read save history"})).toBeDisabled();
    view.rerender(<SkillSaveHistory api={{...api,transport:"native"}} projectId={null} projectRevision={0}/>);
    expect(screen.getByRole("button",{name:"Read save history"})).toBeDisabled();expect(api.getSkillSaveHistory).not.toHaveBeenCalled();
  });
  it("rejects foreign receipt scope, impossible cursors and unsupported completeness",()=>{
    const q={projectId,cursor:null};
    for(const bad of [ {...page(),complete:true}, {...page(),nextCursor:{projectId,afterSequence:"0",throughSequence:"30"}}, {...page(),throughSequence:"030"}, {...page(),entries:[{...page().entries[0],receipt:{...receipt(),request:{...request(),scope:{...request().scope,expectedProjectId:id(9)}}}}]}]){
      expect(()=>validateSkillSaveHistory(bad,q)).toThrow();
    }
  });
  it("does not relabel immutable original content on a higher status revision",()=>{
    const current={...receipt(),stage:"writeClaimed" as const,receiptRevision:2,writtenBytes:0};
    expect(()=>acceptHistoryReceipt({...receipt(),contentHash:"e".repeat(64)},current)).toThrow();
    expect(()=>acceptHistoryReceipt({...receipt(),fileName:"different.json"},current)).toThrow();
    expect(acceptHistoryReceipt(receipt(),current)).toEqual(receipt());
    const cancelled=saveView(request(),"cancelled").receipt!;
    expect(()=>acceptHistoryReceipt(receipt(),cancelled)).toThrow();
    expect(acceptHistoryReceipt(cancelled,cancelled)).toEqual(cancelled);
  });
  it("invalidates displayed history when a read method changes on the same API object",async()=>{
    const api=apiFixture();const view=render(<SkillSaveHistory api={api} {...props}/>);await open(api);
    const original=api.inspectSkillSaveHistory;
    api.inspectSkillSaveHistory=apiFixture().inspectSkillSaveHistory;view.rerender(<SkillSaveHistory api={api} {...props}/>);
    expect(screen.queryByLabelText("Selected historical save")).not.toBeInTheDocument();
    api.inspectSkillSaveHistory=original;view.rerender(<SkillSaveHistory api={api} {...props}/>);
    expect(screen.queryByRole("button",{name:new RegExp(id(444))})).not.toBeInTheDocument();
  });
  it("an observed read-method away/back cannot adopt an earlier pending page",async()=>{
    const api=apiFixture(),pending=deferred<SkillSaveHistoryPage>();api.getSkillSaveHistory.mockReturnValue(pending.promise);
    const original=api.getSkillSaveHistory;const view=render(<SkillSaveHistory api={api} {...props}/>);
    fireEvent.click(screen.getByRole("button",{name:"Read save history"}));
    api.getSkillSaveHistory=apiFixture().getSkillSaveHistory;view.rerender(<SkillSaveHistory api={api} {...props}/>);
    api.getSkillSaveHistory=original;view.rerender(<SkillSaveHistory api={api} {...props}/>);
    await act(async()=>pending.resolve(page()));expect(screen.queryByRole("button",{name:new RegExp(id(444))})).not.toBeInTheDocument();
    expect(screen.getByRole("button",{name:"Read save history"})).toBeEnabled();
  });
  it("API calls are explicit read commands and never save",async()=>{
    const invoke=vi.fn().mockResolvedValue(null),api=createSkillsHubApi(invoke);
    await api.getSkillSaveHistory({projectId,cursor:null});await api.inspectSkillSaveHistory(request());
    expect(invoke.mock.calls).toEqual([["get_skill_save_history",{request:{projectId,cursor:null}}],["inspect_skill_save_history",{request:request()}]]);
  });
});
