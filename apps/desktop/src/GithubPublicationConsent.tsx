import { sourceControlOwner } from "./source-control-owner";
import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import type { CoordinatorApi, GithubPublicationConsentApi, GithubPublicationConsentView, GithubPublicationCredentialView, GithubPublicationRight, ProjectCatalogView } from "@codeswitchos/shared";
import { consentIdentity, previewIdentity } from "./github-publication-consent-api";
type Snapshot = { rows: GithubPublicationConsentView[]; pending: ReadonlySet<string>; uncertain: ReadonlySet<string>; failure: string | null };
type Cache = { signature: unknown[]; epoch: number; serial: number; rowSerial: Map<string,number>; verified: Map<string,number>; identities: Map<string,string>; previews: Map<string,string>; attempted: Set<string>; stopped: Set<string>; snapshot: Snapshot; listeners: Set<()=>void> };
const caches = new WeakMap<CoordinatorApi,Cache>();
const signature=(api:CoordinatorApi)=>{const a=api.githubPublicationConsent;return[api.transport,a,a?.prepare,a?.approve,a?.status,a?.inspect,a?.list,a?.stop,a?.revoke,api.getProjectCatalog];};
function cacheFor(api:CoordinatorApi):Cache {
  const next=signature(api);let c=caches.get(api);
  if(!c){c={signature:next,epoch:0,serial:0,rowSerial:new Map(),verified:new Map(),identities:new Map(),previews:new Map(),attempted:new Set(),stopped:new Set(),snapshot:{rows:[],pending:new Set(),uncertain:new Set(),failure:null},listeners:new Set()};caches.set(api,c);}
  else if(c.signature.some((v,i)=>v!==next[i])){c.signature=next;c.epoch++;c.snapshot={...c.snapshot,pending:new Set(),failure:"The native source changed. Refresh original consent requests before continuing."};}
  return c;
}
function update(c:Cache,patch:Partial<Snapshot>){c.snapshot={...c.snapshot,...patch};for(const listener of c.listeners)listener();}
function merge(c:Cache,values:GithubPublicationConsentView[],serial:number){
  for(const v of values){const known=c.identities.get(v.original);const preview=c.previews.get(v.original);if((known&&known!==consentIdentity(v))||(preview&&(!v.preview||preview!==previewIdentity(v.preview))))throw new Error("Original consent changed");}
  const rows=new Map(c.snapshot.rows.map(v=>[v.original,v]));
  for(const v of values){c.identities.set(v.original,consentIdentity(v));if(v.preview)c.previews.set(v.original,previewIdentity(v.preview));if((c.rowSerial.get(v.original)??0)<=serial){c.rowSerial.set(v.original,serial);c.verified.set(v.original,c.epoch);rows.set(v.original,c.stopped.has(v.original)?{...v,stopped:true}:v);}}
  update(c,{rows:[...rows.values()]});
}
const rightLabels:Record<GithubPublicationRight,string>={draftPullRequest:"Create a draft pull request after exact approval",newBranch:"Publish a new branch after exact approval"};
export function GithubPublicationConsent({api,browser,setup}:{api:CoordinatorApi;browser:boolean;setup:GithubPublicationCredentialView}){
  const cache=cacheFor(api);const subscribe=useCallback((fn:()=>void)=>{cache.listeners.add(fn);return()=>{cache.listeners.delete(fn);};},[cache]);
  const snapshot=useSyncExternalStore(subscribe,useCallback(()=>cacheFor(api).snapshot,[api]));
  const [catalog,setCatalog]=useState<{value:ProjectCatalogView;epoch:number}|null>(null);const [rights,setRights]=useState<GithubPublicationRight[]>(["draftPullRequest","newBranch"]);
  const available=!browser&&api.transport==="native"&&api.githubPublicationConsent!==null;
  const run=useCallback(async(key:string,work:(native:GithubPublicationConsentApi)=>Promise<GithubPublicationConsentView[]>,prepareFor?:string)=>{
    const c=cacheFor(api),native=api.githubPublicationConsent;if(!available||!native||c.snapshot.pending.has(key))return;
    const epoch=c.epoch,serial=++c.serial;const original=key.startsWith("status:")?key.slice(7):key.startsWith("inspect:")?key.slice(8):key.startsWith("revoke:")?key.slice(7):key;
    if(c.identities.has(original))c.rowSerial.set(original,serial);
    update(c,{pending:new Set([...c.snapshot.pending,key]),failure:null,...(prepareFor?{uncertain:new Set([...c.snapshot.uncertain,prepareFor])}:{})});
    try{const values=await work(native);if(cacheFor(api).epoch!==epoch)return;merge(c,values,serial);if(prepareFor){const uncertain=new Set(c.snapshot.uncertain);uncertain.delete(prepareFor);update(c,{uncertain});}}
    catch{if(cacheFor(api).epoch===epoch)update(c,{failure:"The original consent reply could not be verified. Refresh retained requests or inspect the original; no approval will retry automatically."});}
    finally{if(cacheFor(api).epoch===epoch){const pending=new Set(c.snapshot.pending);pending.delete(key);update(c,{pending});}}
  },[api,available]);
  useEffect(()=>{if(available)void run("list",native=>native.list());},[available,run]);
  const loadProject=async()=>{const c=cacheFor(api),epoch=c.epoch;setCatalog(null);try{const value=await api.getProjectCatalog();if(cacheFor(api).epoch===epoch)setCatalog({value,epoch});}catch{if(cacheFor(api).epoch===epoch)update(c,{failure:"The selected project could not be loaded."});}};
  const selected=catalog?.epoch===cache.epoch?catalog.value.projects.find(p=>p.id===catalog.value.selectedProjectId):undefined;
  const scm=useMemo(()=>sourceControlOwner(api,selected?.id??""),[api,selected?.id]);
  useSyncExternalStore(scm.subscribe,scm.snapshot,scm.snapshot);
  const [copy,setCopy]=useState("");
  useEffect(()=>{scm.bind(selected&&catalog?catalog.value.projectRevision:-1);setCopy("");},[scm,selected?.id,catalog?.value.projectRevision]);
  const copies=selected&&catalog&&scm.revision===catalog.value.projectRevision?scm.status?.workingCopies??[]:[];
  const selectedCopy=copies.find(candidate=>candidate.id===copy);
  const workingCopyId=selectedCopy?.workingCopyId??(selectedCopy?.kind==="original"?"original":null);
  const prepare=()=>{if(!selected||!catalog||!workingCopyId||!setup.registeredInThisApp||setup.stopped||snapshot.uncertain.has(setup.original))return;void run(`prepare:${setup.original}`,async native=>[await native.prepare({setupOriginal:setup.original,project:selected.id,projectRevision:catalog.value.projectRevision,workingCopyId,rights})],setup.original);};
  const approve=(row:GithubPublicationConsentView)=>{const c=cacheFor(api);if(row.stopped||!row.preview||c.attempted.has(row.original)||c.verified.get(row.original)!==c.epoch)return;c.attempted.add(row.original);void run(row.original,async native=>[await native.approve(row.original,row.preview!.digest)]);};
  const stop=(row:GithubPublicationConsentView)=>{const c=cacheFor(api),native=api.githubPublicationConsent;if(!available||!native)return;const epoch=c.epoch;c.stopped.add(row.original);c.attempted.add(row.original);update(c,{rows:c.snapshot.rows.map(v=>v.original===row.original?{...v,stopped:true}:v)});void native.stop(row.original).catch(()=>{if(cacheFor(api).epoch===epoch)update(c,{failure:"Stop is not confirmed. You can request Stop again for this original consent."});});};
  const revoke=(row:GithubPublicationConsentView)=>{const c=cacheFor(api),native=api.githubPublicationConsent;if(!available||!native)return;c.stopped.add(row.original);c.attempted.add(row.original);update(c,{rows:c.snapshot.rows.map(v=>v.original===row.original?{...v,stopped:true}:v)});void run(`revoke:${row.original}`,async service=>[await service.revoke(row.original)]);};
  if(!available)return null;
  return <section aria-label={`Project consent for ${setup.owner}/${setup.repository}`}>
    <h4>Project publication consent</h4><p>Choose the project and working copy allowed to use this publication credential. Each publication still needs an exact changes approval, recorded checks and review, and qualified release. Saving consent does not contact GitHub.</p>
    {setup.registeredInThisApp&&!setup.stopped&&<>
      <button className="button secondary" onClick={()=>{void loadProject();}}>Load selected project</button>
      {selected&&<><p>{selected.name}</p><button className="button secondary" disabled={scm.reading} onClick={()=>{void scm.refresh();}}>Load consent working copies</button><label>Consent working copy<select value={copy} onChange={e=>setCopy(e.target.value)}><option value="">Select a working copy</option>{copies.map(candidate=><option key={candidate.id} value={candidate.id} disabled={!candidate.workingCopyId&&candidate.kind!=="original"}>{candidate.name} ({candidate.kind})</option>)}</select></label></>}
      <fieldset><legend>Requested publication access</legend>{(Object.keys(rightLabels) as GithubPublicationRight[]).map(right=><label key={right}><input type="checkbox" checked={rights.includes(right)} onChange={e=>setRights(previous=>(e.target.checked?[...previous,right]:previous.filter(v=>v!==right)).sort())}/>{rightLabels[right]}</label>)}</fieldset>
      <button className="button secondary" disabled={!selected||!workingCopyId||rights.length===0||snapshot.uncertain.has(setup.original)||snapshot.pending.has(`prepare:${setup.original}`)} onClick={prepare}>Review publication consent</button>
    </>}
    <button className="button secondary" disabled={snapshot.pending.has("list")} onClick={()=>{void run("list",native=>native.list());}}>Refresh publication consents</button>
    {snapshot.failure&&<p role="alert">{snapshot.failure}</p>}
    {snapshot.uncertain.has(setup.original)&&<p>The preview reply is uncertain. An empty refresh does not mean the original request was unused.</p>}
    {snapshot.rows.filter(row=>row.setupOriginal===setup.original).map(row=><article key={row.original} aria-label={`Project consent ${row.original}`}>
      <p>{row.originalRevocationObserved?"Publication consent revocation recorded":row.stopped?"Consent stopped; original outcome remains available":row.phase==="approved"?"Local consent saved":row.phase==="preview"?"Review exact consent":row.phase==="recoveryRequired"?"Original consent needs inspection":"Original consent is pending"}</p>
      {row.preview&&<><p>{row.preview.projectName} · {row.preview.workingCopy.workingCopyId}</p><p>{row.preview.localPath}</p><p>{row.preview.owner}/{row.preview.repository}</p><ul>{row.preview.rights.map(right=><li key={right}>{rightLabels[right]}</li>)}</ul></>}
      <small>Consent reference: {row.original}</small>
      {row.originalCommitObserved&&<p>The original local consent record was authenticated. This does not activate remote access.</p>}
      <div className="workspace-section-actions"><button className="button primary" disabled={row.phase!=="preview"||row.stopped||cache.attempted.has(row.original)||cache.verified.get(row.original)!==cache.epoch||!setup.registeredInThisApp||setup.stopped} onClick={()=>approve(row)}>Approve publication access</button>
      <button className="button secondary" disabled={snapshot.pending.has(`status:${row.original}`)} onClick={()=>{void run(`status:${row.original}`,async native=>[await native.status(row.original)]);}}>Refresh publication consent status</button>
      <button className="button secondary" disabled={snapshot.pending.has(`inspect:${row.original}`)} onClick={()=>{void run(`inspect:${row.original}`,async native=>[await native.inspect(row.original)]);}}>Inspect publication consent</button>
      <button className="button secondary" onClick={()=>stop(row)}>{row.stopped?"Request publication Stop again":"Stop publication consent"}</button></div>
      <button className="button secondary" disabled={row.originalRevocationObserved||snapshot.pending.has(`revoke:${row.original}`)} onClick={()=>revoke(row)}>Revoke publication access</button>
    </article>)}
  </section>;
}
