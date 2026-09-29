import { useEffect, useRef, useState } from "react";
import type { ChatProvider, ContinuationPreview, DirectChatApi, DirectChatStatus } from "./direct-chat-api";

export function ConversationContinuation({api,projectId,conversationId,provider,disabled,onCreated}:{api:DirectChatApi;projectId:string;conversationId:string;provider:ChatProvider;disabled:boolean;onCreated:(value:DirectChatStatus)=>void}) {
  const [preview,setPreview]=useState<(ContinuationPreview&{commandId:string})|null>(null);
  const [busy,setBusy]=useState(false),[error,setError]=useState<string|null>(null);
  const dialog=useRef<HTMLDialogElement>(null),alive=useRef(true);
  useEffect(()=>{alive.current=true;return()=>{alive.current=false;};},[]);
  useEffect(()=>{if(preview){if(dialog.current?.showModal)dialog.current.showModal();else dialog.current?.setAttribute("open","");}},[preview]);
  if(!api.previewContinuation||!api.createContinuation)return null;
  const target:ChatProvider=provider==="codex"?"claude":"codex";
  const label=target==="claude"?"Claude Code":"Codex";
  async function inspect(){
    if(busy)return;setBusy(true);setError(null);
    try {const value=await api.previewContinuation!({projectId,conversationId,targetProvider:target});if(alive.current)setPreview({...value,commandId:crypto.randomUUID()});}
    catch(e){if(alive.current)setError(e instanceof Error?e.message:String(e));}
    finally{if(alive.current)setBusy(false);}
  }
  async function create(){
    if(!preview||busy)return;setBusy(true);setError(null);
    try {const value=await api.createContinuation!({projectId,conversationId,targetProvider:preview.targetProvider,digest:preview.digest,commandId:preview.commandId});
      if(!value.conversation||value.conversation.projectId!==projectId||value.conversation.provider!==preview.targetProvider)throw new Error("The continuation response did not match this project and provider.");
      if(alive.current){setPreview(null);onCreated(value);}}
    catch(e){if(alive.current)setError(e instanceof Error?e.message:String(e));}
    finally{if(alive.current)setBusy(false);}
  }
  return <>
    <button type="button" className="dc-review" disabled={disabled||busy} onClick={()=>void inspect()}>Continue with {label}</button>
    {error&&!preview&&<p role="alert" className="dc-error">{error}</p>}
    {preview&&<dialog ref={dialog} className="dc-continuation-dialog" aria-labelledby="dc-continuation-title" onCancel={event=>{if(busy)event.preventDefault();else setPreview(null);}}>
      <h2 id="dc-continuation-title">Continue with {label}</h2>
      <p>Review the reference checkpoint for a new {label} conversation in the same working copy. You can write the next message before any agent starts.</p>
      <p>{preview.omittedTurns?`${preview.omittedTurns} older turns are omitted. `:""}The checkpoint contains bounded excerpts. The original conversation keeps its full saved history.</p>
      <details><summary>Review checkpoint</summary><pre>{preview.content}</pre></details>
      {error&&<p role="alert" className="dc-error">{error}</p>}
      <footer><button type="button" disabled={busy} onClick={()=>setPreview(null)}>Cancel</button><button type="button" disabled={busy} onClick={()=>void create()}>{busy?"Creating…":"Create continuation"}</button></footer>
    </dialog>}
  </>;
}
