import {useCallback, useEffect, useRef, useState} from "react";
import {invoke} from "@tauri-apps/api/core";
import type {WorkingCopyBinding} from "@codeswitchos/shared";
import {PeerIntegration} from "../integration/PeerIntegration";

export interface ActivityEvent {
  id:string; projectId:string; sequence:number; runId:string|null;
  kind:"started"|"progress"|"intention"|"filesChanged"|"checkResult"|"decision"|"blocker"|"result"|"stopped";
  text:string; affectedPaths:string[]; evidenceRefs:string[]; recordedAt:string;
}
export interface ActivityRun {
  runId:string;projectId:string;conversationId:string;taskId:string|null;parentRunId:string|null;
  provider:"claude"|"codex";workingCopy:WorkingCopyBinding;objective:string;dependsOn:string[];parallelEnabled:boolean;
  phase:"queued"|"running"|"completed"|"failed"|"stopped"|"recoveryRequired";
  latestProgress:string;affectedPaths:string[];deliveredThroughSequence:number;acknowledgedThroughSequence:number;
  delivery:{contextScope?:"project"|"evaluationSnapshot";id:string;state:"pending"|"delivered"|"providerAcknowledged";scannedThroughSequence:number;checkpointThroughSequence:number}|null;
}
export interface ProjectActivityView {
  projectId:string;revision:number;latestSequence:number;concurrencyLimit:number;runs:ActivityRun[];events:ActivityEvent[];
  checkpoint:{throughSequence:number;archivedEventCount:number;decisionsAndBlockers:ActivityEvent[]};
}
export function deliveryLabel(run:ActivityRun, latest:number):string {
  if (run.delivery?.contextScope === "evaluationSnapshot") return run.delivery.state === "providerAcknowledged" ? "Frozen evaluation context acknowledged" : run.delivery.state === "delivered" ? "Frozen evaluation context delivered" : "Frozen evaluation context pending";
  const active=!["completed","failed","stopped","recoveryRequired"].includes(run.phase);
  if (!active) return run.delivery?.state === "providerAcknowledged" ? "Last turn context acknowledged" : run.delivery?.state === "delivered" ? "Last turn context delivered · acknowledgment unavailable" : "Turn ended before context delivery was confirmed";
  const pending=Math.max(0,latest-run.deliveredThroughSequence);
  if(pending) return `${pending} ${pending===1?"update":"updates"} pending`;
  if(run.delivery?.state==="providerAcknowledged") return "Context acknowledged";
  if(run.delivery?.state==="delivered") return "Context delivered · acknowledgment pending";
  return "Waiting to deliver project brief";
}
const phaseLabel:Record<ActivityRun["phase"],string>={queued:"Queued",running:"Running",completed:"Completed",failed:"Failed",stopped:"Stopped",recoveryRequired:"Needs reconciliation"};
export function ProjectActivity({projectId,mode,active=true,onOpenConversation,read=async(id:string)=>invoke<ProjectActivityView>("get_project_activity",{request:{projectId:id}})}:{projectId:string;mode:"tasks"|"context";active?:boolean;onOpenConversation?:(id:string)=>void;read?:(id:string)=>Promise<ProjectActivityView>}) {
  const [view,setView]=useState<ProjectActivityView|null>(null);const[error,setError]=useState<string|null>(null);const[busy,setBusy]=useState(false);
  const generation=useRef(0);const reader=useRef(read);reader.current=read;
  const refresh=useCallback(async()=>{const epoch=++generation.current;try{const next=await reader.current(projectId);if(epoch!==generation.current)return;
    if(next.projectId!==projectId||next.runs.some(r=>r.projectId!==projectId||r.workingCopy.projectId!==projectId)||next.events.some(e=>e.projectId!==projectId))throw new Error("Project activity reply belongs to another project.");
    setView(old=>old&&old.revision>next.revision?old:next);setError(null);
  }catch(e){if(epoch===generation.current)setError(e instanceof Error?e.message:String(e));}},[projectId]);
  useEffect(()=>{setView(null);setError(null);if(!active)return;void refresh();const timer=window.setInterval(()=>{void refresh();},3000);const focus=()=>void refresh();window.addEventListener("focus",focus);return()=>{generation.current++;window.clearInterval(timer);window.removeEventListener("focus",focus);};},[projectId,active,refresh]);
  const runs=[...(view?.runs??[])].reverse();
  return <section className="project-activity" aria-label="Shared project activity">
    <button className="activity-refresh" type="button" onClick={()=>void refresh()}>Refresh agent activity</button>
    {error&&<p role="alert" className="development-error">{error}</p>}
    {mode==="tasks"&&<>
      <label className="activity-concurrency">Concurrent agents <select aria-label="Concurrent agents across the app" value={view?.concurrencyLimit??3} disabled={!view||busy} onChange={event=>{const limit=Number(event.target.value);setBusy(true);void invoke("set_project_concurrency",{request:{limit}}).then(refresh).catch(e=>setError(String(e))).finally(()=>setBusy(false));}}>{[1,2,3,4].map(n=><option key={n} value={n}>{n}</option>)}</select></label>
      <p className="development-hint">All conversations in this project share context. Parallel agents controls whether a conversation can start helpers.</p>
      <ul className="development-tasks">{runs.map(run=><li key={run.runId}><details open={run.phase==="running"||run.phase==="queued"}>
        <summary><strong>{run.objective}</strong><span className={`development-status status-${run.phase}`}>{phaseLabel[run.phase]}</span></summary>
        <div className="development-task-detail"><p>{run.provider==="codex"?"Codex":"Claude Code"} · {run.workingCopy.workingCopyId==="original"?"Original project":"Agent working copy"}</p>
        <p className="activity-delivery">{deliveryLabel(run,view?.latestSequence??0)}</p>
        {run.latestProgress&&<p className="development-text">{run.latestProgress}</p>}
        {run.affectedPaths.length>0&&<ul>{run.affectedPaths.map(path=><li key={path}><code>{path}</code></li>)}</ul>}
        <small>Conversation {run.conversationId.slice(0,8)}</small>{onOpenConversation&&<button type="button" onClick={()=>onOpenConversation(run.conversationId)}>Open conversation</button>}</div>
      </details></li>)}</ul>
      {view&&!runs.length&&<p className="development-empty">Start a conversation to see its activity here.</p>}
      {view&&<PeerIntegration projectId={projectId} runs={view.runs} />}
    </>}
    {mode==="context"&&<>
      <p className="development-description">Shared project brief and recent activity</p>
      <p className="development-hint">New turns receive the current brief. Updates during a long-running command wait for the next supported input boundary.</p>
      {!!view?.checkpoint.throughSequence&&<details><summary>Checkpoint through update {view.checkpoint.throughSequence}</summary><p>{view.checkpoint.archivedEventCount} older updates summarized. Complete evidence is retained.</p>{view.checkpoint.decisionsAndBlockers.map(e=><p key={e.id}>{e.kind}: {e.text}</p>)}</details>}
      <ol className="development-context">{[...(view?.events??[])].reverse().slice(0,64).map(e=><li key={e.id}><header><strong>{e.kind==="intention"?"Agent intention":e.kind==="checkResult"?"Observed check":e.kind==="filesChanged"?"Observed files":e.kind}</strong><span>#{e.sequence}</span></header><p className="development-text">{e.text}</p>{e.affectedPaths.map(p=><code key={p}>{p}</code>)}<time dateTime={e.recordedAt}>{new Date(e.recordedAt).toLocaleTimeString()}</time></li>)}</ol>
    </>}
  </section>;
}
