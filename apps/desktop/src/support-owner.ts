export type SupportPhase = "preview" | "choosingDestination" | "saved" | "cancelled" | "uncertain";
export interface SupportPreview { reportId:string;sha256:string;byteLength:number;content:string;phase:SupportPhase }
export interface SupportStatus { reportId:string;phase:SupportPhase;fileName:string|null;detail:string|null }
export interface SupportApi { preview():Promise<SupportPreview>;save(request:{reportId:string;sha256:string}):Promise<SupportStatus>;inspect(reportId:string):Promise<SupportStatus> }
const unavailable="The support reply is unavailable. Inspect the original save and chosen destination before starting another report.";
const uuid=/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const signature=(api:SupportApi)=>[api.preview,api.save,api.inspect];
const terminal=(phase:SupportPhase|undefined)=>phase==="saved" || phase==="cancelled";
async function preview(value:SupportPreview):Promise<SupportPreview> {
  if(!value || !uuid.test(value.reportId) || !/^[0-9a-f]{64}$/.test(value.sha256) || value.phase!=="preview" || typeof value.content!=="string" || value.content.length>32768 || !Number.isSafeInteger(value.byteLength) || value.byteLength<1 || value.byteLength>32768)throw Error(unavailable);
  const bytes=new TextEncoder().encode(value.content);if(bytes.length!==value.byteLength)throw Error(unavailable);
  const digest=[...new Uint8Array(await crypto.subtle.digest("SHA-256",bytes))].map(n=>n.toString(16).padStart(2,"0")).join("");
  if(digest!==value.sha256)throw Error(unavailable);
  const body=JSON.parse(value.content) as Record<string,unknown>;
  if(body.format!=="codeswitch.support" || body.version!==1 || body.reportId!==value.reportId || !Array.isArray(body.inclusions) || !Array.isArray(body.omissions) || !body.delivery || typeof body.delivery!=="object" || (body.delivery as Record<string,unknown>).localOnly!==true || (body.delivery as Record<string,unknown>).automaticUpload!==false)throw Error(unavailable);
  return {reportId:value.reportId,sha256:value.sha256,byteLength:value.byteLength,content:value.content,phase:"preview"};
}
function status(value:SupportStatus,id:string):SupportStatus {
  if(!value || value.reportId!==id || !["preview","choosingDestination","saved","cancelled","uncertain"].includes(value.phase) || (value.fileName!==null && (typeof value.fileName!=="string" || !value.fileName || value.fileName.length>256 || new TextEncoder().encode(value.fileName).length>256 || /[\\/\u0000-\u001f\u007f]/.test(value.fileName))) || (value.detail!==null && (typeof value.detail!=="string" || value.detail.length>1024)) || (value.phase==="saved")!==(value.fileName!==null))throw Error(unavailable);
  // Error prose is not trusted UI content; native status contributes its typed phase.
  return {reportId:id,phase:value.phase,fileName:value.fileName,detail:null};
}
const owners=new WeakMap<SupportApi,SupportOwner>();
export function supportOwner(api:SupportApi,previous?:SupportOwner) {
  if(previous?.retained){owners.set(api,previous);return previous;}
  let owner=owners.get(api);if(!owner || (!owner.retained&&!owner.current(api))){owner=new SupportOwner(api);owners.set(api,owner);}return owner;
}
export class SupportOwner {
  private listeners=new Set<()=>void>();private revision=0;
  readonly ports:SupportApi;private source:unknown[];
  preview:SupportPreview|null=null;status:SupportStatus|null=null;error:string|null=null;
  creating=false;saving=false;inspecting=false;attempted=false;
  constructor(private readonly api:SupportApi){this.source=signature(api);this.ports={preview:api.preview.bind(api),save:api.save.bind(api),inspect:api.inspect.bind(api)};}
  subscribe=(listener:()=>void)=>{this.listeners.add(listener);return()=>{this.listeners.delete(listener);};};
  snapshot=()=>this.revision;
  private changed(){this.revision++;this.listeners.forEach(listener=>listener());}
  get retained(){return !!this.preview || this.creating || this.saving;}
  current(api:SupportApi){return api===this.api&&this.source.every((v,i)=>v===signature(api)[i]);}
  canCreate(api:SupportApi){return this.current(api)&&!this.creating&&!this.inspecting&&(!this.saving || terminal(this.status?.phase))&&(!this.attempted || terminal(this.status?.phase));}
  async create(api:SupportApi){
    if(!this.canCreate(api))return;this.creating=true;this.error=null;this.changed();
    try{const next=await preview(await this.ports.preview());this.preview=next;this.status={reportId:next.reportId,phase:"preview",fileName:null,detail:null};this.attempted=false;this.saving=false;}
    catch{this.error=unavailable;}finally{this.creating=false;this.changed();}
  }
  async save(api:SupportApi){
    if(!this.current(api)||!this.preview||this.creating||this.attempted)return;
    const original=this.preview;this.attempted=true;this.saving=true;this.error=null;this.status={reportId:original.reportId,phase:"choosingDestination",fileName:null,detail:null};this.changed();
    try{this.accept(original,await this.ports.save({reportId:original.reportId,sha256:original.sha256}));}
    catch{if(this.preview===original&&!terminal(this.status?.phase))this.error=unavailable;}finally{if(this.preview===original)this.saving=false;this.changed();}
  }
  private accept(original:SupportPreview,value:SupportStatus){
    if(this.preview!==original)return;const next=status(value,original.reportId),old=this.status;
    if(old&&["saved","cancelled","uncertain"].includes(old.phase)){
      if(next.phase==="preview"||next.phase==="choosingDestination")return;
      if(next.phase!==old.phase||next.fileName!==old.fileName)throw Error(unavailable);
    }
    if(this.attempted&&next.phase==="preview")return;
    this.status=next;this.error=null;this.changed();
  }
  async inspect(){
    const original=this.preview;if(!original||this.inspecting)return;this.inspecting=true;this.changed();
    try{this.accept(original,await this.ports.inspect(original.reportId));}catch{this.error=unavailable;}finally{this.inspecting=false;this.changed();}
  }
  dismiss(){if(this.creating||(this.saving&&!terminal(this.status?.phase))||this.inspecting||(this.attempted&&!terminal(this.status?.phase)))return;this.preview=null;this.status=null;this.attempted=false;this.saving=false;this.error=null;this.changed();}
}
