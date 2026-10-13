import { useRef, useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import { supportOwner, type SupportOwner, type SupportApi } from "./support-owner";
export type { SupportApi, SupportPreview, SupportStatus } from "./support-owner";
const nativeApi:SupportApi={preview:()=>invoke("preview_support_bundle"),save:request=>invoke("save_support_bundle",{request}),inspect:reportId=>invoke("inspect_support_bundle",{reportId})};
/** Explicit preview/save only. Original status remains independent of save IPC. */
export function SupportPanel({api=nativeApi}:{api?:SupportApi}) {
  const previous=useRef<SupportOwner|undefined>(undefined);const owner=supportOwner(api,previous.current);previous.current=owner;
  useSyncExternalStore(owner.subscribe,owner.snapshot);const {preview,status}=owner;
  return <section className="support-settings" aria-labelledby="support-heading">
    <h3 id="support-heading">Support report</h3>
    <p>Review a small report of app, platform and startup information before saving it locally. It excludes account data, paths, private content and raw logs. Nothing is uploaded.</p>
    <button className="button secondary" disabled={!owner.canCreate(api)} onClick={()=>void owner.create(api)}>{preview?"Create new preview":"Preview support report"}</button>
    {preview&&<>
      <p>{preview.byteLength.toLocaleString()} bytes · Report {preview.reportId}</p>
      <details open><summary>Exact report and omissions</summary><pre tabIndex={0} style={{maxHeight:320,overflow:"auto",whiteSpace:"pre-wrap",overflowWrap:"anywhere"}}>{preview.content}</pre></details>
      <p style={{overflowWrap:"anywhere"}}>SHA-256: {preview.sha256}</p>
      {!owner.current(api)&&<p>The app connection changed. The original report remains available for status checks.</p>}
      <button className="button secondary" disabled={!owner.current(api)||owner.creating||owner.attempted||status?.phase!=="preview"} onClick={()=>void owner.save(api)}>Save reviewed report…</button>
      <button className="button secondary" disabled={owner.inspecting} onClick={()=>void owner.inspect()}>Check save status</button>
      {(!owner.attempted||status?.phase==="saved"||status?.phase==="cancelled")&&<button className="button secondary" disabled={owner.creating||owner.inspecting||(owner.saving&&status?.phase!=="saved"&&status?.phase!=="cancelled")} onClick={()=>owner.dismiss()}>Close report</button>}
    </>}
    {status&&status.phase!=="preview"&&<p role="status">{status.phase==="saved"?`Saved ${status.fileName??"support report"}.`:status.phase==="cancelled"?"Save cancelled. Create a new preview to save again.":status.phase==="choosingDestination"?"Save started. Check its status while the original save finishes.":"The save outcome is uncertain. Inspect the chosen destination. This original request will not save again."}</p>}
    {owner.error&&<p role="alert">{owner.error}</p>}
  </section>;
}
