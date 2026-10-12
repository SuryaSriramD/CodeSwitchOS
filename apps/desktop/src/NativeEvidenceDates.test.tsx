import { act, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { FileEvidence } from "./FileEvidence";
import { NativeCheckEvidence } from "./NativeCheckEvidence";
import { NativeProcessEvidence } from "./NativeProcessEvidence";

const projectId = "00000000-0000-0000-0000-000000000001";
const snapshot = { revision: 1, project: { id: projectId } };
const empty = { projectId, lifecycleGeneration: 0, matches: [], hasMore: false, omissions: ["Fixture evidence."], executionAvailable: false };
const cases = [
  { kind: "file", Component: FileEvidence, search: "searchFileEvidence", read: "readFileEvidence", query: "Search saved file operations" },
  { kind: "check", Component: NativeCheckEvidence, search: "searchNativeCheckEvidence", read: "readNativeCheckEvidence", query: "Search saved checks" },
  { kind: "process", Component: NativeProcessEvidence, search: "searchNativeProcessEvidence", read: "readNativeProcessEvidenceBatch", query: "Search saved processes" },
] as const;

describe.each(cases)("$kind evidence date selection", ({kind, Component, search, read, query}) => {
  function result() { const { omissions, ...process } = empty; return kind === "process" ? process : { ...process, omissions }; }
  it("sends only valid explicit UTC bounds and preserves the unfiltered request shape", async () => {
    const dispatch = vi.fn().mockResolvedValue(result());
    const api = { transport: "native", [search]: dispatch, [read]: vi.fn() };
    render(<Component api={api} snapshot={snapshot} />);
    fireEvent.change(screen.getByRole("textbox", {name: query}), {target:{value:"needle"}});
    const submit=screen.getByRole("button",{name:`Search ${kind} evidence`});
    fireEvent.click(submit);
    await screen.findByText(/0 matching/);
    expect(dispatch.mock.calls[0][0]).not.toHaveProperty("recordedDates");
    fireEvent.change(screen.getByLabelText(`Saved ${kind} from date`),{target:{value:"2026-10-13"}});
    fireEvent.change(screen.getByLabelText(`Saved ${kind} through date`),{target:{value:"2026-10-12"}});
    expect(submit).toBeDisabled();
    fireEvent.submit(submit.closest("form")!);
    expect(dispatch).toHaveBeenCalledTimes(1);
    fireEvent.change(screen.getByLabelText(`Saved ${kind} from date`),{target:{value:"2026-10-12"}});
    fireEvent.click(submit);
    await screen.findByText(/0 matching/);
    expect(dispatch.mock.calls[1][0]).toHaveProperty("recordedDates",{from:"2026-10-12",through:"2026-10-12"});
  });
  it("discards a pending search after the dates change", async () => {
    let resolve!: (value: unknown) => void;
    const dispatch=vi.fn().mockReturnValue(new Promise(r=>{resolve=r;}));
    render(<Component api={{transport:"native",[search]:dispatch,[read]:vi.fn()}} snapshot={snapshot} />);
    fireEvent.change(screen.getByRole("textbox",{name:query}),{target:{value:"needle"}});
    fireEvent.click(screen.getByRole("button",{name:`Search ${kind} evidence`}));
    fireEvent.change(screen.getByLabelText(`Saved ${kind} from date`),{target:{value:"2026-10-12"}});
    await act(async()=>resolve(result()));
    expect(screen.queryByText(/0 matching/)).not.toBeInTheDocument();
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
  });
});
