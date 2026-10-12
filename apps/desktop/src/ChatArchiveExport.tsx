import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { AppSnapshot, ChatExportApi, ChatExportCheckpointSelector, ChatExportMemoryInput, ChatExportContext, ChatExportInspectRequest, ChatExportOperation, ChatExportPage } from "@codeswitchos/shared";
import { chatExportOwner, exportSource, sameExportSource, captureExportSource } from "./chat-export-owner";
import { historyOwner } from "./project-history-owner";
import { acceptExportUpdate, sameMemorySelection, matchesMemoryInput, exportOperationSettled, sameCheckpointSelection, sameCheckpointSelector, validateChatExportContext, validateChatExportOperation, validateChatExportPage } from "./chat-export-validation";

type Api = Partial<ChatExportApi> & { transport: string };
export function ChatArchiveExport({ api, snapshot }: { api: Api; snapshot: AppSnapshot }) {
  if (!snapshot.project || !api.getChatExportContext) return null;
  return <ExportContent key={`${historyOwner(api).id}:${snapshot.project.id}`} api={api} projectId={snapshot.project.id} snapshotRevision={snapshot.revision} />;
}
export function CheckpointArchiveExport({ api, projectId, snapshotRevision, checkpoint, enabled, observationGeneration }: {
  api: Api; projectId: string; snapshotRevision: number; checkpoint: ChatExportCheckpointSelector | null; enabled: boolean; observationGeneration: number;
}) {
  return <ExportContent key={`${historyOwner(api).id}:${projectId}`} api={api} projectId={projectId} snapshotRevision={snapshotRevision}
    selectedCheckpoint={{ checkpoint, enabled, observationGeneration }} />;
}
export function MemoryArchiveExport({ api, projectId, snapshotRevision, selection, enabled }: { api: Api; projectId: string; snapshotRevision: number; selection: ChatExportMemoryInput; enabled: boolean }) {
 return <ExportContent key={`${historyOwner(api).id}:${projectId}`} api={api} projectId={projectId} snapshotRevision={snapshotRevision} selectedMemory={{selection,enabled}} />;
}
function ExportContent({ api, projectId, snapshotRevision, selectedCheckpoint, selectedMemory }: { api: Api; projectId: string; snapshotRevision: number;
  selectedMemory?: { selection: ChatExportMemoryInput; enabled: boolean };
  selectedCheckpoint?: { checkpoint: ChatExportCheckpointSelector | null; enabled: boolean; observationGeneration: number } }) {
  const { selected, unresolved, observed, approved, cancelAttempt, previewSelections, memorySelections, sources } = chatExportOwner(api, projectId);
  const [context, setContext] = useState<ChatExportContext | null>(null), [operation, setOperation] = useState<ChatExportOperation | null>(null);
  const [page, setPage] = useState<ChatExportPage | null>(null), [unknown, setUnknown] = useState<ChatExportInspectRequest | null>(() => selected.current ? { projectId, operationId: selected.current } : null);
  const [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null), [cancelPending, setCancelPending] = useState(!!cancelAttempt.current && !!unresolved.current);
  const active = useRef(true), pending = useRef(false), inspecting = useRef<object | null>(null), epoch = useRef(0);
  const displaySource = useRef(exportSource(api));
  const accessEpoch = useRef(0), lastSnapshotRevision = useRef(snapshotRevision);
  const sourceKey = JSON.stringify([selectedCheckpoint ?? null, selectedMemory ?? null]), priorSource = useRef(sourceKey);
  const submission = useRef<string | null>(null), native = api.transport === "native";
  useEffect(() => { active.current = true; return () => { active.current = false; }; }, []);
  const current = (access: number) => active.current && accessEpoch.current === access && sameExportSource(displaySource.current, exportSource(api));
  const live = (id: string, access: number) => current(access) && selected.current === id;
  function invalidateDisplay() {
    accessEpoch.current++; inspecting.current = null;
    setOperation(null); setContext(null); setPage(null);
    if (selected.current) setUnknown({ projectId, operationId: selected.current });
  }
  useLayoutEffect(() => {
    const next=exportSource(api); if (sameExportSource(displaySource.current,next)) return;
    displaySource.current=next; invalidateDisplay(); epoch.current++; submission.current=null; pending.current=false; setBusy(false);
  });
  useLayoutEffect(() => {
    if (lastSnapshotRevision.current === snapshotRevision) return;
    lastSnapshotRevision.current = snapshotRevision;
    invalidateDisplay(); epoch.current++; submission.current = null;
    pending.current = false; setBusy(false);
    // Request IDs, revision floors and unconfirmed Stop attempts survive a
    // same-project snapshot change. Only a fresh native read restores content.
  }, [snapshotRevision]);
  useLayoutEffect(() => {
    if (priorSource.current === sourceKey) return;
    priorSource.current = sourceKey;
    invalidateDisplay(); epoch.current++; submission.current = null; pending.current = false; setBusy(false);
    // The original pending export lives in the shared API/project owner, not
    // this selected Context row. Inspection remains available after navigation.
  }, [sourceKey]);
  const message = (cause: unknown) => cause instanceof Error ? cause.message : "The export could not be confirmed. Inspect the original operation.";
  function retained(next: ChatExportOperation) {
    const requestedMemory = memorySelections.current.get(next.operationId);
    if (requestedMemory && (next.operationKind !== "preview" || !matchesMemoryInput(next.memory, requestedMemory))) throw new Error("The original memory export selection changed.");
    const requested = previewSelections.current.get(next.operationId);
    if (requested && (next.operationKind !== "preview" || next.checkpoints?.count !== 1
      || !sameCheckpointSelector(next.checkpoints.selectors[0], requested))) throw new Error("The export preview does not match the selected checkpoint.");
    const seal = approved.current.get(next.operationId);
    if (seal && (next.operationKind !== "save" || next.lifecycleGeneration !== seal.lifecycleGeneration || next.watermark !== seal.throughSequence || !sameCheckpointSelection(next.checkpoints, seal.checkpoints) || !sameMemorySelection(next.memory, seal.memory) || next.phase === "saved" && next.seal.previewDigest !== seal.previewDigest)) throw new Error("This export receipt does not match the preview you approved. Inspect the original operation.");
    if (!acceptExportUpdate(observed.current.get(next.operationId) ?? null, next)) return;
    observed.current.set(next.operationId, next); setOperation(next); setUnknown(null);
    const attempt = cancelAttempt.current;
    if (attempt?.operationId === next.operationId && next.controlRevision > attempt.expectedRevision && next.phase !== "cancelRequested" && !exportOperationSettled(next)) {
      // The old expected revision can no longer commit. Only a new explicit
      // click may create a replacement Stop request at this later revision.
      cancelAttempt.current = null; setCancelPending(false);
    }
    if (exportOperationSettled(next)) { setCancelPending(false); if (unresolved.current === next.operationId) unresolved.current = null; }
  }
  async function action(run: () => Promise<void>) {
    if (!native || pending.current) return;
    if (!sameExportSource(displaySource.current,exportSource(api))) { invalidateDisplay(); setError("The native export source changed. Inspect the original operation before continuing."); return; }
    pending.current = true; setBusy(true); setError(null); const ticket = ++epoch.current, access = accessEpoch.current;
    try { if (!current(access)) throw new Error("The native export source changed. Inspect the original operation before continuing."); await run(); }
    catch (cause) { if (current(access) && ticket === epoch.current) { setError(message(cause)); invalidateDisplay(); } }
    finally { if (ticket === epoch.current) { submission.current = null; pending.current = false; if (active.current) setBusy(false); } }
  }
  function begin(captured = captureExportSource(api)) {
    if (!sameExportSource(captured.signature, exportSource(api)) || !current(accessEpoch.current)) throw new Error("The native export source changed.");
    if (unresolved.current) throw new Error("Inspect the original export before starting another request.");
    const requestId = crypto.randomUUID(); sources.current.set(requestId,captured); unresolved.current = requestId; selected.current = requestId; submission.current = requestId;
    setOperation(null); setCancelPending(false); cancelAttempt.current = null;
    const identity = { projectId, operationId: requestId }; setUnknown(identity); return { requestId, identity };
  }
  async function preview() {
    if (!api.getChatExportContext || (selectedMemory ? !selectedMemory.enabled || !api.previewMemoryExport : selectedCheckpoint ? !selectedCheckpoint.enabled || !selectedCheckpoint.checkpoint || !api.previewCheckpointExport : !api.previewChatExport)) return;
    await action(async () => {
      const access = accessEpoch.current;
      const captured=captureExportSource(api);
      const value = validateChatExportContext(await captured.api.getChatExportContext!({ projectId }), projectId);
      if (!current(access)) return; setContext(value);
      if (!value.available) throw new Error("This project is not currently available for export.");
      const { requestId, identity } = begin(captured);
      const request = { projectId, requestId, expectedRevision: 0 as const, expectedLifecycleGeneration: value.lifecycleGeneration };
      const selected = selectedCheckpoint?.checkpoint ? structuredClone(selectedCheckpoint.checkpoint) : undefined;
      // Retain an independent exact requested selection before IPC. A lost
      // reply and remounted inspection must validate the same original source.
      if (selected) previewSelections.current.set(requestId, structuredClone(selected));
      const memory = selectedMemory ? structuredClone(selectedMemory.selection) : undefined;
      if (memory) memorySelections.current.set(requestId, structuredClone(memory));
      const next = validateChatExportOperation(await (memory ? captured.api.previewMemoryExport!({...request,...memory}) : selected
        ? captured.api.previewCheckpointExport!({ ...request, checkpoints: [selected] }) : captured.api.previewChatExport!(request)), identity);
      if (selected && (next.checkpoints?.count !== 1 || !sameCheckpointSelector(next.checkpoints.selectors[0], selected))) throw new Error("The export preview does not match the selected checkpoint.");
      if (live(requestId, access)) retained(next);
    });
  }
  async function save() {
    if (!operation || operation.phase !== "ready" || !api.saveChatExport || unknown) return;
    const preview = operation;
    await action(async () => {
      const access = accessEpoch.current;
      const original=sources.current.get(preview.operationId);
      if (original && !sameExportSource(original.signature, exportSource(api))) throw new Error("The preview belongs to a different native source; it cannot authorize this save.");
      const captured=captureExportSource(api);
      const { requestId, identity } = begin(captured); approved.current.set(requestId, preview.seal);
      const next = validateChatExportOperation(await captured.api.saveChatExport!({ projectId, requestId, expectedRevision: 0, expectedLifecycleGeneration: preview.lifecycleGeneration, previewOperationId: preview.operationId, expectedPreviewRevision: preview.controlRevision, previewDigest: preview.seal.previewDigest }), identity);
      if (live(requestId, access)) retained(next);
    });
  }
  async function inspect(identity = unknown ?? (operation ? { projectId, operationId: operation.operationId } : null), automatic = false) {
    if (!identity || automatic && inspecting.current || unresolved.current && unresolved.current !== identity.operationId) return;
    const originalSource=sources.current.get(identity.operationId);
    if (!(originalSource?.api.inspectChatExport ?? api.inspectChatExport) || (originalSource?.api.transport ?? api.transport) !== "native") return;
    const ticket = {}; inspecting.current = ticket; selected.current = identity.operationId; const access = accessEpoch.current;
    try {
      let captured=sources.current.get(identity.operationId);
      if (!captured) { captured=captureExportSource(api); sources.current.set(identity.operationId,captured); }
      if (!captured.api.inspectChatExport) throw new Error("Original native inspection is unavailable.");
      const response = await captured.api.inspectChatExport(identity);
      if (response === null) throw new Error("The original request has no saved operation yet. It may still be arriving; inspect it again before starting another export.");
      const next = validateChatExportOperation(response, identity);
      if (live(identity.operationId, access) && inspecting.current === ticket) {
        retained(next); setError(null);
        // A durable observation can replace a lost submission reply without
        // resending that submission or cancelling an unrelated list request.
        if (submission.current === identity.operationId) { submission.current = null; epoch.current++; pending.current = false; setBusy(false); }
      }
    } catch (cause) { if (live(identity.operationId, access) && inspecting.current === ticket) { invalidateDisplay(); setUnknown(identity); setError(message(cause)); } }
    finally { if (inspecting.current === ticket) inspecting.current = null; }
  }
  async function cancel() {
    if (!operation || exportOperationSettled(operation)) return;
    const stop=sources.current.get(operation.operationId)?.api.cancelChatExport ?? api.cancelChatExport;
    if (!stop) return;
    if (selected.current !== operation.operationId || unresolved.current && unresolved.current !== operation.operationId) {
      setError("The selected export changed. Inspect the original request before stopping it."); return;
    }
    const identity = { projectId, operationId: operation.operationId };
    const request = cancelAttempt.current?.operationId === operation.operationId ? cancelAttempt.current : { ...identity, requestId: crypto.randomUUID(), expectedRevision: operation.controlRevision };
    cancelAttempt.current = request; unresolved.current = identity.operationId; setCancelPending(true); setUnknown(identity); const access = accessEpoch.current;
    try { const next = validateChatExportOperation(await stop(request), identity); if (live(identity.operationId, access) && cancelAttempt.current === request) retained(next); }
    catch (cause) { if (live(identity.operationId, access) && cancelAttempt.current === request) setError(message(cause)); }
  }
  async function list(next = false) {
    if (!api.listChatExportOperations || next && !page) return;
    await action(async () => {
      const access = accessEpoch.current;
      const request = { projectId, afterOperationId: next ? page!.nextOperationId : null, throughOperationId: next ? page!.throughOperationId : null, limit: 8 };
      const result = validateChatExportPage(await api.listChatExportOperations!(request), request); if (current(access)) setPage(result);
    });
  }
  useEffect(() => {
    if (!native || !operation || exportOperationSettled(operation)) return;
    const identity = { projectId, operationId: operation.operationId };
    const timer = window.setInterval(() => { if (active.current && selected.current === identity.operationId) void inspect(identity, true); }, 1000);
    return () => window.clearInterval(timer);
  }, [native, operation?.operationId, operation?.phase]);
  const running = operation && !exportOperationSettled(operation);
  return <section className="panel history-context" aria-label={selectedMemory ? "Memory archive export" : selectedCheckpoint ? "Checkpoint archive export" : "Chat archive export"}>
    <header className="panel-heading"><h2>{selectedMemory ? "Export selected memory evidence" : selectedCheckpoint ? "Export selected checkpoint evidence" : "Export saved project evidence"}</h2></header>
    <p>Create one uncompressed tar archive containing JSONL history, retained raw evidence and an omission manifest. Review its coverage before choosing a destination.</p>
    <p>The archive is unencrypted and may contain private conversation content after credential redaction. Copies and backups remain separate from later project deletion.</p>
    {!native && <p>Exports require the native desktop app.</p>}
    {selectedMemory && <p>Include the selected active learning revision and historical control versions with supported event evidence. Unselected memory and source bodies of historical controls are omitted. The selection is checked again before saving.</p>}
    {selectedCheckpoint && <p>Include this one selected checkpoint, together with supported event evidence. The native limit is 16 selected checkpoints and 1 MiB of normalized checkpoint evidence. Other checkpoints and active learned memory are omitted.</p>}
    <button className="button secondary" disabled={!native || busy || !!unknown || !!running || (selectedMemory ? !selectedMemory.enabled || !api.previewMemoryExport : selectedCheckpoint ? !selectedCheckpoint.enabled || !selectedCheckpoint.checkpoint || !api.previewCheckpointExport : !api.previewChatExport)} onClick={() => void preview()}>{selectedMemory ? "Preview selected memory export" : selectedCheckpoint ? "Preview export with selected checkpoint" : "Preview project export"}</button>
    <button className="button secondary" disabled={!native || busy || !api.listChatExportOperations} onClick={() => void list()}>Find previous export operations</button>
    {busy && <p role="status">Reading the original export operation…</p>}{error && <p role="alert">{error}</p>}
    {unknown && <p>The original request is {unknown.operationId}. Its outcome is not confirmed; inspection does not start another export.</p>}
    {(operation || unknown) && <button className="button secondary" disabled={!(sources.current.get(selected.current ?? "")?.api.inspectChatExport ?? api.inspectChatExport)} onClick={() => void inspect()}>Inspect original export status</button>}
    {operation && <section aria-label="Selected export operation">
      <p>Operation {operation.operationId}: {operation.phase}</p><p>{operation.progress.totals.events} observations read; {operation.progress.writtenBytes} archive bytes written.</p>
      {running && <button className="button secondary" disabled={operation.phase === "cancelRequested" || !(sources.current.get(operation.operationId)?.api.cancelChatExport ?? api.cancelChatExport)} onClick={() => void cancel()}>{cancelPending ? "Retry unconfirmed Stop" : "Stop export"}</button>}
      {operation.phase === "cancelRequested" && <p>Waiting for the original export to acknowledge Stop. A native file dialog may still need to be cancelled.</p>}
      {operation.memory && <p>{operation.progress.memory?.afterIndex ?? 0} of {operation.memory.count} selected memory entries read ({operation.memory.normalizedBytes} normalized bytes). Historical controls do not imply current inclusion.</p>}
      {operation.checkpoints && <p>{operation.progress.checkpoints?.afterIndex ?? 0} of {operation.checkpoints.count} explicitly selected checkpoints read ({operation.checkpoints.normalizedBytes} normalized bytes). This original selection is independent of the currently displayed conversation.</p>}
      {operation.phase === "ready" && <>
        <p>{operation.seal.totals.events} observations through event {operation.seal.throughSequence}; {operation.seal.totals.capturedRawReferences} retained raw references. Newer evidence is excluded.</p>
        <ul>{operation.seal.domainCoverage.map((item, index) => <li key={index}>{item.domain}: {item.status}. {item.reason}</li>)}</ul><ul>{operation.seal.omissions.map((item, index) => <li key={index}>{item}</li>)}</ul>
        <button className="button primary" disabled={busy || !!unknown || !api.saveChatExport} onClick={() => void save()}>Choose destination and export this preview</button>
      </>}
      {operation.phase === "saved" && <><p>Saved {operation.seal.fileName}: {operation.seal.writtenBytes} archive bytes across {operation.seal.partCount} parts and {operation.seal.retainedBlobFiles} raw evidence members.</p><p>Manifest SHA-256: <code>{operation.seal.manifestSha256}</code></p></>}
      {(operation.phase === "failed" || operation.phase === "interrupted") && <p>{operation.reason}</p>}
      {"partial" in operation && operation.partial && <p>A partial archive may remain for inspection. It is not a completed export and will not be overwritten or resumed automatically.</p>}
    </section>}
    {!operation && context && <ul>{context.domainCoverage.map((item, index) => <li key={index}>{item.domain}: {item.status}. {item.reason}</li>)}</ul>}
    {page && <section aria-label="Previous export operations"><p>This is a live page of saved operations. Refresh to discover newer requests.</p><ul>{page.operations.map(item => <li key={item.operationId}>{item.operationKind} · {item.phase} · {item.operationId} <button className="button secondary" disabled={busy || !!unresolved.current && unresolved.current !== item.operationId} onClick={() => void inspect({ projectId, operationId: item.operationId })}>Inspect saved export</button></li>)}</ul>{page.hasMore && <button className="button secondary" disabled={busy} onClick={() => void list(true)}>Next export page</button>}</section>}
  </section>;
}
