import { useMemo } from "react";
import type { DirectChatApi } from "./direct-chat-api";
import type { RecallSelection } from "./recall";
import { ChatArchive } from "./ChatArchive";
export function ConversationRecall({ api, projectId, value, disabled, onChange }: { api: DirectChatApi; projectId: string; value: RecallSelection | null; disabled: boolean; onChange: (value: RecallSelection | null) => void }) {
  const evidenceApi = useMemo(() => ({ transport: "native", searchChatEvidence: api.searchRecallEvidence, readChatEvidenceEvent: api.readRecallEvidence }), [api]);
  if (!api.searchRecallEvidence || !api.readRecallEvidence) return null;
  const items = value?.items ?? [];
  const change = (index: number, field: "pinned" | "excluded", next: boolean) => {
    if (disabled || !value) return;
    onChange({ ...value, items: items.map((item, i) => i === index ? { ...item, [field]: next } : item) });
  };
  return <details className="dc-recall"><summary>Recall for this message{items.length ? ` (${items.length})` : ""}</summary>
    <p>Select exact saved evidence to include as reference data. Your message, selected instructions and current project context take priority. Pins must fit; exclusions win. Provider claims remain claims.</p>
    <fieldset disabled={disabled}><legend>Selected reference budget</legend>
      <label>Recall size<select aria-label="Recall size" value={value?.maxBytes ?? 16384} onChange={event => onChange({ maxBytes: Number(event.target.value), items })}>
        {[8, 16, 32, 64].map(kib => <option key={kib} value={kib * 1024}>{kib} KiB</option>)}
      </select></label>
      {items.map((item, index) => <article key={JSON.stringify(item.source)} aria-label={`Recall source ${index + 1}`}>
        <p>Selected source {index + 1}</p><details><summary>Exact reference</summary><pre>{JSON.stringify(item.source, null, 2)}</pre></details>
        <label><input type="checkbox" checked={item.pinned} onChange={event => change(index, "pinned", event.target.checked)} />Pin source {index + 1}</label>
        <label><input type="checkbox" checked={item.excluded} onChange={event => change(index, "excluded", event.target.checked)} />Exclude source {index + 1}</label>
        <button type="button" onClick={() => onChange({ maxBytes: value!.maxBytes, items: items.filter((_, i) => i !== index) })}>Remove source {index + 1}</button>
      </article>)}
      {!!items.length && <button type="button" onClick={() => onChange(null)}>Clear recall selection</button>}
      <ChatArchive api={evidenceApi} snapshot={{ revision: 0, project: { id: projectId } }} onSelect={exact => {
        if (disabled || exact.projectId !== projectId || items.length >= 32) return;
        const source = { kind: "nativeObservation" as const, pin: { kind: "ordinaryChat" as const, conversationId: exact.event.identity.conversationId, commandId: exact.event.commandId, eventId: exact.event.eventId } };
        if (items.some(item => JSON.stringify(item.source) === JSON.stringify(source))) return;
        onChange({ maxBytes: value?.maxBytes ?? 16384, items: [...items, { source, pinned: false, excluded: false }] });
      }} />
    </fieldset>
    <p>{items.length}/32 sources. The native turn records exact inclusions and omissions after reserving space for required input. If a selected original changed or is unavailable, preparation stops.</p>
  </details>;
}
