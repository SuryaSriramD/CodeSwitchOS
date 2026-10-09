import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { SkillSaveReceipt, SkillSaveView } from "@codeswitchos/shared";
import { SkillsHub } from "./SkillsHub";
import { skillsOwner } from "./skills-hub-owner";
import { apiFixture, deferred, id, page, projectId, projectRevision, saveView } from "./skills-hub-test-fixtures";
const props = { projectId, projectRevision, projectName: "Original project" };
async function begin(api: ReturnType<typeof apiFixture>) {
  api.getSkills.mockResolvedValue(page(true));
  fireEvent.click(screen.getByRole("button", { name: "Refresh saved skills" }));
  await waitFor(() => expect(screen.getByRole("button", { name: "Refresh saved skills" })).toBeEnabled());
  fireEvent.click(screen.getByRole("button", { name: "fixture/complete 1" }));
  fireEvent.click(screen.getByRole("button", { name: "Save complete portable bundle" }));
  await waitFor(() => expect(api.saveSkillBundle).toHaveBeenCalledTimes(1));
  return api.saveSkillBundle.mock.calls[0][0];
}
describe("original durable Skills save", () => {
  it("keeps lost start identity across remount/navigation and only checks that receipt", async () => {
    const api = apiFixture(); api.saveSkillBundle.mockRejectedValue(new Error("lost response"));
    const first = render(<SkillsHub api={api} {...props}/>); const request = await begin(api);
    await screen.findByText("lost response"); first.unmount();
    render(<SkillsHub api={api} projectId={id(9)} projectRevision={9} projectName="Later project"/>);
    expect(api.saveSkillBundle).toHaveBeenCalledTimes(1); expect(api.inspectSkillBundleSave).not.toHaveBeenCalled();
    api.inspectSkillBundleSave.mockResolvedValue(saveView(request));
    fireEvent.click(screen.getByRole("button", {name:"Check original save"}));
    await screen.findByText(/Saved chosen-skill.json/);
    expect(api.inspectSkillBundleSave).toHaveBeenCalledWith(request);
    expect(screen.getByText(/Saved chosen-skill.json/)).toHaveTextContent("Original project");
    expect(api.saveSkillBundle).toHaveBeenCalledTimes(1); expect(skillsOwner(api).saving).toBeNull();
  });
  it("late save reply cannot overwrite a recovered exact terminal receipt", async () => {
    const api = apiFixture(); const pending = deferred<SkillSaveView>(); api.saveSkillBundle.mockReturnValue(pending.promise);
    render(<SkillsHub api={api} {...props}/>); const request = await begin(api);
    api.inspectSkillBundleSave.mockResolvedValue(saveView(request, "saved", "original.json"));
    fireEvent.click(screen.getByRole("button",{name:"Check original save"})); await screen.findByText(/Saved original.json/);
    await act(async () => pending.resolve(saveView(request, "cancelled")));
    expect(screen.getByText(/Saved original.json/)).toBeInTheDocument(); expect(screen.queryByText(/Save cancelled/)).not.toBeInTheDocument();
  });
  it("missing status keeps the fixed original and never authorizes a second chooser", async () => {
    const api = apiFixture(); api.saveSkillBundle.mockRejectedValue(new Error("unknown")); render(<SkillsHub api={api} {...props}/>);
    const request = await begin(api); await screen.findByText("unknown");
    fireEvent.click(screen.getByRole("button",{name:"Check original save"}));
    await screen.findByText(/No saved receipt is available/);
    expect(skillsOwner(api).saving?.request).toEqual(request); expect(screen.getByRole("button",{name:"Save complete portable bundle"})).toBeDisabled();
    expect(api.saveSkillBundle).toHaveBeenCalledTimes(1);
  });
  it("rejects a foreign original without discarding the unresolved request", async () => {
    const api = apiFixture(); api.saveSkillBundle.mockRejectedValue(new Error("unknown")); render(<SkillsHub api={api} {...props}/>);
    const request = await begin(api); await screen.findByText("unknown");
    api.inspectSkillBundleSave.mockResolvedValue(saveView({...request,saveRequestId:id(99)}));
    fireEvent.click(screen.getByRole("button",{name:"Check original save"}));
    await screen.findByText(/Skills response is invalid/); expect(skillsOwner(api).saving?.request).toEqual(request);expect(skillsOwner(api).saved).toBeNull();
  });
  it("never regresses an authenticated result to an older prepared observation", async () => {
    const api=apiFixture();api.saveSkillBundle.mockRejectedValue(new Error("unknown"));render(<SkillsHub api={api} {...props}/>);
    const request=await begin(api);await screen.findByText("unknown");const value=saveView(request);
    const recovery:SkillSaveView={...value,activity:"recoveryRequired",receipt:{...value.receipt!,stage:"recoveryRequired",writtenBytes:23}};
    api.inspectSkillBundleSave.mockResolvedValueOnce(recovery);fireEvent.click(screen.getByRole("button",{name:"Check original save"}));
    await screen.findByText(/A file may remain/);
    api.inspectSkillBundleSave.mockResolvedValueOnce({...value,activity:"chooser",receipt:{...value.receipt!,stage:"prepared",receiptRevision:1,fileName:null,writtenBytes:0}});
    fireEvent.click(screen.getByRole("button",{name:"Check original save"}));await waitFor(()=>expect(api.inspectSkillBundleSave).toHaveBeenCalledTimes(2));
    expect(skillsOwner(api).saving?.view?.receipt?.stage).toBe("recoveryRequired");expect(api.saveSkillBundle).toHaveBeenCalledTimes(1);
  });
  it("known cancellation closes only that original and the next explicit Save uses a new UUID", async () => {
    const api=apiFixture();api.saveSkillBundle.mockImplementation(async request=>saveView(request,"cancelled"));render(<SkillsHub api={api} {...props}/>);
    const first=await begin(api);await screen.findByText(/Save cancelled; no file created/);
    fireEvent.click(screen.getByRole("button",{name:"Save complete portable bundle"}));await waitFor(()=>expect(api.saveSkillBundle).toHaveBeenCalledTimes(2));
    expect(api.saveSkillBundle.mock.calls[1][0].saveRequestId).not.toBe(first.saveRequestId);
  });
  it.each([
    { contentHash: "e".repeat(64) }, { fileCount: 2 }, { rawBytes: 6 },
    { contentBytes: 401, writtenBytes: 401 }, { fileName: "another-output.json" },
  ] satisfies Partial<SkillSaveReceipt>[])("refuses changed immutable content/destination in a higher receipt revision %j", async delta => {
    const api=apiFixture();api.saveSkillBundle.mockRejectedValue(new Error("unknown"));render(<SkillsHub api={api} {...props}/>);
    const request=await begin(api);await screen.findByText("unknown");const saved=saveView(request);
    const claimed:SkillSaveView={...saved,activity:"writing",receipt:{...saved.receipt!,stage:"writeClaimed",receiptRevision:2,writtenBytes:0}};
    api.inspectSkillBundleSave.mockResolvedValueOnce(claimed);
    fireEvent.click(screen.getByRole("button",{name:"Check original save"}));
    await waitFor(()=>{expect(skillsOwner(api).saving?.view?.receipt?.receiptRevision).toBe(2);expect(screen.getByRole("button",{name:"Check original save"})).toBeEnabled();});
    api.inspectSkillBundleSave.mockResolvedValueOnce({...saved,receipt:{...saved.receipt!,...delta}});
    fireEvent.click(screen.getByRole("button",{name:"Check original save"}));
    await screen.findByText(/original save receipt changed/);
    expect(skillsOwner(api).saving?.view).toEqual(claimed);expect(skillsOwner(api).saved).toBeNull();expect(api.saveSkillBundle).toHaveBeenCalledTimes(1);
  });

});
