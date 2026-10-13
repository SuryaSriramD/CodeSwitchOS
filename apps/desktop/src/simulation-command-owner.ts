import type { AppSnapshot, CoordinatorApi, SimulationCommandsApi, SimulationCommandView, SimulationOperation, SimulationRequest } from "@codeswitchos/shared";
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const hex = /^[0-9a-f]{64}$/;
const message = (e: unknown) => e instanceof Error ? e.message : typeof e === "string" ? e : "Original simulation status is unavailable.";
const signature = (api: CoordinatorApi) => { const p = api.simulationCommands; return [api.transport, p, p?.submit, p?.status, p?.list, p?.stop, p?.acknowledge]; };
function ports(api: CoordinatorApi): SimulationCommandsApi {
  const p = api.simulationCommands; if (api.transport !== "native" || !p) throw Error("Native simulation commands are unavailable.");
  return { submit: p.submit.bind(p), status: p.status.bind(p), list: p.list.bind(p), stop: p.stop.bind(p), acknowledge: p.acknowledge.bind(p) };
}
// Bound the entire JSON, including unknown fields, before clone/stringify or
// shape traversal. Count escaped UTF-8 directly without allocating long strings.
function boundedJson(value: unknown, limit: number) {
  let bytes=0,nodes=0;const seen=new Set<object>();
  const charge=(n:number)=>{bytes+=n;if(bytes>limit)throw Error("Simulation JSON is too large or invalid.");};
  const string=(v:string)=>{charge(2);for(let i=0;i<v.length;i++){
    const c=v.charCodeAt(i);
    if(c===34 || c===92){charge(2);continue;}
    if(c<32){charge([8,9,10,12,13].includes(c)?2:6);continue;}
    if(c>=0xd800 && c<=0xdbff){const low=v.charCodeAt(i+1);if(low>=0xdc00 && low<=0xdfff){charge(4);i++;}else charge(6);continue;}
    if(c>=0xdc00 && c<=0xdfff){charge(6);continue;}
    charge(c<128?1:c<2048?2:3);
  }};
  const walk=(v:unknown,depth:number)=>{
    if(++nodes>Math.min(65536,limit) || depth>64)throw Error("Simulation JSON is too large or invalid.");
    if(v===null){charge(4);return;}if(typeof v==="string"){string(v);return;}
    if(typeof v==="boolean"){charge(v?4:5);return;}if(typeof v==="number"){if(!Number.isFinite(v))throw Error("Simulation JSON is invalid.");charge(String(v).length);return;}
    if(!v || typeof v!=="object" || seen.has(v))throw Error("Simulation JSON is invalid.");
    seen.add(v);charge(2);
    const field=(key:string)=>{const d=Object.getOwnPropertyDescriptor(v,key);if(!d || !Object.hasOwn(d,"value"))throw Error("Simulation JSON is invalid.");return d.value;};
    if(Array.isArray(v)){if(v.length>Math.min(65536,limit))throw Error("Simulation JSON is too large.");for(let i=0;i<v.length;i++){if(i)charge(1);walk(field(String(i)),depth+1);}}
    else{const proto=Object.getPrototypeOf(v);if(proto!==Object.prototype && proto!==null)throw Error("Simulation JSON is invalid.");let first=true;for(const key in v){if(!first)charge(1);first=false;string(key);charge(1);walk(field(key),depth+1);}}
    seen.delete(v);
  };walk(value,0);
}
/** The native Command codec uses these fixed keys, before persistence redaction. */
export async function simulationRequestDigest(request: SimulationRequest) {
  boundedJson(request,65536);
  const p = request.operation;
  const operation = p.type === "proposeDemoPlan" ? { type: p.type, objective: p.objective, supervisor_provider: p.supervisorProvider, worker_providers: p.workerProviders } : { type: p.type };
  const bytes = new TextEncoder().encode(JSON.stringify({ commandId: request.commandId, expectedRevision: request.expectedRevision, actor: { role: "user" }, operation }));
  if (!uuid.test(request.commandId) || !Number.isSafeInteger(request.expectedRevision) || request.expectedRevision < 1 || bytes.byteLength > 65536) throw Error("Simulation command identity or size is invalid.");
  return [...new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))].map(n => n.toString(16).padStart(2, "0")).join("");
}
function snapshotShape(s: AppSnapshot) {
  const text = (v: unknown) => typeof v === "string";
  const integer = (v: unknown) => Number.isSafeInteger(v) && (v as number) >= 0;
  const strings = (v: unknown) => Array.isArray(v) && v.every(text);
  const agent = (v: unknown): boolean => {
    if (!v || typeof v !== "object") return false;
    const a = v as Record<string, unknown>;
    return [a.id,a.name,a.currentTask].every(text) && ["supervisor","worker"].includes(String(a.role))
      && ["claude","codex"].includes(String(a.provider)) && text(a.status) && integer(a.generation) && integer(a.contextWatermark);
  };
  if (!s || !integer(s.revision) || s.revision < 1 || s.mode !== "simulation" || !text(s.storage)
    || !s.project || !uuid.test(s.project.id) || ![s.project.name,s.project.rootPath,s.project.createdAt].every(text)
    || !Array.isArray(s.events) || !Array.isArray(s.deliveries) || !Array.isArray(s.capabilities)) return false;
  if (!s.events.every(e => e && [e.id,e.timestamp,e.actorId,e.actorName,e.title,e.detail].every(text) && integer(e.sequence)
    && ["declared","observed","validated","system"].includes(e.kind) && typeof e.simulation === "boolean")) return false;
  if (!s.deliveries.every(d => d && [d.id,d.sourceAgentId,d.targetAgentId,d.sourceEventId,d.summary].every(text) && integer(d.watermark)
    && ["published","queued","included","acknowledged"].includes(d.status))) return false;
  if (!s.capabilities.every(c => c && [c.id,c.name,c.status,c.detail].every(text))) return false;
  if (s.team !== null) {
    const t=s.team;
    if (!t || !uuid.test(t.id) || !text(t.objective) || !["draft","running","paused","completed","stopped"].includes(t.status) || !integer(t.simulationStep)
      || !agent(t.supervisor) || !Array.isArray(t.workers) || !t.workers.every(agent) || !t.plan || !integer(t.plan.revision)
      || !["draft","approved"].includes(t.plan.status) || !Array.isArray(t.plan.assignments)
      || !t.plan.assignments.every(a => a && [a.id,a.title,a.workerId].every(text) && strings(a.scope) && strings(a.acceptanceChecks) && strings(a.dependsOn))) return false;
  }
  return true;
}
function valid(v: SimulationCommandView, id: string, digest: string) {
  boundedJson(v,2*1024*1024+32768);
  if (!v || v.requestId !== id || v.requestDigest !== digest || !uuid.test(id) || !hex.test(digest)
    || typeof v.recoveryRequired !== "boolean" || (v.recoveryRequired && (!v.joined || v.error === null))
    || typeof v.joined !== "boolean" || typeof v.returned !== "boolean" || typeof v.stopped !== "boolean"
    || (v.publication !== null && (!uuid.test(v.publication) || !v.joined))
    || (!v.joined && (v.error !== null || v.snapshot !== null))
    || (v.joined && (v.publication === null || (v.error === null) === (v.snapshot === null)))
    || (v.error !== null && (typeof v.error !== "string" || v.error.length > 16384))) throw Error("Simulation reply does not match the original command.");
  if (v.snapshot !== null) {
    const s = v.snapshot;boundedJson(s,2*1024*1024);
    if (!snapshotShape(s)) throw Error("Original simulation result is invalid or too large.");
  }
  return structuredClone(v);
}
export interface SimulationTask {
  id: string; request: SimulationRequest | null; digest: string | null; port: SimulationCommandsApi; source: unknown[];
  view: SimulationCommandView | null; error: string | null; submitted: boolean; submitting: boolean; polling: boolean;
  stopping: boolean; acknowledging: boolean; acknowledged: boolean; incorporated: boolean; stopRequested: boolean;
  exists: boolean; stopConfirmed: boolean; stopReplay: boolean;
  resolve?: (value: AppSnapshot) => void; reject?: (error: Error) => void;
}
const owners = new WeakMap<CoordinatorApi, SimulationOwner>();
export function simulationOwner(api: CoordinatorApi, previous?: SimulationOwner) {
  if (previous && (previous.retained || previous.rows.length > 0)) { owners.set(api, previous); return previous; }
  let owner = owners.get(api); if (!owner || (!owner.retained && owner.rows.length === 0 && owner.api !== api)) { owner = new SimulationOwner(api); owners.set(api, owner); } return owner;
}
export class SimulationOwner {
  private revision = 0; private listeners = new Set<() => void>(); private observing: SimulationTask | null = null;
  task: SimulationTask | null = null; rows: SimulationCommandView[] = []; refreshing = false; error: string | null = null;
  private rowsPort: SimulationCommandsApi | null = null; private rowsSource: unknown[] = [];
  constructor(readonly api: CoordinatorApi) {}
  subscribe = (notify: () => void) => { this.listeners.add(notify); return () => { this.listeners.delete(notify); }; };
  snapshot = () => this.revision;
  private changed() { this.revision++; this.listeners.forEach(f => f()); }
  get retained() { return this.task !== null && !this.task.acknowledged; }
  current(api: CoordinatorApi) { return api === this.api && api.transport === "native" && !!api.simulationCommands && (!this.retained || this.task!.source.every((v,i) => v === signature(api)[i])); }
  private create(id: string, port = ports(this.api), source: unknown[] = signature(this.api)): SimulationTask {
    return { id, port, source, request:null, digest:null, view:null, error:null, submitted:false, submitting:false, polling:false, stopping:false, acknowledging:false, acknowledged:false, incorporated:false, stopRequested:false, exists:false, stopConfirmed:false, stopReplay:false };
  }
  run(operation: SimulationOperation, expectedRevision: number): Promise<AppSnapshot> {
    if (!this.current(this.api) || this.retained || this.rows.length) return Promise.reject(Error("Resolve the original simulation command before starting another action."));
    const request={commandId:crypto.randomUUID(),expectedRevision,operation};
    try{boundedJson(request,65536);}catch(error){return Promise.reject(error);}
    const task = this.create(request.commandId); task.request = structuredClone(request); task.submitting = true; this.task = task; this.changed();
    const response = new Promise<AppSnapshot>((resolve,reject) => { task.resolve = resolve; task.reject = reject; });
    void simulationRequestDigest(task.request).then(digest => {
      task.digest = digest;
      if (!this.current(this.api) || task.stopRequested) { task.acknowledged = true; throw Error("Simulation command stopped before native submission."); }
      task.submitted = true; this.observe(task);
      return task.port.submit(structuredClone(task.request!)).then(view => this.accept(task,view));
    }).catch(e => { if (!task.view?.joined) { task.error = message(e); task.reject?.(Error(task.error)); task.reject = undefined; task.resolve = undefined; if (!task.submitted) task.acknowledged = true; } }).finally(() => { task.submitting=false; this.changed(); });
    return response;
  }
  private accept(task: SimulationTask, value: SimulationCommandView) {
    if (this.task !== task || task.acknowledged || !task.digest) return;
    const next = valid(value,task.id,task.digest), old=task.view;
    if(next.snapshot && task.request && next.snapshot.revision !== task.request.expectedRevision + 1) throw Error("Original simulation result revision changed.");
    task.exists=true; task.stopConfirmed ||= next.stopped;
    if (old?.joined && !next.joined) return;
    if (old?.joined && (old.publication !== next.publication || old.error !== next.error || old.recoveryRequired !== next.recoveryRequired || JSON.stringify(old.snapshot)!==JSON.stringify(next.snapshot))) throw Error("Original simulation outcome changed.");
    task.view = { ...next, returned:next.returned || old?.returned === true, stopped:next.stopped || old?.stopped === true || task.stopRequested }; task.error=next.error;
    if (next.joined) {
      if (next.snapshot && !task.stopRequested && !next.stopped && this.current(this.api)) task.resolve?.(structuredClone(next.snapshot));
      else task.reject?.(Error(next.error ?? "Original command completed after Stop or a changed native source. Inspect its retained result."));
      task.resolve=undefined; task.reject=undefined;
    }
    this.changed(); this.replayStop(task);
  }
  async inspect(task=this.task) {
    if (!task?.submitted || !task.digest || task.polling || task.acknowledged) return;
    task.polling=true; this.changed();
    try { this.accept(task,await task.port.status(task.id)); }
    catch(e) { if (!task.view?.joined) task.error=message(e); }
    finally { task.polling=false; this.changed(); }
  }
  private observe(task: SimulationTask) {
    if (this.observing===task) return; this.observing=task;
    const waiting=setTimeout(()=>{if(this.task===task && !task.view?.joined){task.reject?.(Error("The original simulation command is still pending. Inspect or stop it from recovery controls."));task.reject=undefined;task.resolve=undefined;this.changed();}},10000);
    void (async()=>{const end=Date.now()+10000;try { for(let n=0;n<40 && Date.now()<end && this.task===task && !task.view?.joined && !task.acknowledged;n++){await this.inspect(task);if(!task.view?.joined) await new Promise(r=>setTimeout(r,250));}} finally {clearTimeout(waiting);if(this.observing===task)this.observing=null;this.changed();}})();
  }
  private replayStop(task: SimulationTask) {
    if (this.task!==task || !task.exists || !task.stopRequested || task.stopConfirmed || task.stopReplay || task.stopping || task.acknowledged) return;
    task.stopReplay=true; void this.stopOriginal(task);
  }
  private async stopOriginal(task: SimulationTask) {
    task.stopping=true;this.changed();try {await task.port.stop(task.id);task.stopConfirmed=true;}catch(e){task.error=message(e);}finally{task.stopping=false;this.changed();this.replayStop(task);}
  }
  async stop(){const task=this.task;if(!task || task.stopping || task.acknowledged)return;task.stopRequested=true;this.changed();if(task.submitted)await this.stopOriginal(task);}
  incorporate(task: SimulationTask) { if(this.task===task && task.view?.joined){task.incorporated=true;this.changed();} }
  async acknowledge(){const task=this.task,view=task?.view;if(!task || !task.incorporated || !view?.joined || view.recoveryRequired || !view.publication || task.acknowledging || task.acknowledged)return;task.acknowledging=true;this.changed();try{await task.port.acknowledge(task.id,view.publication);task.acknowledged=true;task.error=null;this.rows=this.rows.filter(r=>r.requestId!==task.id);}catch(e){task.error=message(e);}finally{task.acknowledging=false;this.changed();}}
  async refresh(){if(this.refreshing || this.retained || !this.current(this.api))return;const source=signature(this.api),port=ports(this.api);this.refreshing=true;this.changed();try{const rows=await port.list();if(this.retained || source.some((v,i)=>v!==signature(this.api)[i]))return;if(rows.length>4 || new Set(rows.map(r=>r.requestId)).size!==rows.length)throw Error("Retained simulation page is invalid.");this.rows=rows.map(r=>valid(r,r.requestId,r.requestDigest));this.rowsPort=port;this.rowsSource=source;this.error=null;}catch(e){this.error=message(e);}finally{this.refreshing=false;this.changed();}}
  recover(id:string){if(this.retained || !this.rowsPort)return;const row=this.rows.find(r=>r.requestId===id);if(!row)return;const task=this.create(id,this.rowsPort,this.rowsSource);task.digest=row.requestDigest;task.submitted=true;this.task=task;this.accept(task,row);this.observe(task);}
}
