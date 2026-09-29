import { useEffect, useState } from "react";
import type { SkillVersionRef } from "@codeswitchos/shared";
import type { ChatProvider, DirectChatApi } from "./direct-chat-api";
export function ConversationSkills({api,projectId,provider,value,disabled,onChange}:{api:DirectChatApi;projectId:string;provider:ChatProvider;value:SkillVersionRef|null;disabled:boolean;onChange:(value:SkillVersionRef|null)=>void}) {
  const [choices,setChoices]=useState<{reference:SkillVersionRef;unavailableReason:string|null}[]>([]),[error,setError]=useState<string|null>(null);
  const [refresh,setRefresh]=useState(0);
  useEffect(()=>{let live=true;if(api.skills)void api.skills({projectId,provider}).then(items=>{if(live){setChoices(items);setError(null);}}).catch(()=>{if(live)setError("Skills could not be refreshed. Open Skills Hub to review approvals.");});return()=>{live=false;};},[api,projectId,provider,refresh]);
  if(!api.skills)return null;
  return <details className="dc-provider dc-skills"><summary>Skill{value?`: ${value.name}`:""}</summary><div>
    <label>Skill for this message<select aria-label="Skill for this message" value={value?.bundleHash??""} disabled={disabled} onChange={e=>onChange(choices.find(item=>item.reference.bundleHash===e.target.value)?.reference??null)}>
      <option value="">No Skill</option>{choices.map(choice=><option key={choice.reference.bundleHash} value={choice.reference.bundleHash} disabled={!!choice.unavailableReason}>{choice.reference.namespace}/{choice.reference.name} · {choice.reference.version}{choice.unavailableReason?" (unsupported)":""}</option>)}
    </select></label>
    <p>Choose an exact version approved for Conversations in Skills Hub. Selection applies to this message.</p>
    {error&&<p role="alert">{error}</p>}
    <button type="button" disabled={disabled} onClick={()=>setRefresh(n=>n+1)}>Refresh Skills</button>
  </div></details>;
}
