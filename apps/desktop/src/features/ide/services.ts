import type { WorkingCopyBinding } from '@codeswitchos/shared';
import type { IdeApi } from './api';
import type { IdeWorkspace } from './workspace';
export interface DevelopmentSession { sessionId:string; binding:WorkingCopyBinding; mode:'language'|'tools'; phase:string; error:string|null; }
export interface SourceLocation { path:string; line:number; column:number; endLine:number; endColumn:number; start:number; length:number; }
export interface ProjectProblem extends SourceLocation { message:string; severity:'error'|'warning'|'info'; code:number|string; }
export interface TaskDefinition { id:string; label:string; command:string; args:string[]; preview:string; version:string; }
export interface RenameGroup { path:string;content:string;hash:string;edits:{start:number;length:number;text:string}[]; }
export interface TaskProcessObservation {
  taskRunId:string; taskId:string; taskVersion:string; label:string; command:string; args:string[]; cwd:string;
  phase:'running'|'exited'|'failed'|'unknown'; startedAtMs:number|null; endedAtMs:number|null; durationMs:number|null;
  exitCode:number|null; signal:string|null; commandCoverage:'structuredTask'; outputCoverage:'partial';
}
export interface ObservedTask extends TaskProcessObservation { serviceSessionId:string; binding:WorkingCopyBinding; }
interface ServiceEvent { sequence:number;kind:string;phase?:string;exitCode?:number;message?:string;text?:string;sessionId?:string;event?:string;body?:Record<string,unknown>;observation?:TaskProcessObservation; }
interface Events {events:ServiceEvent[];sequence:number;reset:boolean;}
export interface DebugFrame {id:number;name:string;line:number;source?:{path?:string};}
export interface DebugVariable {name:string;value:string;type?:string;variablesReference:number;}
interface DebugState {
  sessionId:string|null; threadId:number|null; phase:string; frames:DebugFrame[]; variables:DebugVariable[];
  selectedFrameId:number|null; evaluation:string; evaluating:boolean; revision:number; inspection:number; evaluationSequence:number;
}
interface DebugOwner {
  key:string; generation:number; session:DevelopmentSession; state:DebugState;
  revision:number; sessionId:string; threadId:number|null;
}
const emptyDebug=():DebugState=>({sessionId:null,threadId:null,phase:'idle',frames:[],variables:[],selectedFrameId:null,evaluation:'',evaluating:false,revision:0,inspection:0,evaluationSequence:0});
const errorText=(error:unknown)=>error instanceof Error?error.message:String(error);
/** Native sessions remain tied to their own copy even when project selection changes. */
export class DevelopmentServices {
  private language:DevelopmentSession|null=null;
  private selectedProject:string|null=null;
  private views=new Map<string,{output:string;taskPhase:string;taskObservations:ObservedTask[];debug:DebugState;breakpoints:Map<string,number[]>}>();
  private debug=emptyDebug();
  private tools=new Map<string,DevelopmentSession>();
  private starting:Promise<DevelopmentSession>|null=null;
  private sequence=new Map<string,number>();
  private polling=false; private generation=0;
  private diagnosticTimer:ReturnType<typeof setTimeout>|null=null;
  problems:ProjectProblem[]=[]; tasks:TaskDefinition[]=[]; output=''; error:string|null=null;busy=false;
  taskPhase='idle';taskObservations:ObservedTask[]=[];
  get debugSessionId(){return this.debug.sessionId;}
  get debugThreadId(){return this.debug.threadId;}
  get debugPhase(){return this.debug.phase;}
  get frames(){return this.debug.frames;}
  get variables(){return this.debug.variables;}
  get selectedFrameId(){return this.debug.selectedFrameId;}
  get evaluation(){return this.debug.evaluation;}
  get evaluating(){return this.debug.evaluating;}
  breakpoints=new Map<string,number[]>();
  constructor(private api:IdeApi,private workspace:IdeWorkspace,private changed:()=>void){}
  get available(){return !!this.api.serviceStart;}
  get toolsActive(){return !!this.workspace.scopeKey&&this.tools.has(this.workspace.scopeKey);}
  bind(){this.generation++;this.debug.inspection++;this.debug.evaluationSequence++;this.debug.evaluating=false;const old=this.language;this.language=null;this.starting=null;if(old)void this.api.serviceStop?.({sessionId:old.sessionId,binding:old.binding}).catch(()=>{});if(this.selectedProject)this.views.set(this.selectedProject,{output:this.output,taskPhase:this.taskPhase,taskObservations:this.taskObservations,debug:this.debug,breakpoints:this.breakpoints});this.selectedProject=this.workspace.scopeKey;const view=this.selectedProject?this.views.get(this.selectedProject):null;Object.assign(this,view??{output:'',taskPhase:'idle',taskObservations:[],debug:emptyDebug(),breakpoints:new Map()});this.problems=[];this.tasks=[];this.error=null;this.changed();}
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
  private invalidateDebug(state=this.debug){
    state.revision++;state.inspection++;state.evaluationSequence++;
    state.frames=[];state.variables=[];state.selectedFrameId=null;state.evaluation='';state.evaluating=false;
  }
  private debugOwner():DebugOwner|null{
    const key=this.workspace.scopeKey,session=key?this.tools.get(key):null;
    if(!key||!session||!this.debug.sessionId||['idle','starting','stopping','stopped','exited'].includes(this.debug.phase))return null;
    return {key,generation:this.generation,session,state:this.debug,revision:this.debug.revision,sessionId:this.debug.sessionId,threadId:this.debug.threadId};
  }
  private currentDebug(owner:DebugOwner){
    return owner.generation===this.generation&&owner.key===this.workspace.scopeKey&&this.tools.get(owner.key)===owner.session&&
      this.debug===owner.state&&owner.state.revision===owner.revision&&owner.state.sessionId===owner.sessionId;
  }
  private async requestDebug(owner:DebugOwner,command:string,args:Record<string,unknown>={},selectionCurrent=()=>true){
    if(!this.currentDebug(owner)||!selectionCurrent())return null;
    try{
      // Never resolve the current tools session after an await: DAP handles belong to this exact target.
      const result=await this.request<Record<string,unknown>>(owner.session,{method:'debugCommand',sessionId:owner.sessionId,command,arguments:{threadId:owner.threadId,...args}});
      return this.currentDebug(owner)&&selectionCurrent()?result:null;
    }catch(error){if(this.currentDebug(owner)&&selectionCurrent()){this.error=errorText(error);this.changed();}return null;}
  }
  async stopTools(){
    const id=this.workspace.scopeKey,session=id?this.tools.get(id):null;if(!id||!session)return;
    const state=this.debug,generation=this.generation;this.invalidateDebug(state);state.phase='stopping';this.changed();
    try{
      const result=await this.api.serviceStop?.({sessionId:session.sessionId,binding:session.binding});
      if(this.tools.get(id)!==session)return;
      if(result?.phase==='exited'&&!result.error){
        this.tools.delete(id);state.phase='stopped';state.sessionId=null;state.threadId=null;
        if(this.workspace.scopeKey===id&&this.debug===state)this.taskPhase='stopped';
        else{const view=this.views.get(id);if(view?.debug===state)view.taskPhase='stopped';}
      }else if(generation===this.generation)this.error=result?.error??'Processes are still stopping. Wait before starting another run.';
    }catch(error){if(generation===this.generation)this.error=errorText(error);}
    this.changed();
  }
  toggleBreakpoint(path:string,line:number){const lines=this.breakpoints.get(path)??[];this.breakpoints.set(path,lines.includes(line)?lines.filter(value=>value!==line):[...lines,line].sort((a,b)=>a-b));if(this.debugSessionId)void this.debugCommand('setBreakpoints',{path,lines:this.breakpoints.get(path)});this.changed();}
  async startDebug(program:string){
    const key=this.workspace.scopeKey,generation=this.generation,state=this.debug;
    if(this.busy||['running','paused','starting','stopping'].includes(state.phase))return;
    this.busy=true;this.error=null;this.invalidateDebug(state);state.phase='starting';this.changed();
    const current=()=>generation===this.generation&&key===this.workspace.scopeKey&&this.debug===state;
    try{
      if(!await this.workspace.saveAll())throw Error('Save or resolve editor changes before debugging.');
      if(!current())return;
      const session=await this.session('tools');if(!current())return;
      const result=await this.request<{sessionId:string}>(session,{method:'debugStart',program,breakpoints:[...this.breakpoints].map(([path,lines])=>({path,lines}))});
      // Retain a launched target with its original copy even if selection changed during launch.
      if(this.tools.get(key!)!==session||state.phase!=='starting')return;
      state.sessionId=result.sessionId;state.phase='running';
    }catch(error){if(current()){this.error=errorText(error);state.phase='failed';}}
    finally{if(state.phase==='starting')state.phase='idle';this.busy=false;this.changed();}
  }
  async debugCommand(command:string,args:Record<string,unknown>={}){
    let owner=this.debugOwner();if(!owner)return null;
    if(['continue','next','stepIn','stepOut','disconnect'].includes(command)){
      this.invalidateDebug();this.debug.phase=command==='disconnect'?'stopping':'running';
      owner={...owner,revision:this.debug.revision};this.changed();
    }
    const result=await this.requestDebug(owner,command,args);
    if(this.currentDebug(owner))this.changed();return result;
  }
  private async inspectOwnedFrame(owner:DebugOwner,frame:DebugFrame){
    if(!this.currentDebug(owner)||this.debug.phase!=='paused'||!this.frames.includes(frame))return;
    const state=owner.state,inspection=++state.inspection;
    state.selectedFrameId=frame.id;state.variables=[];state.evaluation='';state.evaluating=false;state.evaluationSequence++;this.changed();
    const current=()=>this.currentDebug(owner)&&state.inspection===inspection&&state.selectedFrameId===frame.id;
    const result=await this.requestDebug(owner,'scopes',{frameId:frame.id},current);
    if(!current())return;
    const scopes=result?.scopes as {variablesReference:number}[]|undefined;
    if(scopes?.length){
      const values=await this.requestDebug(owner,'variables',{variablesReference:scopes[0].variablesReference},current);
      if(!current())return;
      state.variables=(values?.variables??[]) as DebugVariable[];this.changed();
    }
  }
  async inspectFrame(frame:DebugFrame){const owner=this.debugOwner();if(owner)await this.inspectOwnedFrame(owner,frame);}
  async evaluate(expression:string){
    const owner=this.debugOwner(),frameId=this.selectedFrameId;
    if(!owner||this.debugPhase!=='paused'||frameId===null)return;
    const state=owner.state,inspection=state.inspection,sequence=++state.evaluationSequence;
    state.evaluation='';state.evaluating=true;this.changed();
    const current=()=>state.inspection===inspection&&state.evaluationSequence===sequence;
    const result=await this.requestDebug(owner,'evaluate',{expression,frameId,context:'repl'},current);
    if(!this.currentDebug(owner)||!current())return;
    state.evaluation=String(result?.result??'');state.evaluating=false;this.changed();
  }
  async poll(){
    if(this.polling)return;
    const id=this.workspace.scopeKey,session=id?this.tools.get(id):null;if(!id||!session)return;
    const generation=this.generation,state=this.debug,revision=state.revision;
    const current=()=>generation===this.generation&&id===this.workspace.scopeKey&&this.tools.get(id)===session&&this.debug===state;
    this.polling=true;
    try{
      const view=await this.request<Events>(session,{method:'events',afterSequence:this.sequence.get(session.sessionId)??0});
      if(!current()||state.revision!==revision)return;
      this.sequence.set(session.sessionId,view.sequence);
      if(view.reset)this.output+='\n[Earlier output truncated]\n';
      // Apply the complete event batch before awaiting inspection: newer target events invalidate older handles.
      for(const event of view.events){
        if(event.kind==='output')this.output=(this.output+(event.text??'')).slice(-1024*1024);
        if(event.kind==='task'){if(event.observation){const observed={...event.observation,serviceSessionId:session.sessionId,binding:session.binding};const index=this.taskObservations.findIndex(value=>value.taskRunId===observed.taskRunId);this.taskObservations=index<0?[...this.taskObservations,observed].slice(-100):this.taskObservations.map((value,position)=>position===index?observed:value);}this.taskPhase=event.phase??'';if(event.phase==='exited')this.output+=`\nTask exited (${event.exitCode ?? 'signal'}).\n`;if(event.message)this.error=event.message;}
        if(event.kind==='debug'&&event.event==='stopped'&&event.sessionId&&state.phase!=='stopping'){
          this.invalidateDebug(state);state.sessionId=event.sessionId;state.threadId=Number(event.body?.threadId);state.phase='paused';
        }
        if(event.kind==='debug'&&event.sessionId===state.sessionId&&['continued','terminated','connectionClosed'].includes(event.event??'')){
          this.invalidateDebug(state);state.phase=event.event==='continued'?'running':'exited';
        }
      }
      this.changed();
      const owner=this.debugOwner();
      if(owner&&state.phase==='paused'&&!state.frames.length){
        const result=await this.requestDebug(owner,'stackTrace');if(!this.currentDebug(owner))return;
        state.frames=(result?.stackFrames??[]) as DebugFrame[];this.changed();
        if(state.frames[0])await this.inspectOwnedFrame(owner,state.frames[0]);
      }
      if(!current())return;
      if(['exited','failed'].includes(this.taskPhase)&&['idle','exited','stopped'].includes(state.phase)||state.phase==='exited'&&this.taskPhase!=='running')await this.stopTools();
    }catch(error){if(current()){this.error=errorText(error);this.changed();}}finally{this.polling=false;}
  }
  dispose(){this.generation++;this.invalidateDebug();if(this.diagnosticTimer)clearTimeout(this.diagnosticTimer);const sessions=[...(this.language?[this.language]:[]),...this.tools.values()];for(const session of sessions)void this.api.serviceStop?.({sessionId:session.sessionId,binding:session.binding}).catch(()=>{});}
}
