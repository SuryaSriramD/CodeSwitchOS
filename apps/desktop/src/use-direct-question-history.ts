import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { DirectChatApi } from "./direct-chat-api";
import type { DirectQuestionEvidenceGroup, DirectQuestionPage, DirectQuestionPageRequest } from "./direct-async-question-api";
import { snapshotDirectQuestionGroup } from "./direct-chat-owner";

const PAGES_PER_STEP = 8;
const BATCHES_PER_PAGE = 16;
const MAX_RETAINED_GROUPS = 256;
const READ_ERROR = "Saved questions could not be read for this conversation. Refresh saved questions to try again.";
const INVALID_PAGE = "Saved question evidence changed or belongs to another selection. Refresh saved questions before using it.";
const integer = (value: unknown): value is number => Number.isSafeInteger(value) && (value as number) >= 0;

export function questionEvidenceKey(group: DirectQuestionEvidenceGroup) {
  return JSON.stringify([group.projectId, group.conversationId,
    group.rawEvidence.commandId, group.rawEvidence.eventId,
    group.assistantEvidence.commandId, group.assistantEvidence.eventId]);
}

interface History {
  groups: DirectQuestionEvidenceGroup[];
  nextRevision: number | null;
  throughRevision: number | null;
  hasMore: boolean;
  unavailableCount: number;
  loaded: boolean;
  busy: boolean;
  error: string | null;
  limited: boolean;
}
const empty = (): History => ({ groups: [], nextRevision: null, throughRevision: null,
  hasMore: false, unavailableCount: 0, loaded: false, busy: false, error: null, limited: false });
interface Scan {
  epoch: number;
  live: boolean;
  pending: boolean;
  initialized: boolean;
  latestSettled: string | null;
  tailRequested: boolean;
  state: History;
}

function pageSnapshot(value: DirectQuestionPage, request: DirectQuestionPageRequest) {
  const bad = () => { throw new Error(INVALID_PAGE); };
  if (!value || value.projectId !== request.projectId || value.conversationId !== request.conversationId
    || value.coverage !== "exactDeliveredHistoricalQuestions" || value.executionAvailable !== false
    || typeof value.hasMore !== "boolean" || !integer(value.unavailableCount)
    || !Array.isArray(value.groups) || value.groups.length > 8
    || !(value.throughRevision === null || integer(value.throughRevision))
    || !(value.nextRevision === null || integer(value.nextRevision))) return bad();
  if (request.throughRevision !== null && value.throughRevision !== request.throughRevision) return bad();
  const after = request.afterRevision ?? 0;
  const next = value.nextRevision ?? 0;
  const through = value.throughRevision ?? 0;
  if (next < after || next > through || (value.hasMore && (next <= after || next >= through))
    || (!value.hasMore && next !== through) || (value.groups.length > 0 && next <= after)) return bad();
  const groups = value.groups.map(group => {
    const copy = snapshotDirectQuestionGroup(group);
    if (!copy || copy.projectId !== request.projectId || copy.conversationId !== request.conversationId) return bad();
    return copy;
  });
  return { ...value, groups };
}

function mergeGroups(prior: DirectQuestionEvidenceGroup[], incoming: DirectQuestionEvidenceGroup[]) {
  const byReference = new Map(prior.map(group => [questionEvidenceKey(group), group]));
  const identities = new Map(prior.map(group => [group.identity, questionEvidenceKey(group)]));
  const generation = prior[0]?.lifecycleGeneration ?? incoming[0]?.lifecycleGeneration;
  for (const group of incoming) {
    const key = questionEvidenceKey(group);
    const old = byReference.get(key);
    if (group.lifecycleGeneration !== generation || (old && JSON.stringify(old) !== JSON.stringify(group))
      || (identities.has(group.identity) && identities.get(group.identity) !== key)) throw new Error(INVALID_PAGE);
    if (!old && byReference.size < MAX_RETAINED_GROUPS) { byReference.set(key, group); identities.set(group.identity, key); }
  }
  return { groups: [...byReference.values()], limited: byReference.size >= MAX_RETAINED_GROUPS };
}

/** A bounded conversation scan, never a separate archive traversal per message. */
export function useDirectQuestionHistory({ api, projectId, conversationId, active, accessAvailable, latestSettled }: {
  api: DirectChatApi;
  projectId: string | null;
  conversationId: string | null;
  active: boolean;
  accessAvailable: boolean;
  latestSettled: string | null;
}) {
  const enabled = !!(active && accessAvailable && projectId && conversationId && api.asyncQuestionsPage);
  const scan = useMemo<Scan>(() => ({ epoch: 0, live: false, pending: false, initialized: false,
    latestSettled: null, tailRequested: false, state: empty() }), [api, projectId, conversationId, enabled]);
  const current = useRef<Scan | null>(null);
  const [published, publish] = useState<{ scan: Scan; state: History }>({ scan, state: scan.state });
  useLayoutEffect(() => {
    current.current = scan; scan.live = true;
    return () => { scan.live = false; scan.epoch++; scan.pending = false; scan.initialized = false; };
  }, [scan]);
  function update(state: History) {
    scan.state = state;
    if (scan.live && current.current === scan) publish({ scan, state });
  }
  function isCurrent(epoch: number) { return enabled && scan.live && current.current === scan && epoch === scan.epoch; }
  async function advance(reset = false) {
    if (!enabled || !scan.live || current.current !== scan || (scan.pending && !reset) || (scan.state.limited && !reset) || !api.asyncQuestionsPage) return;
    const epoch = ++scan.epoch;
    scan.pending = true;
    if (reset) { scan.tailRequested = false; scan.state = empty(); }
    update({ ...scan.state, busy: true, error: null });
    try {
      for (let page = 0; page < PAGES_PER_STEP; page++) {
        if (!isCurrent(epoch)) return;
        const before = scan.state;
        const freshTail = before.loaded && !before.hasMore && before.nextRevision !== null;
        // Native cursors require an explicit frozen watermark. A completed
        // scan first reads the new head, then resumes its retained cursor under
        // that authenticated bound. This head request consumes one page slot.
        const request: DirectQuestionPageRequest = { projectId: projectId!, conversationId: conversationId!,
          afterRevision: freshTail ? null : before.nextRevision, throughRevision: before.hasMore ? before.throughRevision : null,
          limit: BATCHES_PER_PAGE };
        if (!before.hasMore) scan.tailRequested = false;
        const received = await api.asyncQuestionsPage(request);
        if (!isCurrent(epoch)) return;
        const result = pageSnapshot(received, request);
        if (freshTail && before.nextRevision! > (result.throughRevision ?? 0)) throw new Error(INVALID_PAGE);
        const nextRevision = freshTail ? Math.max(before.nextRevision!, result.nextRevision ?? 0) : result.nextRevision;
        const hasMore = freshTail ? (nextRevision ?? 0) < (result.throughRevision ?? 0) : result.hasMore;
        const retained = mergeGroups(before.groups, result.groups);
        update({ ...before, ...retained, nextRevision,
          throughRevision: result.throughRevision, hasMore,
          unavailableCount: freshTail ? Math.max(before.unavailableCount, result.unavailableCount) : before.unavailableCount + result.unavailableCount,
          loaded: true, busy: true, error: null });
        if (retained.limited) break;
        if (!hasMore) {
          if (!scan.tailRequested) break;
          // A turn settled while an earlier watermark was unfinished. Complete
          // that slice first, then read the new tail within this same page budget.
          if (page === PAGES_PER_STEP - 1) break;
          scan.tailRequested = false;
        }
        await new Promise<void>(resolve => window.setTimeout(resolve, 0));
      }
    } catch (cause) {
      if (isCurrent(epoch)) {
        scan.tailRequested = false;
        update({ ...empty(), loaded: true, busy: true, error: cause instanceof Error && cause.message === INVALID_PAGE ? INVALID_PAGE : READ_ERROR });
      }
    } finally {
      if (isCurrent(epoch)) { scan.pending = false; update({ ...scan.state, busy: false }); }
    }
  }
  useEffect(() => {
    if (!enabled) return;
    const first = !scan.initialized;
    const newlySettled = latestSettled !== null && latestSettled !== scan.latestSettled;
    scan.latestSettled = latestSettled;
    if (!first && !newlySettled) return;
    scan.initialized = true;
    if (!first) {
      scan.epoch++; scan.pending = false;
      scan.tailRequested = scan.state.loaded && scan.state.hasMore;
    }
    void advance();
  }, [scan, enabled, latestSettled]);
  const state = enabled && published.scan === scan ? published.state : empty();
  const epoch = scan.epoch;
  return { ...state, enabled, hasMore: !state.limited && (state.hasMore || scan.tailRequested),
    loadMore: () => { if (!scan.state.error && (scan.state.hasMore || scan.tailRequested)) void advance(); },
    refresh: () => { void advance(true); },
    invalidate: () => {
      if (!isCurrent(epoch)) return;
      scan.epoch++; scan.pending = false; scan.tailRequested = false;
      update({ ...empty(), loaded: true, error: "Saved questions need to be read again before adding an answer. Refresh saved questions to continue." });
    },
    isCurrent: (group: DirectQuestionEvidenceGroup) => isCurrent(epoch) && !scan.state.error && !scan.state.busy
      && scan.state.groups.some(current => current.identity === group.identity && questionEvidenceKey(current) === questionEvidenceKey(group)),
  };
}
