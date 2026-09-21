import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { ConversationCatalogView, ConversationReceipt } from "@codeswitchos/shared";
import { ProjectConversations } from "./ProjectConversations";
import { ConversationOwner, conversationOwner } from "./project-conversations-owner";
import { apiFixture, catalog, deferred, FIRST, OTHER_PROJECT, PROJECT, receipt, scope, SECOND } from "./project-conversations-test-fixtures";

async function ready(api = apiFixture()) {
  const owner = new ConversationOwner(api);
  owner.setScope(scope);
  await owner.refresh();
  return owner;
}
const select = { kind: "select" as const, conversationId: SECOND };

describe("retained conversation requests", () => {
  it("uses exact catalog and selection revisions for an explicit switch", async () => {
    const change = vi.fn(async original => receipt(original));
    const owner = await ready(apiFixture({ changeConversation: change }));
    await owner.change(select);
    expect(change).toHaveBeenCalledTimes(1);
    expect(change.mock.calls[0][0]).toMatchObject({ ...scope, expectedCatalogRevision: 2,
      expectedSelectionRevision: 2, expectedConversationId: FIRST, operation: select });
    expect(owner.pending?.receipt?.conversationId).toBe(SECOND);
    expect(owner.catalog).toBeNull();
  });
  it("recovers a never-settling original reply from its exact receipt without resending", async () => {
    const original = deferred<ConversationReceipt>();
    const change = vi.fn(() => original.promise);
    const lookup = vi.fn(async input => receipt(input, { duplicate: true }));
    const owner = await ready(apiFixture({ changeConversation: change, getConversationReceipt: lookup }));
    void owner.change(select);
    const request = owner.pending!.request;
    await owner.recover();
    expect(lookup).toHaveBeenCalledWith(request);
    expect(owner.pending?.awaiting).toBe(false);
    expect(owner.canFinish).toBe(true);
    expect(change).toHaveBeenCalledTimes(1);
  });
  it("null receipt cannot settle, retry or discard an unresolved original IPC", async () => {
    const owner = await ready(apiFixture({ changeConversation: () => new Promise(() => {}) }));
    void owner.change(select);
    await owner.recover();
    expect(owner.pending?.absent).toBe(true);
    expect(owner.pending?.awaiting).toBe(true);
    expect(owner.canRetrySave).toBe(false);
    expect(owner.finish()).toBe(false);
    await owner.change({ kind: "rename", conversationId: FIRST, title: "Blocked" });
    expect(owner.pending?.request.operation).toEqual(select);
  });
  it("retries only the original request after terminal failure and verified absence", async () => {
    const change = vi.fn().mockRejectedValueOnce(new Error("lost reply")).mockImplementation(async input => receipt(input));
    const owner = await ready(apiFixture({ changeConversation: change }));
    await owner.change(select);
    expect(owner.canRetrySave).toBe(false);
    await owner.recover();
    expect(owner.canRetrySave).toBe(true);
    await owner.retrySave();
    expect(change.mock.calls[1][0]).toBe(change.mock.calls[0][0]);
    expect(owner.pending?.receipt).not.toBeNull();
  });
  it("does not accept stale absence read during a newer same-ID retry", async () => {
    const stale = deferred<ConversationReceipt | null>();
    const retried = deferred<ConversationReceipt>();
    const lookup = vi.fn().mockResolvedValueOnce(null).mockImplementationOnce(() => stale.promise);
    const owner = await ready(apiFixture({ getConversationReceipt: lookup,
      changeConversation: vi.fn().mockRejectedValueOnce(new Error("first")).mockImplementationOnce(() => retried.promise) }));
    await owner.change(select); await owner.recover();
    const oldLookup = owner.recover();
    const retry = owner.retrySave();
    stale.resolve(null); await oldLookup;
    retried.reject(new Error("second")); await retry;
    expect(owner.pending?.absent).toBe(false);
    expect(owner.canRetrySave).toBe(false);
    expect(owner.canFinish).toBe(false);
  });
  it("historical recovery after navigation does not reselect the old project", async () => {
    const change = vi.fn().mockRejectedValue(new Error("reply lost"));
    const owner = await ready(apiFixture({ changeConversation: change,
      getConversationReceipt: async original => receipt(original) }));
    await owner.change(select);
    owner.setScope({ expectedProjectId: OTHER_PROJECT, expectedProjectRevision: 8 });
    await owner.recover();
    expect(owner.pending?.request.expectedProjectId).toBe(PROJECT);
    expect(owner.scope?.expectedProjectId).toBe(OTHER_PROJECT);
    expect(owner.catalog).toBeNull();
    expect(change).toHaveBeenCalledTimes(1);
    expect(owner.finish()).toBe(true);
  });
  it("retains pending identity across component owners and refuses retry in a different project", async () => {
    const api = apiFixture({ changeConversation: async () => { throw new Error("lost"); } });
    const owner = conversationOwner(api);
    owner.setScope(scope); await owner.refresh(); await owner.change(select); await owner.recover();
    const original = owner.pending!.request;
    owner.setScope({ expectedProjectId: OTHER_PROJECT, expectedProjectRevision: 8 });
    expect(conversationOwner(api).pending!.request).toBe(original);
    expect(owner.canRetrySave).toBe(false);
    owner.setScope(scope);
    expect(owner.canRetrySave).toBe(true);
  });
  it("ignores late original success and finally after receipt recovery and a new request", async () => {
    const old = deferred<ConversationReceipt>();
    const current = deferred<ConversationReceipt>();
    const change = vi.fn().mockImplementationOnce(() => old.promise).mockImplementationOnce(() => current.promise);
    const owner = await ready(apiFixture({ changeConversation: change, getConversationReceipt: async input => receipt(input) }));
    const first = owner.change(select); const original = owner.pending!.request;
    await owner.recover(); owner.finish(); await owner.refresh();
    void owner.change({ kind: "rename", conversationId: FIRST, title: "Later" });
    const next = owner.pending;
    old.resolve(receipt(original)); await first;
    expect(owner.pending).toBe(next);
    expect(owner.pending?.awaiting).toBe(true);
    expect(owner.pending?.receipt).toBeNull();
  });
  it("ignores late original failure after recovered receipt and a new request", async () => {
    const old = deferred<ConversationReceipt>();
    const owner = await ready(apiFixture({ changeConversation: vi.fn().mockImplementationOnce(() => old.promise)
      .mockImplementationOnce(() => new Promise(() => {})), getConversationReceipt: async input => receipt(input) }));
    const first = owner.change(select); await owner.recover(); owner.finish(); await owner.refresh();
    void owner.change({ kind: "rename", conversationId: FIRST, title: "Later" });
    old.reject(new Error("old failure")); await first;
    expect(owner.pending?.error).toBeNull(); expect(owner.pending?.awaiting).toBe(true);
  });
  it("allows bounded independent receipt recovery while its first lookup is unresolved", async () => {
    const lookup = vi.fn().mockImplementationOnce(() => new Promise(() => {})).mockImplementationOnce(async input => receipt(input));
    const owner = await ready(apiFixture({ changeConversation: () => new Promise(() => {}), getConversationReceipt: lookup }));
    void owner.change(select); void owner.recover(); await owner.recover(true);
    expect(lookup).toHaveBeenCalledTimes(2);
    expect(owner.receiptBusy).toBe(false); expect(owner.pending?.receipt).not.toBeNull();
  });
  it("a failed receipt lane does not retire the other pending lookup", async () => {
    const primary = deferred<ConversationReceipt | null>();
    const retry = deferred<ConversationReceipt | null>();
    const owner = await ready(apiFixture({ changeConversation: () => new Promise(() => {}),
      getConversationReceipt: vi.fn().mockImplementationOnce(() => primary.promise).mockImplementationOnce(() => retry.promise) }));
    void owner.change(select); const first = owner.recover(); const second = owner.recover(true);
    primary.reject(new Error("unavailable")); await first;
    expect(owner.receiptBusy).toBe(true);
    retry.resolve(receipt(owner.pending!.request)); await second;
    expect(owner.receiptBusy).toBe(false); expect(owner.canFinish).toBe(true);
  });
  it("malformed receipt values never become authenticated absence", async () => {
    for (const malformed of [false, undefined]) {
      const owner = await ready(apiFixture({ changeConversation: async () => { throw new Error("lost"); },
        getConversationReceipt: async () => malformed as unknown as ConversationReceipt | null }));
      await owner.change(select); await owner.recover();
      expect(owner.pending?.absent).toBe(false);
      expect(owner.canRetrySave).toBe(false); expect(owner.canFinish).toBe(false);
      expect(owner.receiptError).toMatch(/verified/);
    }
  });
  it("reuses only the free receipt slot while the other recovery read is still pending", async () => {
    const primary = deferred<ConversationReceipt | null>();
    const lookup = vi.fn().mockImplementationOnce(() => primary.promise)
      .mockImplementationOnce(() => new Promise(() => {})).mockImplementationOnce(async input => receipt(input));
    const owner = await ready(apiFixture({ changeConversation: () => new Promise(() => {}), getConversationReceipt: lookup }));
    void owner.change(select); const first = owner.recover(); void owner.recover(true);
    primary.reject(new Error("unavailable")); await first;
    await owner.recover(true);
    expect(lookup).toHaveBeenCalledTimes(3); expect(owner.receiptBusy).toBe(false); expect(owner.canFinish).toBe(true);
  });
  it("late receipt recovery cannot clear a new request's pending response", async () => {
    const oldLookup = deferred<ConversationReceipt | null>();
    const original = deferred<ConversationReceipt>();
    const owner = await ready(apiFixture({ changeConversation: vi.fn().mockImplementationOnce(() => original.promise)
      .mockImplementationOnce(() => new Promise(() => {})), getConversationReceipt: () => oldLookup.promise }));
    const first = owner.change(select); const old = owner.pending!.request; const recovering = owner.recover();
    original.resolve(receipt(old)); await first; owner.finish(); await owner.refresh();
    void owner.change({ kind: "rename", conversationId: FIRST, title: "New request" });
    oldLookup.reject(new Error("old read failed")); await recovering;
    expect(owner.pending?.awaiting).toBe(true); expect(owner.receiptError).toBeNull();
  });
  it("rejects wrong target team receipts without settling the original request", async () => {
    const owner = await ready(apiFixture({ changeConversation: async input => receipt(input, { teamId: catalog().conversations[0].teamId }) }));
    await owner.change(select);
    expect(owner.pending?.receipt).toBeNull(); expect(owner.pending?.error).toMatch(/verified/);
    expect(owner.canFinish).toBe(false);
  });
  it("rejects registration regression instead of rewriting current evidence", async () => {
    const api = apiFixture(); const owner = await ready(api);
    const previous = owner.catalog;
    api.getConversationCatalog = async () => { const value = catalog(); value.conversations[0].planState = "reserved"; return value; };
    await owner.refresh();
    expect(owner.catalog).toBe(previous);
    expect(owner.catalogError).toMatch(/previous list is stale/);
    await owner.change(select); expect(owner.pending).toBeNull();
  });
  it("accepts actual reserved-to-registered progress without changing catalog revision", async () => {
    const api = apiFixture(); const owner = await ready(api);
    api.getConversationCatalog = async () => { const value = catalog(); value.conversations[1].planState = "registered"; return value; };
    await owner.refresh();
    expect(owner.catalog?.conversations[1].planState).toBe("registered");
    expect(owner.catalog?.revision).toBe(2);
  });
  it("never lowers the plan selection floor when a delayed catalog is older", async () => {
    const owner = await ready();
    expect(owner.observePlanSelection(3)).toBe(true);
    expect(owner.observePlanSelection(1)).toBe(false);
    await owner.refresh();
    expect(owner.catalog).toBeNull();
    expect(owner.catalogError).toMatch(/predates the selected plan/);
    await owner.change(select); expect(owner.pending).toBeNull();
  });
  it("rejects late catalogs across an A-to-B-to-A navigation epoch", async () => {
    const old = deferred<ConversationCatalogView>();
    const api = apiFixture({ getConversationCatalog: vi.fn().mockImplementationOnce(() => old.promise).mockResolvedValueOnce(catalog({ revision: 3 })) });
    const owner = new ConversationOwner(api); owner.setScope(scope); const first = owner.refresh();
    owner.setScope({ expectedProjectId: OTHER_PROJECT, expectedProjectRevision: 8 }); owner.setScope(scope);
    await owner.refresh(); old.resolve(catalog()); await first;
    expect(owner.catalog?.revision).toBe(3);
  });
  it("retains a healthy catalog recovery when the original read rejects", async () => {
    const old = deferred<ConversationCatalogView>(); const retry = deferred<ConversationCatalogView>();
    const owner = new ConversationOwner(apiFixture({ getConversationCatalog: vi.fn().mockImplementationOnce(() => old.promise).mockImplementationOnce(() => retry.promise) }));
    owner.setScope(scope); const first = owner.refresh(); const second = owner.refresh(true);
    old.reject(new Error("unavailable")); await first; expect(owner.catalogBusy).toBe(true);
    retry.resolve(catalog()); await second; expect(owner.catalogBusy).toBe(false); expect(owner.catalogError).toBeNull();
  });
});

describe("ProjectConversations controls", () => {
  it("shows unique keyboard-accessible row names even when titles are equal", async () => {
    const value = catalog(); value.conversations.forEach(row => { row.title = "Same title"; });
    render(<ProjectConversations api={apiFixture({ getConversationCatalog: async () => value })} projectId={PROJECT} projectRevision={7} />);
    expect(await screen.findByRole("button", { name: `Rename Same title, conversation ${FIRST}` })).toBeEnabled();
    expect(screen.getByRole("button", { name: `Rename Same title, conversation ${SECOND}` })).toBeEnabled();
    expect(screen.getByRole("button", { name: `Switch to Same title, conversation ${FIRST}` })).toBeDisabled();
    expect(screen.getByRole("button", { name: `Switch to Same title, conversation ${SECOND}` })).toBeEnabled();
  });
  it("creates an explicitly titled separate conversation and preserves objective/provider", async () => {
    const user = userEvent.setup(); const change = vi.fn(async input => receipt(input));
    render(<ProjectConversations api={apiFixture({ changeConversation: change })} projectId={PROJECT} projectRevision={7} />);
    await user.click(await screen.findByRole("button", { name: "New conversation" }));
    await user.type(screen.getByLabelText("Conversation title"), "Design review");
    await user.type(screen.getByLabelText("Conversation objective"), "Review the API");
    await user.selectOptions(screen.getByLabelText("Conversation supervisor"), "codex");
    await user.click(screen.getByRole("button", { name: "Create conversation" }));
    expect(screen.getByRole("heading", { name: "Project conversations" })).toHaveFocus();
    expect(change.mock.calls[0][0].operation).toEqual({ kind: "create", title: "Design review", objective: "Review the API", supervisorProvider: "codex" });
    expect(await screen.findByRole("heading", { name: "Conversation change saved" })).toBeInTheDocument();
  });
  it("renames an unselected conversation without issuing a switch", async () => {
    const user = userEvent.setup(); const change = vi.fn(async input => receipt(input));
    render(<ProjectConversations api={apiFixture({ changeConversation: change })} projectId={PROJECT} projectRevision={7} />);
    await user.click(await screen.findByRole("button", { name: `Rename Second conversation, conversation ${SECOND}` }));
    await user.clear(screen.getByLabelText("Conversation title")); await user.type(screen.getByLabelText("Conversation title"), "New name");
    await user.click(screen.getByRole("button", { name: "Save conversation title" }));
    expect(change).toHaveBeenCalledTimes(1);
    expect(change.mock.calls[0][0].operation).toEqual({ kind: "rename", conversationId: SECOND, title: "New name" });
  });
  it("keeps focus on the persistent heading when a deferred switch removes its row", async () => {
    const user = userEvent.setup(); const saved = deferred<ConversationReceipt>();
    const api = apiFixture({ changeConversation: () => saved.promise,
      getConversationCatalog: vi.fn().mockResolvedValueOnce(catalog()).mockImplementationOnce(() => new Promise(() => {})) });
    render(<ProjectConversations api={api} projectId={PROJECT} projectRevision={7} />);
    const button = await screen.findByRole("button", { name: `Switch to Second conversation, conversation ${SECOND}` });
    await user.click(button);
    expect(screen.getByRole("heading", { name: "Project conversations" })).toHaveFocus();
    const original = conversationOwner(api).pending!.request;
    await act(async () => { saved.resolve(receipt(original)); await saved.promise; });
    expect(screen.queryByRole("button", { name: `Switch to Second conversation, conversation ${SECOND}` })).not.toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Project conversations" })).toHaveFocus();
  });
  it("focuses the stable heading only after explicit successful recovery removal", async () => {
    const user = userEvent.setup();
    render(<ProjectConversations api={apiFixture()} projectId={PROJECT} projectRevision={7} />);
    await user.click(await screen.findByRole("button", { name: `Switch to Second conversation, conversation ${SECOND}` }));
    const finish = await screen.findByRole("button", { name: "Finish conversation recovery" });
    await waitFor(() => expect(finish).toBeEnabled()); await user.click(finish);
    expect(screen.getByRole("heading", { name: "Project conversations" })).toHaveFocus();
    expect(screen.queryByRole("region", { name: "Conversation request recovery" })).not.toBeInTheDocument();
  });
  it("keeps the original project recovery visible after navigation and remount", async () => {
    const user = userEvent.setup(); const lookup = vi.fn(async original => receipt(original));
    const api = apiFixture({ changeConversation: () => new Promise(() => {}), getConversationReceipt: lookup });
    const mounted = render(<ProjectConversations api={api} projectId={PROJECT} projectRevision={7} />);
    await user.click(await screen.findByRole("button", { name: `Switch to Second conversation, conversation ${SECOND}` }));
    const original = conversationOwner(api).pending!.request;
    mounted.unmount(); render(<ProjectConversations api={api} projectId={OTHER_PROJECT} projectRevision={8} />);
    const recovery = screen.getByRole("region", { name: "Conversation request recovery" });
    expect(within(recovery).getByText(`Original project: ${PROJECT}`)).toBeInTheDocument();
    await user.click(within(recovery).getByRole("button", { name: "Recover conversation request" }));
    expect(lookup).toHaveBeenCalledWith(original);
  });
  it("browser preview describes missing capability without reading or mutating", () => {
    const get = vi.fn(); const change = vi.fn();
    render(<ProjectConversations api={apiFixture({ transport: "browser-preview", getConversationCatalog: get, changeConversation: change })} projectId={PROJECT} projectRevision={7} />);
    expect(screen.getByText(/Saved conversations require the desktop app/)).toBeInTheDocument();
    expect(get).not.toHaveBeenCalled(); expect(change).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "New conversation" })).not.toBeInTheDocument();
  });
  it("refresh and failed recovery do not steal keyboard focus", async () => {
    const user = userEvent.setup();
    render(<ProjectConversations api={apiFixture({ changeConversation: async () => { throw new Error("lost"); },
      getConversationReceipt: async () => { throw new Error("busy"); } })} projectId={PROJECT} projectRevision={7} />);
    await user.click(await screen.findByRole("button", { name: `Switch to Second conversation, conversation ${SECOND}` }));
    const recover = await screen.findByRole("button", { name: "Recover conversation request" });
    await user.click(recover); await screen.findByText("busy");
    expect(recover).toHaveFocus(); expect(screen.getByRole("button", { name: "Finish conversation recovery" })).toBeDisabled();
  });
  it("keyboard form submission restores focus after the form is removed", async () => {
    const user = userEvent.setup();
    render(<ProjectConversations api={apiFixture()} projectId={PROJECT} projectRevision={7} />);
    await user.click(await screen.findByRole("button", { name: `Rename Second conversation, conversation ${SECOND}` }));
    const input = screen.getByLabelText("Conversation title");
    await user.clear(input); await user.type(input, "Keyboard title{Enter}");
    expect(screen.queryByLabelText("Conversation title")).not.toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Project conversations" })).toHaveFocus();
  });
  it("surfaces reserved team completion without calling it automatically", async () => {
    const finish = vi.fn();
    render(<ProjectConversations api={apiFixture({ getConversationCatalog: async () => catalog({ selectedConversationId: SECOND }), finishProductionTeam: finish })} projectId={PROJECT} projectRevision={7} />);
    expect(await screen.findByText(/Use “Finish team registration”/)).toBeInTheDocument();
    expect(finish).not.toHaveBeenCalled();
  });
});
