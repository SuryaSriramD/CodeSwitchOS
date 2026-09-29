import type { WorkingCopyBinding } from '@codeswitchos/shared';
import type { IdeApi } from './api';
import type { IdeWorkspace } from './workspace';
export interface DevelopmentSession { sessionId:string; binding:WorkingCopyBinding; mode:'language'|'tools'; phase:string; error:string|null; }
export interface SourceLocation { path:string; line:number; column:number; endLine:number; endColumn:number; start:number; length:number; }
export interface ProjectProblem extends SourceLocation { message:string; severity:'error'|'warning'|'info'; code:number|string; }
export interface TaskDefinition { id:string; label:string; command:string; args:string[]; preview:string; version:string; }
export interface RenameGroup { path:string;content:string;hash:string;edits:{start:number;length:number;text:string}[]; }
interface ServiceEvent { sequence:number;kind:string;phase?:string;exitCode?:number;message?:string;text?:string;sessionId?:string;event?:string;body?:Record<string,unknown>; }
interface Events {events:ServiceEvent[];sequence:number;reset:boolean;}
export interface DebugFrame {id:number;name:string;line:number;source?:{path?:string};}
export interface DebugVariable {name:string;value:string;type?:string;variablesReference:number;}
const errorText=(error:unknown)=>error instanceof Error?error.message:String(error);
/** Native sessions remain tied to their own copy even when project selection changes. */
export class DevelopmentServices {
  private language:DevelopmentSession|null=null;
  private selectedProject:string|null=null;
  private views=new Map<string,{output:string;taskPhase:string;debugSessionId:string|null;debugThreadId:number|null;debugPhase:string;frames:DebugFrame[];variables:DebugVariable[];breakpoints:Map<string,number[]>}>();
  private tools=new Map<string,DevelopmentSession>();
  private starting:Promise<DevelopmentSession>|null=null;
  private sequence=new Map<string,number>();
  private polling=false; private generation=0;
  private diagnosticTimer:ReturnType<typeof setTimeout>|null=null;
  problems:ProjectProblem[]=[]; tasks:TaskDefinition[]=[]; output=''; error:string|null=null;busy=false;
  taskPhase='idle';debugSessionId:string|null=null;debugThreadId:number|null=null;debugPhase='idle';frames:DebugFrame[]=[];variables:DebugVariable[]=[];
  breakpoints=new Map<string,number[]>();
  constructor(private api:IdeApi,private workspace:IdeWorkspace,private changed:()=>void){}
  get available(){return !!this.api.serviceStart;}
  get toolsActive(){return !!this.workspace.scopeKey&&this.tools.has(this.workspace.scopeKey);}
  bind(){this.generation++;const old=this.language;this.language=null;this.starting=null;if(old)void this.api.serviceStop?.({sessionId:old.sessionId,binding:old.binding}).catch(()=>{});if(this.selectedProject)this.views.set(this.selectedProject,{output:this.output,taskPhase:this.taskPhase,debugSessionId:this.debugSessionId,debugThreadId:this.debugThreadId,debugPhase:this.debugPhase,frames:this.frames,variables:this.variables,breakpoints:this.breakpoints});this.selectedProject=this.workspace.scopeKey;const view=this.selectedProject?this.views.get(this.selectedProject):null;Object.assign(this,view??{output:'',taskPhase:'idle',debugSessionId:null,debugThreadId:null,debugPhase:'idle',frames:[],variables:[],breakpoints:new Map()});this.problems=[];this.tasks=[];this.error=null;this.changed();}
  private async session(mode:'language'|'tools'){
    const scope=this.workspace.scope;if(!scope||!this.api.serviceStart)throw Error('Choose a desktop project to use development tools.');
    if(mode==='language'&&this.language)return this.language;if(mode==='tools'&&this.tools.has(this.workspace.scopeKey!))return this.tools.get(this.workspace.scopeKey!)!;
    const generation=this.generation,key=this.workspace.scopeKey!;
    if(mode==='language'&&this.starting)return this.starting;const start=this.api.serviceStart({...scope,mode});if(mode==='language')this.starting=start;
    try{const session=await start;if(session.binding.projectId!==scope.expectedProjectId||session.mode!==mode||(scope.workingCopy && JSON.stringify(session.binding)!==JSON.stringify(scope.workingCopy)))throw Error('Development service returned another project.');if(mode==='tools')this.tools.set(key,session);else if(generation===this.generation)this.language=session;else{await this.api.serviceStop?.({sessionId:session.sessionId,binding:session.binding});throw Error('Project changed while starting language services.');}return session;}finally{if(mode==='language'&&this.starting===start)this.starting=null;}
  }
  private async request<T>(session:DevelopmentSession,payload:unknown):Promise<T>{if(!this.api.serviceRequest)throw Error('Development services unavailable');return this.api.serviceRequest({sessionId:session.sessionId,binding:session.binding,payload}) as Promise<T>;}
  async languageRequest<T>(payload:Record<string,unknown>):Promise<T>{
    const key=this.workspace.scopeKey,session=await this.session('language');
    if(key!==this.workspace.scopeKey)throw Error('Working copy changed');
    const rust=payload.language==='rust'||typeof payload.path==='string'&&payload.path.endsWith('.rs');
    const language=rust?'rust':'typescript';
    await this.request(session,{method:'sync',language,documents:this.workspace.documents.filter(doc=>rust?doc.path.endsWith('.rs'):/\.[cm]?[jt]sx?$/.test(doc.path)).map(doc=>({path:doc.path,content:doc.content}))});
    if(key!==this.workspace.scopeKey)throw Error('Working copy changed');
    const result=await this.request<T>(session,{...payload,language});
    if(key!==this.workspace.scopeKey)throw Error('Working copy changed');return result;
  }
  scheduleDiagnostics(){if(this.diagnosticTimer)clearTimeout(this.diagnosticTimer);if(!this.available)return;this.diagnosticTimer=setTimeout(()=>void this.refresh(),650);}
  async refresh(){if(!this.available)return;const generation=this.generation;try{const problems=await this.languageRequest<ProjectProblem[]>({method:'diagnostics'});if(this.workspace.documents.some(doc=>doc.path.endsWith('.rs')))problems.push(...await this.languageRequest<ProjectProblem[]>({method:'diagnostics',language:'rust'}));const session=await this.session('language'),tasks=await this.request<TaskDefinition[]>(session,{method:'tasks'});if(generation!==this.generation)return;this.problems=problems;this.tasks=tasks;this.error=null;}catch(error){if(generation===this.generation)this.error=errorText(error);}this.changed();}
  async applyRename(path:string,offset:number,name:string){const generation=this.generation;try{const groups=await this.languageRequest<RenameGroup[]>({method:'rename',path,offset,name});if(generation!==this.generation)return false;return await this.workspace.applyLanguageEdits(groups);}catch(error){this.error=errorText(error);this.changed();return false;}}
  private async toolsRequest<T>(payload:unknown):Promise<T>{const session=await this.session('tools');return this.request<T>(session,payload);}
  async runTask(task:TaskDefinition){const projectId=this.workspace.scopeKey;this.busy=true;this.error=null;this.changed();try{if(!await this.workspace.saveAll())throw Error('Save or resolve editor changes before running this task.');if(projectId!==this.workspace.scopeKey)throw Error('Working copy changed before the task started.');await this.toolsRequest({method:'taskStart',taskId:task.id,version:task.version});if(projectId!==this.workspace.scopeKey)return;this.taskPhase='running';this.output+=`\n> ${task.label}: ${task.preview}\n`;}catch(error){this.error=errorText(error);}finally{this.busy=false;this.changed();}}
  async stopTools(){const id=this.workspace.scopeKey,session=id?this.tools.get(id):null;if(!session)return;try{const result=await this.api.serviceStop?.({sessionId:session.sessionId,binding:session.binding});if(result?.phase==='exited'&&!result.error){this.tools.delete(id!);if(this.workspace.scopeKey===id){this.taskPhase='stopped';this.debugPhase='stopped';}}else if(this.workspace.scopeKey===id)this.error=result?.error??'Processes are still stopping. Wait before starting another run.';}catch(error){this.error=errorText(error);}this.changed();}
  toggleBreakpoint(path:string,line:number){const lines=this.breakpoints.get(path)??[];this.breakpoints.set(path,lines.includes(line)?lines.filter(value=>value!==line):[...lines,line].sort((a,b)=>a-b));if(this.debugSessionId)void this.debugCommand('setBreakpoints',{path,lines:this.breakpoints.get(path)});this.changed();}
  async startDebug(program:string){const projectId=this.workspace.scopeKey;this.busy=true;this.error=null;this.changed();try{if(!await this.workspace.saveAll())throw Error('Save or resolve editor changes before debugging.');if(projectId!==this.workspace.scopeKey)throw Error('Working copy changed before debugging started.');const result=await this.toolsRequest<{sessionId:string}>({method:'debugStart',program,breakpoints:[...this.breakpoints].map(([path,lines])=>({path,lines}))});if(projectId!==this.workspace.scopeKey)return;this.debugSessionId=result.sessionId;this.debugPhase='running';}catch(error){this.error=errorText(error);}finally{this.busy=false;this.changed();}}
  async debugCommand(command:string,args:Record<string,unknown>={}){try{const result=await this.toolsRequest<Record<string,unknown>>({method:'debugCommand',sessionId:this.debugSessionId,command,arguments:{threadId:this.debugThreadId,...args}});if(['continue','next','stepIn','stepOut'].includes(command)){this.debugPhase='running';this.frames=[];this.variables=[];}this.changed();return result;}catch(error){this.error=errorText(error);this.changed();return null;}}
  async inspectFrame(frame:DebugFrame){const result=await this.debugCommand('scopes',{frameId:frame.id});const scopes=result?.scopes as {variablesReference:number}[]|undefined;if(scopes?.length){const values=await this.debugCommand('variables',{variablesReference:scopes[0].variablesReference});this.variables=(values?.variables??[]) as DebugVariable[];this.changed();}}
  async poll(){if(this.polling)return;const id=this.workspace.scopeKey,session=id?this.tools.get(id):null;if(!session)return;this.polling=true;try{const view=await this.request<Events>(session,{method:'events',afterSequence:this.sequence.get(session.sessionId)??0});this.sequence.set(session.sessionId,view.sequence);if(id!==this.workspace.scopeKey)return;if(view.reset)this.output+='\n[Earlier output truncated]\n';for(const event of view.events){if(event.kind==='output')this.output=(this.output+(event.text??'')).slice(-1024*1024);if(event.kind==='task'){this.taskPhase=event.phase??'';if(event.phase==='exited')this.output+=`\nTask exited (${event.exitCode ?? 'signal'}).\n`;if(event.message)this.error=event.message;}
      if(event.kind==='debug'&&event.event==='stopped'){this.debugSessionId=event.sessionId!;this.debugThreadId=Number(event.body?.threadId);this.debugPhase='paused';const result=await this.debugCommand('stackTrace');this.frames=(result?.stackFrames??[]) as DebugFrame[];if(this.frames[0])await this.inspectFrame(this.frames[0]);}
      if(event.kind==='debug'&&event.event==='terminated')this.debugPhase='exited';}
      this.changed();if(['exited','failed'].includes(this.taskPhase)&&['idle','exited','stopped'].includes(this.debugPhase)||this.debugPhase==='exited'&&this.taskPhase!=='running')await this.stopTools();
    }catch(error){if(id===this.workspace.scopeKey){this.error=errorText(error);this.changed();}}finally{this.polling=false;}}
  dispose(){if(this.diagnosticTimer)clearTimeout(this.diagnosticTimer);const sessions=[...(this.language?[this.language]:[]),...this.tools.values()];for(const session of sessions)void this.api.serviceStop?.({sessionId:session.sessionId,binding:session.binding}).catch(()=>{});}
}
