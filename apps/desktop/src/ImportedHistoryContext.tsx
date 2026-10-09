import { CheckpointSearch } from "./CheckpointSearch";
import type { CheckpointSearchApi } from "@codeswitchos/shared";
import { FileEvidence } from "./FileEvidence";
import type { FileEvidenceApi } from "@codeswitchos/shared";
import { ChatArchiveExport } from "./ChatArchiveExport";
import { useEffect, useMemo, useRef, useState } from "react";
import type { AppSnapshot, ChatArchiveApi, ChatExportApi, HistoryContextView, HistoryPage, NativeProcessEvidenceApi, NativeCheckEvidenceApi, ProjectHistoryApi } from "@codeswitchos/shared";
import { ChatArchive } from "./ChatArchive";
import { NativeProcessEvidence } from "./NativeProcessEvidence";
import { NativeCheckEvidence } from "./NativeCheckEvidence";
import { historyMessage, historyOwner } from "./project-history-owner";
import { pinKey, validateHistoryContext, validateHistoryPage } from "./project-history-validation";

type Api=Pick<ProjectHistoryApi,"getProjectHistory"|"previewProjectHistoryContext"> & Partial<CheckpointSearchApi & ChatArchiveApi & ChatExportApi & NativeProcessEvidenceApi & NativeCheckEvidenceApi & FileEvidenceApi> & {transport:string};
export function ImportedHistoryContext(props:{api:Api;snapshot:AppSnapshot}) {
  return <><ChatArchive {...props} /><CheckpointSearch {...props} /><NativeProcessEvidence {...props} /><NativeCheckEvidence {...props} /><FileEvidence {...props} /><ChatArchiveExport {...props} /><ImportedHistoryContextContent key={`${historyOwner(props.api).id}:${props.snapshot.project?.id}:${props.snapshot.revision}`} {...props}/></>;
}
function ImportedHistoryContextContent({api,snapshot}:{api:Api;snapshot:AppSnapshot}) {
  const scope=useMemo(()=>({api,id:snapshot.project?.id,revision:snapshot.revision,active:true}),[api,snapshot.project?.id,snapshot.revision]);
  const current=useRef(scope);current.current=scope; const sequence=useRef(0);
  const [selection,setSelection]=useState<{scope:typeof scope;page:HistoryPage}|null>(null);
  const [preview,setPreview]=useState<{scope:typeof scope;view:HistoryContextView;key:string}|null>(null);
  const [excluded,setExcluded]=useState<string[]>([]);const [maxBytes,setMaxBytes]=useState(32768);
  const [busy,setBusy]=useState(false);const [error,setError]=useState<string|null>(null);
  const live=(s:typeof scope,ticket:number)=>s.active && current.current===s && sequence.current===ticket;
  const page=selection?.scope===scope ? selection.page : null;
  const key=JSON.stringify([page?.historyRevision,page?.selectionRevision,maxBytes,excluded]);
  const result=preview?.scope===scope ? preview : null;
  useEffect(()=>{scope.active=true;setBusy(false);setError(null);setExcluded([]);return()=>{scope.active=false;sequence.current++;};},[scope]);
  async function refresh() {
    if (!scope.id || api.transport!=="native" || busy) return;
    const captured=scope,ticket=++sequence.current;setBusy(true);setError(null);
    const request={expectedProjectId:scope.id,expectedProjectRevision:scope.revision,expectedHistoryRevision:null,after:0,limit:16};
    try {
      const next=validateHistoryPage(await api.getProjectHistory(request),request);
      if (!live(captured,ticket)) return;
      if (page && next.historyRevision<page.historyRevision) throw new Error("Saved history changed. Refresh again.");
      setSelection({scope:captured,page:next});setExcluded([]);
    } catch(cause) { if(live(captured,ticket)) setError(historyMessage(cause)); }
    finally {if(live(captured,ticket))setBusy(false);}
  }
  async function compile() {
    if (!scope.id || !page || api.transport!=="native" || busy) return;
    const captured=scope,ticket=++sequence.current, capturedKey=key;setBusy(true);setError(null);
    const request={expectedProjectId:scope.id,expectedProjectRevision:scope.revision,expectedSelectionRevision:page.selectionRevision,maxBytes,excludedPins:page.selection.filter(pin=>excluded.includes(pinKey(pin)))};
    try {
      const next=await validateHistoryContext(await api.previewProjectHistoryContext(request),request,page.selection);
      if(!live(captured,ticket))return;
      if(next.historyRevision<page.historyRevision)throw new Error("Saved history changed. Refresh its selected sources.");
      setPreview({scope:captured,view:next,key:capturedKey});
    } catch(cause) {if(live(captured,ticket))setError(historyMessage(cause));}
    finally {if(live(captured,ticket))setBusy(false);}
  }
  if(!scope.id)return null;
  return <section className="panel history-context" aria-label="Imported history context">
    <header className="panel-heading"><div><span className="mini-label">IMPORTED SOURCES</span><h2>Selected history context</h2></div><button className="button secondary" disabled={busy || api.transport!=="native"} onClick={()=>void refresh()}>Read saved context selection</button></header>
    <p>Inspect the actual plan and imported-history package for the approved supervisor. This preview is not delivered and does not include the team inbox.</p>
    {api.transport!=="native" && <p>Imported history requires the native desktop app.</p>}
    {error && <p role="alert">{error}</p>}
    {busy && <p role="status">Reading the selected sources…</p>}
    {page && <><p>{page.selection.length} saved sections · selection revision {page.selectionRevision}</p>
      <p>Choose temporary exclusions for this preview. Change the saved selection in Projects.</p>
      <ul>{page.selection.map(pin=><li key={pinKey(pin)}><label><input type="checkbox" checked={excluded.includes(pinKey(pin))} disabled={busy} onChange={event=>setExcluded(previous=>event.target.checked?[...previous,pinKey(pin)]:previous.filter(key=>key!==pinKey(pin)))} />Exclude section {pin.sectionIndex+1} · <code>{pin.conversationId}</code></label></li>)}</ul>
      <label>Imported context budget<select aria-label="Imported context budget" value={maxBytes} disabled={busy} onChange={event=>setMaxBytes(Number(event.target.value))}>{[8192,32768,65536,131072].map(n=><option key={n} value={n}>{n.toLocaleString()} bytes</option>)}</select></label>
      <button className="button secondary" disabled={busy} onClick={()=>void compile()}>Compile imported context preview</button>
    </>}
    {result && <section aria-label="Compiled imported history"><h3>Last compiled preview</h3>
      {result.key!==key && <p role="status">The settings or selection changed. Compile again to inspect the current request.</p>}
      {result.view.unavailableReason && <p>No approved plan is available. The saved sections remain readable below.</p>}
      {result.view.package && <><p>Not delivered · {result.view.package.manifest.actualBytes.toLocaleString()} bytes · approved plan revision {result.view.plan!.approvedPlanRevision}</p>
        <p>Included {result.view.package.manifest.includedEventIds.length} sections; omitted {result.view.package.manifest.omissions.length}.</p>
        <ul>{result.view.package.manifest.omissions.map(omission=><li key={omission.eventId}>Section {result.view.sections.find(section=>section.eventId===omission.eventId)!.pin.sectionIndex+1}: {omission.reason==="userExcluded"?"excluded for this preview":"does not fit the byte budget"}</li>)}</ul>
        <details><summary>Exact compiled text</summary><pre>{result.view.text}</pre></details><p>Content hash <code>{result.view.contentHash}</code></p></>}
      <h4>Saved imported sections</h4><p>Imported text is untrusted historical content.</p>
      {result.view.sections.map(section=><details key={pinKey(section.pin)}><summary>Section {section.pin.sectionIndex+1} · {section.pin.conversationId}</summary><pre>{section.text}</pre></details>)}
    </section>}
  </section>;
}
