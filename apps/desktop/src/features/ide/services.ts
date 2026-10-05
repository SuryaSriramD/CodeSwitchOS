import type { WorkingCopyBinding, TaskStartInput, NativeProcessHistory } from '@codeswitchos/shared';
import type { IdeApi } from './api';
import type { IdeWorkspace } from './workspace';
import { sameProcessCopy, validateProcessReceipt } from './process-history';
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
export interface TaskRequest {
  input:TaskStartInput; task:TaskDefinition; processRunId:string|null; pending:boolean;
  persistence:'retained'|'pending'|null; error:string|null; historyRevision:number;
  state:'submitting'|'unconfirmed'|'awaitingObservation'|'running'|'exited'|'notStarted'|'unknown';
}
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
const pendingTaskObservation='Task observation is not retained yet. Waiting for original native evidence.';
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
  private taskRequests=new Map<string,TaskRequest>();
  private taskAttempts=new Map<string,TaskRequest[]>();
  private taskPreparing=new Set<string>();
  private diagnosticTimer:ReturnType<typeof setTimeout>|null=null;
  problems:ProjectProblem[]=[]; tasks:TaskDefinition[]=[]; output=''; error:string|null=null;busy=false;
  taskPhase='idle';taskObservations:ObservedTask[]=[];
  get taskRequest(){return this.workspace.scopeKey?this.taskRequests.get(this.workspace.scopeKey)??null:null;}
  get taskBlocked(){const attempt=this.taskRequest;return !!this.workspace.scopeKey&&this.taskPreparing.has(this.workspace.scopeKey)||!!attempt&&(attempt.pending||attempt.persistence!=='retained'||!['exited','notStarted'].includes(attempt.state));}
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
  async runTask(task:TaskDefinition){
    const key=this.workspace.scopeKey,scope=this.workspace.scope;
    if(!key||!scope||this.taskBlocked)return;
    const selected={...task,args:[...task.args]},frozenScope={...scope,...(scope.workingCopy?{workingCopy:{...scope.workingCopy}}:{})};
    this.taskPreparing.add(key);this.error=null;this.changed();
    try{
      if(!this.api.startTask||!this.api.terminalHistory)throw Error('Native task execution and history are unavailable.');
      if(!await this.workspace.saveAll())throw Error('Save or resolve editor changes before running this task.');
      if(key!==this.workspace.scopeKey||frozenScope.expectedProjectRevision!==this.workspace.projectRevision)throw Error('Working copy changed before the task started.');
      const session=await this.session('tools');
      if(key!==this.workspace.scopeKey||frozenScope.expectedProjectRevision!==this.workspace.projectRevision)throw Error('Working copy changed before the task started.');
      const attempt:TaskRequest={input:{requestId:crypto.randomUUID(),sessionId:session.sessionId,binding:{...session.binding},expectedProjectId:frozenScope.expectedProjectId,expectedProjectRevision:frozenScope.expectedProjectRevision,taskId:selected.id,version:selected.version},task:selected,processRunId:null,pending:false,persistence:null,state:'submitting',error:null,historyRevision:0};
      this.taskRequests.set(key,attempt);this.taskAttempts.set(key,[...(this.taskAttempts.get(key)??[]),attempt]);
      this.output+=`\n> ${selected.label}: ${selected.preview}\n`;
      await this.dispatchTask(key,attempt);
    }catch(error){if(this.workspace.scopeKey===key)this.error=errorText(error);}
    finally{this.taskPreparing.delete(key);this.changed();}
  }
  async recoverTaskRequest(){
    const key=this.workspace.scopeKey,attempt=this.taskRequest;
    if(!key||!attempt||attempt.pending)return;
    await this.dispatchTask(key,attempt);
  }
  private setTaskPhase(key:string,phase:string){if(this.workspace.scopeKey===key)this.taskPhase=phase;else{const view=this.views.get(key);if(view)view.taskPhase=phase;}}
  private async readTaskHistory(attempt:TaskRequest,processRunId:string){
    const input=attempt.input;
    const history=await this.workspace.processHistory.read({projectId:input.expectedProjectId,processRunId,requestId:input.requestId,binding:input.binding,kind:'namedTask',serviceSessionId:input.sessionId,projectRevision:input.expectedProjectRevision,taskId:input.taskId,version:input.version});
    if(history.intent.descriptor.program!==attempt.task.command||JSON.stringify(history.intent.descriptor.args)!==JSON.stringify(attempt.task.args))throw Error('Task history changed the reviewed command.');
    return history;
  }
  private applyTaskHistory(key:string,attempt:TaskRequest,history:NativeProcessHistory){
    if(!this.taskAttempts.get(key)?.includes(attempt)||attempt.processRunId&&attempt.processRunId!==history.intent.processRunId)throw Error('Original task request changed its process identity.');
    if(history.receipt.revision<attempt.historyRevision)return;
    attempt.historyRevision=history.receipt.revision;attempt.processRunId=history.intent.processRunId;
    const phase=history.observationPending&&this.tools.get(key)?.sessionId!==attempt.input.sessionId?'unknown':history.phase;
    attempt.state=phase==='spawnObserved'?'running':phase==='leaderExited'?'exited':phase==='launchNotStarted'||phase==='spawnFailed'?'notStarted':phase==='unknown'?'unknown':'awaitingObservation';
    attempt.error=null;if(this.taskRequests.get(key)===attempt)this.setTaskPhase(key,attempt.state);
  }
  private async dispatchTask(key:string,attempt:TaskRequest){
    if(attempt.pending)return;
    attempt.pending=true;attempt.error=null;if(this.workspace.scopeKey===key)this.error=null;
    if(attempt.state==='unconfirmed')attempt.state='submitting';
    this.setTaskPhase(key,attempt.state);this.changed();
    try{
      if(!this.api.startTask)throw Error('Native task execution is unavailable.');
      // Recovery never resolves a new service or regenerates a request/task version.
      const result=await this.api.startTask(attempt.input);
      validateProcessReceipt(result.receipt,attempt.input.expectedProjectId,result.taskRunId);
      if(result.executionAvailable!==false||!['pending','retained'].includes(result.persistence)||attempt.processRunId&&attempt.processRunId!==result.taskRunId)throw Error('Task acknowledgment changed the original process identity.');
      attempt.processRunId=result.taskRunId;attempt.persistence=result.persistence;
      // An acknowledgment alone is not a running observation.
      if(attempt.state==='submitting')attempt.state='awaitingObservation';
      this.setTaskPhase(key,attempt.state);
      this.applyTaskHistory(key,attempt,await this.readTaskHistory(attempt,result.taskRunId));
    }catch(error){
      if(['submitting','awaitingObservation'].includes(attempt.state))attempt.state='unconfirmed';
      attempt.error=errorText(error);this.setTaskPhase(key,attempt.state);if(this.workspace.scopeKey===key)this.error=attempt.error;
    }finally{attempt.pending=false;this.changed();}
  }
  private async observeTask(key:string,session:DevelopmentSession,observation:TaskProcessObservation){
    const attempt=this.taskAttempts.get(key)?.find(value=>value.input.sessionId===session.sessionId&&value.processRunId===observation.taskRunId)??this.taskRequests.get(key);
    if(!attempt||attempt.input.sessionId!==session.sessionId||!sameProcessCopy(attempt.input.binding,session.binding)||observation.taskId!==attempt.input.taskId||observation.taskVersion!==attempt.input.version||attempt.processRunId&&attempt.processRunId!==observation.taskRunId)throw Error('Task observation belongs to another original request.');
    const history=await this.readTaskHistory(attempt,observation.taskRunId);
    if(observation.cwd!==history.intent.descriptor.canonicalCwd||observation.command!==history.intent.descriptor.program||JSON.stringify(observation.args)!==JSON.stringify(history.intent.descriptor.args))throw Error('Task observation changed its original command or folder.');
    if(['prepared','launchIssued'].includes(history.phase)||history.phase==='spawnObserved'&&observation.phase!=='running')throw Error(pendingTaskObservation);
    const result=history.observations.at(-1)?.data;
    if(observation.commandCoverage!=='structuredTask'||observation.outputCoverage!=='partial'||
      [observation.startedAtMs,observation.endedAtMs,observation.durationMs].some(value=>value!==null&&(!Number.isSafeInteger(value)||value<0))||
      observation.exitCode!==null&&!Number.isSafeInteger(observation.exitCode)||
      observation.phase==='exited'&&result?.kind==='leaderExited'&&(observation.startedAtMs!==result.startedAtMs||observation.endedAtMs!==result.endedAtMs||observation.durationMs!==result.durationMs||observation.exitCode!==result.exitCode||observation.signal!==result.signal))throw Error('Task outcome differs from retained native evidence.');
    this.applyTaskHistory(key,attempt,history);
    return observation.phase===attempt.state||observation.phase==='failed'&&attempt.state==='notStarted';
  }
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
        const attempt=this.taskRequests.get(id);
        if(attempt&&!['exited','notStarted'].includes(attempt.state)){
          attempt.state='unknown';this.setTaskPhase(id,'unknown');
          if(attempt.processRunId){try{this.applyTaskHistory(id,attempt,await this.readTaskHistory(attempt,attempt.processRunId));}catch(error){attempt.error=errorText(error);}}
        }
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
      let prior=view.reset?0:this.sequence.get(session.sessionId)??0;
      if(!Number.isSafeInteger(view.sequence)||view.sequence<prior)throw Error('Development event cursor is invalid.');
      const acceptedTasks=new Map<number,boolean>();
      for(const event of view.events){
        if(!Number.isSafeInteger(event.sequence)||event.sequence<=prior||event.sequence>view.sequence)throw Error('Development event identity is invalid.');
        prior=event.sequence;
        if(event.kind==='task'&&event.observation){acceptedTasks.set(event.sequence,await this.observeTask(id,session,event.observation));if(!current()||state.revision!==revision)return;}
      }
      if(this.error===pendingTaskObservation)this.error=null;
      this.sequence.set(session.sessionId,view.sequence);
      if(view.reset)this.output+='\n[Earlier output truncated]\n';
      // Apply the complete event batch before awaiting inspection: newer target events invalidate older handles.
      for(const event of view.events){
        if(event.kind==='output')this.output=(this.output+(event.text??'')).slice(-1024*1024);
        if(event.kind==='task'&&event.observation){
          const accepted=acceptedTasks.get(event.sequence)===true;
          if(accepted){const observed={...event.observation,serviceSessionId:session.sessionId,binding:session.binding};const index=this.taskObservations.findIndex(value=>value.taskRunId===observed.taskRunId);const previous=this.taskObservations[index];if(!previous||!['exited','failed','unknown'].includes(previous.phase)){this.taskObservations=index<0?[...this.taskObservations,observed].slice(-100):this.taskObservations.map((value,position)=>position===index?observed:value);}}
          if(event.observation.phase==='exited'&&accepted)this.output+=`\nTask exited (${event.observation.exitCode ?? event.observation.signal ?? 'status unavailable'}).\n`;
          if(event.message)this.error=event.message;
        }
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
