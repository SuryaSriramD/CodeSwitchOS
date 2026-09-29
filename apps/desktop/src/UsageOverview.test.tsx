import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { AppSnapshot, ConversationCatalogView, ConversationListRequest, EvidenceEvent } from "@codeswitchos/shared";
import { UsageOverview } from "./UsageOverview";
import { summarizeUsageActivity } from "./usage-records";

const projectId = "10000000-0000-4000-8000-000000000001";
const otherProjectId = "20000000-0000-4000-8000-000000000002";
const now = Date.parse("2026-09-22T12:00:00Z");
function event(id: string, timestamp: string, simulation = false): EvidenceEvent {
  return { id, timestamp, simulation, sequence: 1, actorId: "actor", actorName: "Worker", kind: "observed", title: "Recorded work",
    detail: "Unstructured text mentioning 12345 tokens and a model is not usage evidence." };
}
function snapshot(events: EvidenceEvent[] = [], id = projectId, revision = 7): AppSnapshot {
  return { project: { id, name: id === projectId ? "Orbit" : "Other project", rootPath: "/projects/fixture", createdAt: "2026-09-01T00:00:00Z" },
    revision, mode: "simulation", storage: "encrypted", team: null, events, deliveries: [], capabilities: [] };
}
function catalog(count = 2, id = projectId, revision = 7): ConversationCatalogView {
  const conversations = Array.from({ length: count }, (_, index) => ({ conversationId: `30000000-0000-4000-8000-${String(index + 1).padStart(12, "0")}`,
    teamId: `40000000-0000-4000-8000-${String(index + 1).padStart(12, "0")}`, title: `Saved work ${index + 1}`, titleRedacted: false, planState: "registered" as const }));
  return { projectId: id, projectRevision: revision, revision: 4, selectionRevision: count ? 2 : 0,
    selectedConversationId: conversations[0]?.conversationId ?? null, conversations, limit: 64, executionAvailable: false };
}
const api = () => ({ transport: "native" as const,
  getConversationCatalog: vi.fn<(request: ConversationListRequest) => Promise<ConversationCatalogView>>().mockResolvedValue(catalog()) });
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }

const recorded = [
  event("recent", "2026-09-22T02:00:00Z"), event("recent", "2026-09-22T02:00:00Z"),
  event("week-boundary", "2026-09-16T00:00:00Z"), event("month", "2026-08-24T00:00:00Z"),
  event("older", "2026-08-23T23:59:59Z"), event("demo", "2026-09-21T00:00:00Z", true),
  event("future", "2026-09-23T00:00:00Z"), event("invalid", "not a date"),
];

describe("usage activity from recorded evidence", () => {
  it("counts unique non-simulation events and uses inclusive UTC calendar-day filters", () => {
    const all = summarizeUsageActivity(recorded, "all", now);
    expect(all.total).toBe(4); expect(all.activeDays).toBe(4);
    expect(summarizeUsageActivity(recorded, "30d", now).total).toBe(3);
    const week = summarizeUsageActivity(recorded, "7d", now);
    expect(week.total).toBe(2); expect(week.chartStart).toBe("2026-09-16"); expect(week.chartEnd).toBe("2026-09-22");
    expect(week.cells.filter(day => day.inRange)).toHaveLength(7);
    expect(week.days).toEqual([["2026-09-16", 1], ["2026-09-22", 1]]);
  });
  it("keeps the calendar bounded while reporting older loaded evidence in All", () => {
    const activity = summarizeUsageActivity([event("old", "2020-01-01T00:00:00Z")], "all", now);
    expect(activity.total).toBe(1); expect(activity.activeDays).toBe(1);
    expect(activity.cells.filter(day => day.inRange)).toHaveLength(364);
    expect(activity.cells.some(day => day.count > 0)).toBe(false);
  });
});

describe("usage overview", () => {
  it("shows validated conversation counts and real activity without inventing token or session totals", async () => {
    const native = api(); render(<UsageOverview api={native} snapshot={snapshot(recorded)} now={now} />);
    expect(await screen.findByLabelText("2 saved conversations")).toHaveTextContent("2");
    expect(native.getConversationCatalog).toHaveBeenCalledExactlyOnceWith({ expectedProjectId: projectId, expectedProjectRevision: 7 });
    expect(within(screen.getByRole("article", { name: "Total tokens" })).getByLabelText("Unavailable")).toHaveTextContent("—");
    expect(within(screen.getByRole("article", { name: "Provider sessions" })).getByLabelText("Unavailable")).toHaveTextContent("—");
    expect(screen.getByLabelText("4 days with recorded activity")).toBeVisible();
    expect(screen.queryByText("12345")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "7d" }));
    expect(screen.getByLabelText("2 days with recorded activity")).toBeVisible();
    expect(screen.getByLabelText("2 saved conversations")).toBeVisible();
    expect(screen.getByRole("img", { name: /Recorded activity from 2026-09-16 to 2026-09-22/ })).toBeVisible();
    expect(native.getConversationCatalog).toHaveBeenCalledOnce();
  });
  it("never reads native records or presents preview events as usage", () => {
    const preview = { ...api(), transport: "browser-preview" as const };
    render(<UsageOverview api={preview} snapshot={snapshot(recorded)} now={now} />);
    expect(preview.getConversationCatalog).not.toHaveBeenCalled();
    expect(screen.getByRole("status")).toHaveTextContent("Browser preview has no provider usage records");
    expect(screen.queryByLabelText(/days with recorded activity/)).not.toBeInTheDocument();
    expect(screen.queryByRole("img", { name: /Recorded activity/ })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Refresh conversations" })).toBeDisabled();
  });
  it("does not read a catalog until a project exists", () => {
    const native = api(); render(<UsageOverview api={native} snapshot={{ ...snapshot(), project: null }} now={now} />);
    expect(native.getConversationCatalog).not.toHaveBeenCalled();
    expect(screen.getByRole("status")).toHaveTextContent("Open a project");
    expect(screen.getByRole("button", { name: "30d" })).toBeDisabled();
  });
  it("discards an earlier project's delayed catalog and scoped activity", async () => {
    const native = api(), first = deferred<ConversationCatalogView>();
    native.getConversationCatalog.mockReturnValueOnce(first.promise).mockResolvedValue(catalog(1, otherProjectId, 8));
    const mounted = render(<UsageOverview api={native} snapshot={snapshot(recorded)} now={now} />);
    mounted.rerender(<UsageOverview api={native} snapshot={snapshot([], otherProjectId, 8)} now={now} />);
    expect(await screen.findByLabelText("1 saved conversations")).toBeVisible();
    await act(async () => first.resolve(catalog(2)));
    expect(screen.queryByLabelText("2 saved conversations")).not.toBeInTheDocument();
    expect(screen.getByLabelText("0 days with recorded activity")).toBeVisible();
    expect(screen.getByText(/No non-simulation events/)).toBeVisible();
  });
  it("does not accept mismatched catalog replies and permits only an explicit retry after failure", async () => {
    const native = api(); native.getConversationCatalog.mockResolvedValueOnce(catalog(2, otherProjectId, 7)).mockResolvedValue(catalog(0));
    render(<UsageOverview api={native} snapshot={snapshot()} now={now} />);
    expect(await screen.findByRole("alert")).toHaveTextContent("could not be verified for this project");
    expect(screen.queryByLabelText("2 saved conversations")).not.toBeInTheDocument();
    expect(native.getConversationCatalog).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", { name: "Refresh conversations" }));
    expect(await screen.findByLabelText("0 saved conversations")).toBeVisible();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(native.getConversationCatalog).toHaveBeenCalledTimes(2);
  });
  it("replaces stale API reads and keeps model usage explicitly unavailable", async () => {
    const old = api(), replacement = api(), pending = deferred<ConversationCatalogView>(); old.getConversationCatalog.mockReturnValue(pending.promise);
    replacement.getConversationCatalog.mockResolvedValue(catalog(1));
    const mounted = render(<UsageOverview api={old} snapshot={snapshot()} now={now} />);
    mounted.rerender(<UsageOverview api={replacement} snapshot={snapshot()} now={now} />);
    expect(await screen.findByLabelText("1 saved conversations")).toBeVisible();
    await act(async () => pending.resolve(catalog(2)));
    expect(screen.queryByLabelText("2 saved conversations")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: "Models" }));
    expect(screen.getByRole("tabpanel", { name: "Models" })).toHaveTextContent("Model usage is not available yet");
    expect(screen.getByRole("button", { name: "7d" })).toBeDisabled();
    expect(screen.getAllByRole("row")).toHaveLength(2);
    expect(replacement.getConversationCatalog).toHaveBeenCalledOnce();
  });
  it("does not read again when a pending refresh button is activated twice", async () => {
    const native = api(), next = deferred<ConversationCatalogView>();
    native.getConversationCatalog.mockResolvedValueOnce(catalog()).mockReturnValue(next.promise);
    render(<UsageOverview api={native} snapshot={snapshot()} now={now} />);
    await screen.findByLabelText("2 saved conversations");
    const refresh = screen.getByRole("button", { name: "Refresh conversations" });
    fireEvent.click(refresh); fireEvent.click(refresh);
    expect(native.getConversationCatalog).toHaveBeenCalledTimes(2);
    await act(async () => next.resolve(catalog()));
    await waitFor(() => expect(refresh).toBeEnabled());
  });
  it("supports keyboard navigation between Overview and Models", () => {
    const preview = { ...api(), transport: "browser-preview" as const };
    render(<UsageOverview api={preview} snapshot={snapshot()} now={now} />);
    const overview = screen.getByRole("tab", { name: "Overview" });
    overview.focus(); fireEvent.keyDown(overview, { key: "ArrowRight" });
    expect(screen.getByRole("tab", { name: "Models" })).toHaveFocus();
    expect(screen.getByRole("tabpanel", { name: "Models" })).toBeVisible();
    fireEvent.keyDown(screen.getByRole("tab", { name: "Models" }), { key: "Home" });
    expect(overview).toHaveFocus();
    expect(screen.getByRole("tabpanel", { name: "Overview" })).toBeVisible();
    expect(preview.getConversationCatalog).not.toHaveBeenCalled();
  });

});
