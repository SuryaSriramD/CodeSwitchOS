import { act, renderHook, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { DirectQuestionPage } from "./direct-async-question-api";
import { deferredQuestion, questionApi, questionPage, savedQuestion } from "./direct-question-test-fixtures";
import { useDirectQuestionHistory } from "./use-direct-question-history";

function setup() {
  const api = questionApi();
  return { api, props: { api, projectId: "project-a", conversationId: "conversation-a", active: true,
    accessAvailable: true, latestSettled: "turn-1:completed" as string | null } };
}

describe("conversation-scoped saved question history", () => {
  it("automatically finds a question beyond page one with a frozen watermark and one scan", async () => {
    const { api, props } = setup();
    api.asyncQuestionsPage.mockResolvedValueOnce(questionPage([], { nextRevision: 16, throughRevision: 40, hasMore: true }))
      .mockResolvedValueOnce(questionPage([savedQuestion()], { nextRevision: 32, throughRevision: 40, hasMore: true }))
      .mockResolvedValueOnce(questionPage([], { nextRevision: 40, throughRevision: 40 }));
    const view = renderHook(useDirectQuestionHistory, { initialProps: props });
    await waitFor(() => expect(view.result.current.loaded && !view.result.current.busy).toBe(true));
    expect(view.result.current.groups).toEqual([savedQuestion()]);
    expect(api.asyncQuestionsPage.mock.calls.map(([request]) => request)).toEqual([
      { projectId: "project-a", conversationId: "conversation-a", afterRevision: null, throughRevision: null, limit: 16 },
      { projectId: "project-a", conversationId: "conversation-a", afterRevision: 16, throughRevision: 40, limit: 16 },
      { projectId: "project-a", conversationId: "conversation-a", afterRevision: 32, throughRevision: 40, limit: 16 },
    ]);
    view.rerender({ ...props });
    expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(3);
    expect(api.readAsyncQuestion).not.toHaveBeenCalled();
  });

  it("stops after eight pages and resumes only through explicit load more", async () => {
    const { api, props } = setup();
    api.asyncQuestionsPage.mockImplementation(async request => {
      const next = (request.afterRevision ?? 0) + 16;
      return questionPage(next === 144 ? [savedQuestion()] : [], { nextRevision: next, throughRevision: 144, hasMore: next < 144 });
    });
    const view = renderHook(useDirectQuestionHistory, { initialProps: props });
    await waitFor(() => expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(8));
    await waitFor(() => expect(view.result.current.busy).toBe(false));
    expect(view.result.current.hasMore).toBe(true);
    expect(view.result.current.nextRevision).toBe(128);
    act(() => { view.result.current.loadMore(); view.result.current.loadMore(); });
    await waitFor(() => expect(view.result.current.groups).toHaveLength(1));
    expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(9);
    expect(view.result.current.hasMore).toBe(false);
  });

  it("continues after a completed cursor for a newly settled turn, retaining known groups", async () => {
    const { api, props } = setup();
    let calls = 0;
    api.asyncQuestionsPage.mockImplementation(async request => {
      // Mirror the real Store cursor contract rather than accepting an unbound
      // tail request that can never succeed in the installed app.
      if (request.afterRevision !== null && request.throughRevision === null) throw new Error("Cursor requires a watermark");
      calls++;
      if (calls === 1) return questionPage([savedQuestion()], { nextRevision: 4, throughRevision: 4 });
      if (calls === 2) return questionPage([savedQuestion()], { nextRevision: 2, throughRevision: 8, hasMore: true });
      return questionPage([savedQuestion(2)], { nextRevision: 8, throughRevision: 8 });
    });
    const view = renderHook(useDirectQuestionHistory, { initialProps: props });
    await waitFor(() => expect(view.result.current.groups).toHaveLength(1));
    view.rerender({ ...props, latestSettled: null });
    expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(1);
    view.rerender({ ...props, latestSettled: "turn-2:stopped" });
    await waitFor(() => expect(view.result.current.groups).toHaveLength(2));
    expect(api.asyncQuestionsPage.mock.calls[1][0]).toMatchObject({ afterRevision: null, throughRevision: null });
    expect(api.asyncQuestionsPage).toHaveBeenLastCalledWith(expect.objectContaining({ afterRevision: 4, throughRevision: 8 }));
    view.rerender({ ...props, latestSettled: "turn-2:stopped" });
    expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(3);
  });

  it("finishes an unfinished watermark before reading the new settled tail and ignores the superseded page", async () => {
    const { api, props } = setup(); const stale = deferredQuestion<DirectQuestionPage>();
    api.asyncQuestionsPage.mockResolvedValueOnce(questionPage([savedQuestion()], { nextRevision: 1, throughRevision: 3, hasMore: true }))
      .mockReturnValueOnce(stale.promise)
      .mockResolvedValueOnce(questionPage([], { nextRevision: 3, throughRevision: 3 }))
      .mockResolvedValueOnce(questionPage([savedQuestion(2)], { nextRevision: 4, throughRevision: 4 }));
    const view = renderHook(useDirectQuestionHistory, { initialProps: props });
    await waitFor(() => expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(2));
    view.rerender({ ...props, latestSettled: "turn-2:completed" });
    await waitFor(() => expect(view.result.current.groups).toHaveLength(2));
    expect(api.asyncQuestionsPage.mock.calls[2][0]).toMatchObject({ afterRevision: 1, throughRevision: 3 });
    expect(api.asyncQuestionsPage.mock.calls[3][0]).toMatchObject({ afterRevision: null, throughRevision: null });
    await act(async () => stale.resolve(questionPage([savedQuestion(3)], { nextRevision: 3, throughRevision: 3 })));
    expect(view.result.current.groups.map(group => group.identity)).toEqual([savedQuestion().identity, savedQuestion(2).identity]);
  });

  it("keeps a new tail pending when the old watermark consumes the last page slot", async () => {
    const { api, props } = setup();
    api.asyncQuestionsPage.mockImplementation(async request => {
      if (request.afterRevision !== null && request.throughRevision === null) throw new Error("Unbound cursor");
      const tailHead = request.afterRevision === null && api.asyncQuestionsPage.mock.calls.length > 1;
      const through = request.throughRevision ?? (tailHead ? 272 : 256);
      const next = Math.min((request.afterRevision ?? 0) + 16, through);
      return questionPage(next === 272 ? [savedQuestion()] : [], { nextRevision: next, throughRevision: through, hasMore: next < through });
    });
    const view = renderHook(useDirectQuestionHistory, { initialProps: props });
    await waitFor(() => expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(8));
    await waitFor(() => expect(view.result.current.busy).toBe(false));
    view.rerender({ ...props, latestSettled: "turn-2:completed" });
    await waitFor(() => expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(16));
    await waitFor(() => expect(view.result.current.busy).toBe(false));
    expect(view.result.current.nextRevision).toBe(256);
    expect(view.result.current.hasMore).toBe(true);
    act(() => view.result.current.loadMore());
    await waitFor(() => expect(view.result.current.groups).toHaveLength(1));
    expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(18); // fresh head + bounded tail
    expect(api.asyncQuestionsPage.mock.calls[16][0]).toMatchObject({ afterRevision: null, throughRevision: null });
    expect(api.asyncQuestionsPage.mock.calls[17][0]).toMatchObject({ afterRevision: 256, throughRevision: 272 });
    expect(view.result.current.hasMore).toBe(false);
  });

  it("refuses a fresh watermark below the retained cursor", async () => {
    const { api, props } = setup();
    api.asyncQuestionsPage.mockResolvedValueOnce(questionPage([savedQuestion()], { nextRevision: 10, throughRevision: 10 }))
      .mockResolvedValueOnce(questionPage([], { nextRevision: 9, throughRevision: 9 }));
    const view = renderHook(useDirectQuestionHistory, { initialProps: props });
    await waitFor(() => expect(view.result.current.groups).toHaveLength(1));
    view.rerender({ ...props, latestSettled: "turn-2:completed" });
    await waitFor(() => expect(view.result.current.error).toMatch(/changed/));
    expect(view.result.current.groups).toEqual([]);
    expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(2);
  });

  it("bounds retained groups across explicit load-more steps and keeps the limit visible", async () => {
    const { api, props } = setup();
    api.asyncQuestionsPage.mockImplementation(async request => {
      const after = request.afterRevision ?? 0;
      return questionPage(Array.from({ length: 8 }, (_, index) => savedQuestion(after + index + 1)), {
        nextRevision: after + 16, throughRevision: 1024, hasMore: true });
    });
    const view = renderHook(useDirectQuestionHistory, { initialProps: props });
    for (let step = 1; step <= 4; step++) {
      await waitFor(() => expect(view.result.current.groups).toHaveLength(step * 64));
      await waitFor(() => expect(view.result.current.busy).toBe(false));
      if (step < 4) act(() => view.result.current.loadMore());
    }
    expect(view.result.current.limited).toBe(true);
    expect(view.result.current.hasMore).toBe(false);
    act(() => view.result.current.loadMore());
    view.rerender({ ...props, latestSettled: "turn-2:completed" });
    expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(32);
    expect(view.result.current.groups).toHaveLength(256);
  });

  it("discards A→B→A late pages rather than accepting an old matching scope", async () => {
    const { api, props } = setup(); const stale = deferredQuestion<DirectQuestionPage>();
    api.asyncQuestionsPage.mockReturnValueOnce(stale.promise)
      .mockResolvedValueOnce(questionPage([], { projectId: "project-b", conversationId: "conversation-b" }))
      .mockResolvedValueOnce(questionPage([savedQuestion(2)]));
    const view = renderHook(useDirectQuestionHistory, { initialProps: props });
    view.rerender({ ...props, projectId: "project-b", conversationId: "conversation-b" });
    view.rerender(props);
    await waitFor(() => expect(view.result.current.groups[0]?.identity).toBe(savedQuestion(2).identity));
    await act(async () => stale.resolve(questionPage([savedQuestion()])));
    expect(view.result.current.groups.map(group => group.identity)).toEqual([savedQuestion(2).identity]);
  });

  it.each(["active", "accessAvailable"] as const)("clears display and invalidates a pending read when %s becomes false", async field => {
    const { api, props } = setup(); const stale = deferredQuestion<DirectQuestionPage>();
    const view = renderHook(useDirectQuestionHistory, { initialProps: props });
    await waitFor(() => expect(view.result.current.groups).toHaveLength(1));
    api.asyncQuestionsPage.mockReturnValueOnce(stale.promise);
    act(() => view.result.current.refresh());
    view.rerender({ ...props, [field]: false });
    expect(view.result.current.groups).toEqual([]);
    await act(async () => stale.resolve(questionPage([savedQuestion(2)])));
    expect(view.result.current.groups).toEqual([]);
    view.rerender(props);
    await waitFor(() => expect(view.result.current.groups[0]?.identity).toBe(savedQuestion().identity));
  });

  it("clears prior evidence after access failure and permits an explicit fresh scan", async () => {
    const { api, props } = setup(); const view = renderHook(useDirectQuestionHistory, { initialProps: props });
    await waitFor(() => expect(view.result.current.groups).toHaveLength(1));
    api.asyncQuestionsPage.mockRejectedValueOnce(new Error("revoked secret detail"));
    view.rerender({ ...props, latestSettled: "turn-2:completed" });
    await waitFor(() => expect(view.result.current.error).toMatch(/could not be read/));
    expect(view.result.current.groups).toEqual([]);
    expect(view.result.current.error).not.toContain("secret");
    act(() => view.result.current.refresh());
    await waitFor(() => expect(view.result.current.groups).toHaveLength(1));
    expect(api.asyncQuestionsPage).toHaveBeenLastCalledWith(expect.objectContaining({ afterRevision: null, throughRevision: null }));
  });

  it("deduplicates exact immutable references and rejects changed content for the same reference", async () => {
    const { api, props } = setup();
    api.asyncQuestionsPage.mockResolvedValueOnce(questionPage([savedQuestion(), savedQuestion()], { nextRevision: 1, throughRevision: 2, hasMore: true }))
      .mockResolvedValueOnce(questionPage([savedQuestion()], { nextRevision: 2, throughRevision: 2 }));
    const view = renderHook(useDirectQuestionHistory, { initialProps: props });
    await waitFor(() => expect(view.result.current.loaded && !view.result.current.busy).toBe(true));
    expect(view.result.current.groups).toHaveLength(1);
    api.asyncQuestionsPage.mockResolvedValueOnce(questionPage([savedQuestion(1, { questions: [{ title: "Changed", options: null }] })], { nextRevision: 3, throughRevision: 3 }));
    view.rerender({ ...props, latestSettled: "turn-2:completed" });
    await waitFor(() => expect(view.result.current.error).toMatch(/changed/));
    expect(view.result.current.groups).toEqual([]);
  });

  it.each(["scope", "watermark", "cursor", "reference", "execution"])("rejects a foreign or inconsistent %s instead of rendering it", async kind => {
    const { api, props } = setup();
    const bad = questionPage([savedQuestion()], { nextRevision: 3, throughRevision: 3 });
    if (kind === "scope") bad.conversationId = "foreign";
    if (kind === "watermark") bad.throughRevision = 4;
    if (kind === "cursor") { bad.nextRevision = 1; bad.hasMore = true; }
    if (kind === "reference") bad.groups[0].rawEvidence.conversationId = "foreign";
    if (kind === "execution") Object.assign(bad, { executionAvailable: true });
    api.asyncQuestionsPage.mockResolvedValueOnce(questionPage([], { nextRevision: 1, throughRevision: 3, hasMore: true })).mockResolvedValueOnce(bad);
    const view = renderHook(useDirectQuestionHistory, { initialProps: props });
    await waitFor(() => expect(view.result.current.error).not.toBeNull());
    expect(view.result.current.groups).toEqual([]);
    expect(api.asyncQuestionsPage).toHaveBeenCalledTimes(2);
  });
});
