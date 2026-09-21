import { fireEvent, render, screen, within } from "@testing-library/react";
import type { HistoryContextRequest, HistoryContextView, HistoryPage, HistoryPin } from "@codeswitchos/shared";
import { describe, expect, it } from "vitest";
import { ImportedHistoryContext } from "./ImportedHistoryContext";
import { apiFixture, hash, snapshot } from "./project-history-test-fixtures";
import { validateHistoryContext } from "./project-history-validation";
import wire from "./fixtures/history-context-wire.json";

type WireCase = {
  name: string;
  request: HistoryContextRequest;
  selected: HistoryPin[];
  view: HistoryContextView;
  page: HistoryPage;
};
const cases = wire.cases as WireCase[];
const included = cases.find(({ view }) => view.package && view.package.manifest.includedEventIds.length > 0 && view.package.manifest.omissions.length === 0)!;
const omitted = cases.find(({ view }) => view.package?.manifest.omissions.some(item => item.reason === "userExcluded"))!;
const budgetOmitted = cases.find(({ view }) => view.package?.manifest.omissions.some(item => item.reason === "sizeBudget"))!;
const clone = (value: WireCase) => structuredClone(value);

// These responses are emitted by the Rust service using its real compiler and
// serde serializer. Do not synthesize hashes or normalize the provider input.
describe("Rust-produced imported context contract", () => {
  it("retains actual included, explicitly excluded and size-budget service cases", () => {
    expect(included).toBeDefined();
    expect(omitted).toBeDefined();
    expect(budgetOmitted).toBeDefined();
    expect(included.view.sections.some(item => item.text.startsWith("\uFEFF") && item.text.includes("\r\n") && item.text.includes("雪"))).toBe(true);
  });

  it.each(cases)("accepts the exact Rust response: $name", async ({ view, request, selected }) => {
    expect(await validateHistoryContext(view, request, selected)).toEqual(view);
    if (view.package) expect(view.contentHash).not.toBe(hash(view.text));
  });

  it("keeps the raw empty-text hash requirement for the actual no-plan response", async () => {
    const test = clone(cases.find(({ view }) => view.package === null)!);
    expect(test.view.text).toBe("");
    expect(test.view.contentHash).toBe(hash(""));
    test.view.contentHash = hash(JSON.stringify(["", [], test.request.maxBytes]));
    await expect(validateHistoryContext(test.view, test.request, test.selected)).rejects.toThrow();
  });

  it("rejects a raw-text hash substituted consistently into both compiled hash fields", async () => {
    const test = clone(included);
    test.view.contentHash = hash(test.view.text);
    test.view.package!.manifest.contentHash = test.view.contentHash;
    await expect(validateHistoryContext(test.view, test.request, test.selected)).rejects.toThrow();
  });

  it("binds exact provider-input bytes even when text, length and package agree", async () => {
    const test = clone(included);
    test.view.text += " ";
    test.view.package!.providerInput = test.view.text;
    test.view.package!.manifest.actualBytes += 1;
    await expect(validateHistoryContext(test.view, test.request, test.selected)).rejects.toThrow();
  });

  it("binds omission sequence and reason even when exclusion coverage still agrees", async () => {
    const sequence = clone(omitted);
    const omission = sequence.view.package!.manifest.omissions.find(item => item.reason === "userExcluded")!;
    expect(omission.sequence).toBeGreaterThan(1);
    omission.sequence -= 1;
    await expect(validateHistoryContext(sequence.view, sequence.request, sequence.selected)).rejects.toThrow();
    const reason = clone(omitted);
    reason.request.excludedPins = [];
    reason.view.package!.manifest.omissions.forEach(item => { if (item.reason === "userExcluded") item.reason = "sizeBudget"; });
    await expect(validateHistoryContext(reason.view, reason.request, reason.selected)).rejects.toThrow();
  });

  it("binds maxBytes even when the changed request still fits all exact input bytes", async () => {
    const test = clone(included);
    const budget = test.request.maxBytes === 131072 ? 65536 : 131072;
    expect(test.view.package!.manifest.actualBytes).toBeLessThan(budget);
    test.request.maxBytes = budget;
    test.view.package!.manifest.maxBytes = budget;
    await expect(validateHistoryContext(test.view, test.request, test.selected)).rejects.toThrow();
  });

  it("uses Rust struct field order without trusting incoming object insertion order", async () => {
    const test = clone(omitted);
    test.view.package!.manifest.omissions = test.view.package!.manifest.omissions.map(({ eventId, sequence, reason }) => ({ reason, sequence, eventId }));
    expect(await validateHistoryContext(test.view, test.request, test.selected)).toEqual(test.view);
  });

  it("binds omission array order rather than sorting away a changed response", async () => {
    const test = clone(budgetOmitted);
    expect(test.view.package!.manifest.omissions.length).toBeGreaterThan(1);
    test.view.package!.manifest.omissions.reverse();
    await expect(validateHistoryContext(test.view, test.request, test.selected)).rejects.toThrow();
  });
});

describe("Rust-produced preview in the desktop component", () => {
  it.each(["included", "userExcluded"])("renders actual %s output after explicit selection read and compile", async kind => {
    const test = kind === "included" ? included : omitted;
    const api = apiFixture();
    api.getProjectHistory.mockResolvedValue(test.page);
    api.previewProjectHistoryContext.mockResolvedValue(test.view);
    render(<ImportedHistoryContext api={api} snapshot={snapshot({ id: test.view.projectId, name: "Rust contract fixture", rootPath: "/synthetic/project", createdAt: "2026-09-17T00:00:00Z" }, test.view.projectRevision)} />);
    expect(api.previewProjectHistoryContext).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Read saved context selection" }));
    await screen.findByRole("button", { name: "Compile imported context preview" });
    fireEvent.change(screen.getByRole("combobox", { name: "Imported context budget" }), { target: { value: String(test.request.maxBytes) } });
    const toggles = screen.getAllByRole("checkbox");
    test.selected.forEach((pin, index) => {
      if (test.request.excludedPins.some(excluded => JSON.stringify(excluded) === JSON.stringify(pin))) fireEvent.click(toggles[index]);
    });
    fireEvent.click(screen.getByRole("button", { name: "Compile imported context preview" }));
    const result = await screen.findByRole("region", { name: "Compiled imported history" });
    expect(api.previewProjectHistoryContext).toHaveBeenCalledWith(test.request);
    expect(within(result).getByText(test.view.text, { normalizer: text => text })).toBeInTheDocument();
    expect(within(result).getByText(test.view.contentHash)).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    if (kind === "userExcluded") expect(within(result).getByText(/excluded for this preview/)).toBeInTheDocument();
  });
});
