import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { SupportPanel, type SupportApi, type SupportPreview } from "./SupportPanel";

const preview: SupportPreview = { reportId: "report-1", sha256: "a".repeat(64), byteLength: 100, content: '{"omissions":["private content"]}', phase: "preview" };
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
});
