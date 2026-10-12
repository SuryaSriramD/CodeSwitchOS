import { GithubIssueTask } from "./GithubIssueTask";
import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import type { CoordinatorApi, ExternalActionStatus, ExternalBrokerApi, ExternalBrokerView, ExternalConsentView, ExternalReadSelection } from "@codeswitchos/shared";
import { brokerIdentity } from "./external-broker-api";
type Snapshot={rows:ExternalBrokerView[];pending:ReadonlySet<string>;failure:string|null};
type Cache={signature:unknown[];epoch:number;serial:number;rowSerial:Map<string,number>;actionSerial:Map<string,number>;verified:Map<string,number>;identities:Map<string,string>;attempted:Set<string>;stopped:Set<string>;uncertain:Set<string>;selections:Map<string,ExternalReadSelection>;snapshot:Snapshot;listeners:Set<()=>void>};
const caches=new WeakMap<CoordinatorApi,Cache>();
const signature=(api:CoordinatorApi)=>{const b=api.externalBroker;return[api.transport,b,b?.prepare,b?.start,b?.status,b?.list,b?.stop,b?.prepareRead,b?.submitRead,b?.stopRead];};
function cacheFor(api:CoordinatorApi):Cache {
  const next=signature(api);let c=caches.get(api);
  if(!c){c={signature:next,epoch:0,serial:0,rowSerial:new Map(),actionSerial:new Map(),verified:new Map(),identities:new Map(),attempted:new Set(),stopped:new Set(),uncertain:new Set(),selections:new Map(),snapshot:{rows:[],pending:new Set(),failure:null},listeners:new Set()};caches.set(api,c);}
  else if(c.signature.some((v,i)=>v!==next[i])){c.signature=next;c.epoch++;c.snapshot={...c.snapshot,pending:new Set(),failure:"The native source changed. Refresh the original session before continuing."};}
  return c;
}
function update(c:Cache,patch:Partial<Snapshot>){c.snapshot={...c.snapshot,...patch};for(const notify of c.listeners)notify();}
function merge(c:Cache,values:ExternalBrokerView[],serial:number){
  for(const v of values)if(c.identities.has(v.original)&&c.identities.get(v.original)!==brokerIdentity(v))throw new Error("Original session changed");
  const rows=new Map(c.snapshot.rows.map(v=>[v.original,v]));
  for(const v of values){c.identities.set(v.original,brokerIdentity(v));if((c.rowSerial.get(v.original)??0)>serial)continue;c.rowSerial.set(v.original,serial);c.verified.set(v.original,c.epoch);
    const actions=new Map(rows.get(v.original)?.actions.map(a=>[a.original,a])??[]);for(const a of v.actions)if((c.actionSerial.get(a.original)??0)<=serial){c.actionSerial.set(a.original,serial);actions.set(a.original,c.stopped.has(a.original)?{...a,stopped:true}:a);}
    rows.set(v.original,{...v,stopped:v.stopped||c.stopped.has(v.original),actions:[...actions.values()]});
  }
  update(c,{rows:[...rows.values()]});
}
function mergeAction(c:Cache,broker:string,action:ExternalActionStatus,serial=++c.serial){if((c.actionSerial.get(action.original)??0)>serial)return;c.actionSerial.set(action.original,serial);const row=c.snapshot.rows.find(v=>v.original===broker);if(!row)throw new Error("Original session unavailable");const actions=new Map(row.actions.map(a=>[a.original,a]));actions.set(action.original,c.stopped.has(action.original)?{...action,stopped:true}:action);update(c,{rows:c.snapshot.rows.map(v=>v.original===broker?{...v,actions:[...actions.values()]}:v)});}
const describe=(s:ExternalReadSelection)=>s.kind==="file"?`${s.path} at ${s.ref}`:s.kind==="issue"?`Issue #${s.number}`:`Pull request #${s.number}`;
const phaseLabels:Record<ExternalBrokerView["phase"],string>={qualificationRequired:"Qualification required",starting:"Session is starting",running:"Native session is running",recoveryRequired:"Original session needs recovery"};
export function ExternalBrokerControls({api,browser,consent}:{api:CoordinatorApi;browser:boolean;consent:ExternalConsentView}){
  const cache=cacheFor(api);const subscribe=useCallback((notify:()=>void)=>{cache.listeners.add(notify);return()=>{cache.listeners.delete(notify);};},[cache]);
  const snapshot=useSyncExternalStore(subscribe,useCallback(()=>cacheFor(api).snapshot,[api]));
  const available=!browser&&api.transport==="native"&&api.externalBroker!==null;
  const [kind,setKind]=useState<"issue"|"pullRequest"|"file">("issue"),[number,setNumber]=useState("1"),[path,setPath]=useState(""),[ref,setRef]=useState("refs/heads/main");
  const run=useCallback(async(key:string,work:(native:ExternalBrokerApi,c:Cache,epoch:number,serial:number)=>Promise<ExternalBrokerView[]>)=>{
    const c=cacheFor(api),native=api.externalBroker;if(!available||!native||c.snapshot.pending.has(key))return;
    const epoch=c.epoch,serial=++c.serial;const original=key.startsWith("status:")?key.slice(7):key.startsWith("start:")?key.slice(6):key;
    if(c.identities.has(original))c.rowSerial.set(original,serial);
    update(c,{pending:new Set([...c.snapshot.pending,key]),failure:null});
    try{const values=await work(native,c,epoch,serial);if(cacheFor(api).epoch===epoch)merge(c,values,serial);}
    catch{if(cacheFor(api).epoch===epoch)update(c,{failure:"The original session reply is uncertain. Refresh its retained status; no read is retried automatically."});}
    finally{if(cacheFor(api).epoch===epoch){const pending=new Set(c.snapshot.pending);pending.delete(key);update(c,{pending});}}
  },[api,available]);
  useEffect(()=>{if(available)void run("list",native=>native.list());},[available,run]);
  const rows=snapshot.rows.filter(v=>v.approvalOriginal===consent.original&&v.project===consent.project);
  const consentActive=consent.phase==="approved"&&!consent.stopped;
  const stop=(row:ExternalBrokerView,action?:ExternalActionStatus)=>{const c=cacheFor(api),native=api.externalBroker;if(!available||!native)return;const epoch=c.epoch,id=action?.original??row.original;c.stopped.add(id);c.attempted.add(id);if(action)mergeAction(c,row.original,{...action,stopped:true});else update(c,{rows:c.snapshot.rows.map(v=>v.original===row.original?{...v,stopped:true}:v)});void(action?native.stopRead(row.original,action.original):native.stop(row.original)).catch(()=>{if(cacheFor(api).epoch===epoch)update(c,{failure:"Stop is not confirmed. Request Stop again for this same original."});});};
  const prepareRead=(row:ExternalBrokerView)=>{const c=cacheFor(api);if(c.uncertain.has(row.original))return;const selection:ExternalReadSelection=kind==="file"?{kind,path,ref}:{kind,number:Number(number)};c.uncertain.add(row.original);void run(`prepare-read:${row.original}`,async(native,held,epoch,serial)=>{const action=await native.prepareRead(row.original,selection);if(cacheFor(api).epoch===epoch){held.selections.set(action.original,selection);held.uncertain.delete(row.original);mergeAction(held,row.original,action,serial);}return[];});};
  const submitRead=(row:ExternalBrokerView,action:ExternalActionStatus)=>{const c=cacheFor(api);if(c.attempted.has(action.original)||!c.selections.has(action.original))return;c.attempted.add(action.original);void run(`submit:${action.original}`,async(native,held,epoch,serial)=>{const result=await native.submitRead(row.original,action.original);if(cacheFor(api).epoch===epoch)mergeAction(held,row.original,result,serial);return[];});};
  const issueTask=(row:ExternalBrokerView,action:ExternalActionStatus,enabled:boolean)=>{const selected=cache.selections.get(action.original);return selected?.kind==="issue"&&action.phase==="completed"?<GithubIssueTask key={action.original} api={api} project={row.project} session={row.original} issue={action.original} issueNumber={selected.number} enabled={enabled}/>:null;};
  if(!available)return <>{rows.flatMap(row=>row.actions.map(action=>issueTask(row,action,false)))}</>;
  return <section aria-label="GitHub read sessions"><h5>GitHub read session</h5>
    <p>A saved project consent can prepare a session. Remote reads require qualified local beta and connector transport evidence.</p>
    <button className="button secondary" disabled={!consentActive||snapshot.pending.has(`prepare:${consent.original}`)} onClick={()=>{void run(`prepare:${consent.original}`,async native=>[await native.prepare(consent.original)]);}}>Prepare read session</button>
    <button className="button secondary" disabled={snapshot.pending.has("list")} onClick={()=>{void run("list",native=>native.list());}}>Refresh retained sessions</button>
    {snapshot.failure&&<p role="alert">{snapshot.failure}</p>}
    {rows.map(row=>{const fresh=cache.verified.get(row.original)===cache.epoch,ready=consentActive&&fresh&&!row.stopped&&row.phase==="running";const right=kind==="file"?"files":kind==="issue"?"issues":"pullRequests";return <article key={row.original} aria-label={`GitHub session ${row.original}`}>
      <p>{row.stopped?"Session Stop requested":phaseLabels[row.phase]}</p><small>Session reference: {row.original}</small>
      {row.phase==="qualificationRequired"&&<p>Qualification has not activated this session. No remote read can start from local consent alone.</p>}
      <div className="workspace-section-actions"><button className="button secondary" disabled={!consentActive||!fresh||row.stopped||row.phase!=="qualificationRequired"||cache.attempted.has(`start:${row.original}`)} onClick={()=>{cache.attempted.add(`start:${row.original}`);void run(`start:${row.original}`,async(native,held,epoch)=>{const next=await native.start(row.original);if(cacheFor(api).epoch===epoch&&next.phase==="qualificationRequired")held.attempted.delete(`start:${row.original}`);return[next];});}}>Start qualified session</button>
      <button className="button secondary" disabled={snapshot.pending.has(`status:${row.original}`)} onClick={()=>{void run(`status:${row.original}`,async native=>[await native.status(row.original)]);}}>Refresh session status</button>
      <button className="button secondary" onClick={()=>stop(row)}>{row.stopped?"Request session Stop again":"Stop session"}</button></div>
      {row.phase==="running"&&<fieldset disabled={!ready}><legend>Prepare an exact read</legend><label>Read type<select value={kind} onChange={e=>setKind(e.target.value as typeof kind)}><option value="issue">Issue</option><option value="pullRequest">Pull request</option><option value="file">Repository file</option></select></label>
        {kind==="file"?<><label>Repository path<input value={path} onChange={e=>setPath(e.target.value)}/></label><label>Qualified Git ref<input value={ref} onChange={e=>setRef(e.target.value)}/></label></>:<label>Number<input type="number" min={1} max={2147483647} value={number} onChange={e=>setNumber(e.target.value)}/></label>}
        <button className="button secondary" disabled={!consent.preview?.rights.includes(right)||cache.uncertain.has(row.original)||snapshot.pending.has(`prepare-read:${row.original}`)} onClick={()=>prepareRead(row)}>Prepare GitHub read</button>
        {cache.uncertain.has(row.original)&&<p>The preparation reply is unresolved. Inspect retained read identities; preparation will not retry automatically.</p>}
      </fieldset>}
      {row.actions.map(action=><div key={action.original} aria-label={`GitHub read ${action.original}`}><p>{cache.selections.has(action.original)?describe(cache.selections.get(action.original)!):"Retained native read"} · {action.stopped?"Stop requested":action.phase}</p><small>Read reference: {action.original}</small>
        <button className="button secondary" disabled={!ready||action.phase!=="prepared"||action.stopped||cache.attempted.has(action.original)||!cache.selections.has(action.original)} onClick={()=>submitRead(row,action)}>Send prepared read</button>
        <button className="button secondary" onClick={()=>stop(row,action)}>{action.stopped?"Request read Stop again":"Stop read"}</button>
        {issueTask(row,action,ready&&!action.stopped)}
      </div>)}
      <p className="fine-print">{row.sdkJoined?"The original session has ended. Check any reads with an uncertain outcome.":row.stopped?"Stop has been requested. Refresh this session to check pending reads.":"Refresh this session to check the progress of its reads."}</p>
    </article>;})}
  </section>;
}
