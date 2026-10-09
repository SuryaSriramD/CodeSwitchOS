import { useEffect, useRef, useState } from "react";
import type { SkillSaveHistoryPage, SkillSaveHistoryRequest, SkillSaveReceipt } from "@codeswitchos/shared";
import type { SkillsApi } from "./skills-hub-owner";
import { skillsMessage } from "./skills-hub-owner";
import { acceptHistoryReceipt, validateSkillSaveHistory } from "./skills-save-history";

/** Read-only history; deliberately holds no reference to saveSkillBundle. */
export function SkillSaveHistory({ api, projectId, projectRevision }: { api: Pick<SkillsApi, "transport" | "getSkillSaveHistory" | "inspectSkillSaveHistory">; projectId: string | null; projectRevision: number }) {
  const key = `${projectId}:${projectRevision}:${api.transport}`;
  const readHistory = api.getSkillSaveHistory, readStatus = api.inspectSkillSaveHistory;
  const life = useRef({ key, api, readHistory, readStatus, epoch: 0, serial: 0, active: true });
  if (life.current.key !== key || life.current.api !== api || life.current.readHistory !== readHistory || life.current.readStatus !== readStatus) {
    life.current.key = key; life.current.api = api; life.current.readHistory = readHistory; life.current.readStatus = readStatus;
    life.current.epoch++; life.current.serial++;
  }
  const epoch = life.current.epoch;
  const [state, setState] = useState<{ epoch: number; page: SkillSaveHistoryPage | null; selected: SkillSaveReceipt | null; busy: boolean; error: string | null }>({ epoch, page: null, selected: null, busy: false, error: null });
  const current = state.epoch === epoch ? state : { epoch, page: null, selected: null, busy: false, error: null };
  useEffect(() => { life.current.active = true; return () => { life.current.active = false; life.current.serial++; }; }, []);
  const native = api.transport === "native";
  function ticket() {
    const serial = ++life.current.serial, expectedEpoch = epoch;
    return () => life.current.active && life.current.epoch === expectedEpoch && life.current.serial === serial && life.current.api === api && life.current.readHistory === readHistory && life.current.readStatus === readStatus && api.getSkillSaveHistory === readHistory && api.inspectSkillSaveHistory === readStatus && api.transport === "native";
  }
  async function load(more: boolean) {
    if (!native || !projectId || current.busy || (more && !current.page?.nextCursor)) return;
    const request: SkillSaveHistoryRequest = { projectId, cursor: more ? current.page!.nextCursor : null };
    const valid = ticket();
    setState({ ...current, busy: true, selected: null, error: null });
    try {
      const page = validateSkillSaveHistory(await readHistory.call(api, request), request);
      if (valid()) setState({ epoch, page, selected: null, busy: false, error: null });
    } catch (e) { if (valid()) setState({ ...current, selected: null, busy: false, error: skillsMessage(e) }); }
  }
  async function inspect() {
    const selected = current.selected;
    if (!native || !selected || current.busy) return;
    const valid = ticket(); setState({ ...current, busy: true, error: null });
    try {
      const receipt = acceptHistoryReceipt(await readStatus.call(api, selected.request), selected);
      if (valid()) setState({ ...current, selected: receipt, busy: false, error: null });
    } catch (e) { if (valid()) setState({ ...current, busy: false, error: skillsMessage(e) }); }
  }
  return <section aria-label="Past Skills saves">
    <h3>Past Skills saves</h3>
    <p>Read saved outcomes for this project, including after restarting the app. Checking history never opens a destination or writes a file.</p>
    <button disabled={!native || !projectId || current.busy} onClick={() => void load(false)}>Read save history</button>
    {current.busy && <p role="status">Reading saved Skills outcomes…</p>}
    {current.error && <p role="alert">{current.error}</p>}
    {current.page && <>
      <p>Saved events only. Missing records may be unavailable; an empty page does not prove that no save occurred.</p>
      {!current.page.entries.length && <p>No save receipt on this page.</p>}
      <ul>{current.page.entries.map(row => <li key={row.eventSequence}>
        {row.receipt ? <button disabled={current.busy} onClick={() => { life.current.serial++; setState({ ...current, selected: row.receipt, error: null }); }}>
          {row.receipt.request.reference.namespace}/{row.receipt.request.reference.name} · {row.receipt.request.saveRequestId}
        </button> : <span>Saved record {row.eventSequence} is unavailable.</span>}
      </li>)}</ul>
      {current.page.nextCursor && <button disabled={current.busy} onClick={() => void load(true)}>Next save history page</button>}
    </>}
    {current.selected && <div aria-label="Selected historical save">
      <p>{description(current.selected)}</p>
      <p>Original request {current.selected.request.saveRequestId} · {current.selected.contentHash}</p>
      <button disabled={!native || current.busy} onClick={() => void inspect()}>Check this save</button>
      <p>This receipt does not verify the current exported file or resume an interrupted save.</p>
    </div>}
  </section>;
}
function description(receipt: SkillSaveReceipt): string {
  switch (receipt.stage) {
    case "saved": return `Saved ${receipt.fileName} (${receipt.writtenBytes} bytes).`;
    case "cancelled": return "Save was cancelled before creating a file.";
    default: return "The original save is unresolved. A file may remain; this history view cannot resume it.";
  }
}
