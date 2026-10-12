import type { ExternalActionStatus, ExternalBrokerApi, ExternalBrokerView, ExternalReadSelection } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
const failure = () => new Error("The original GitHub read session could not be verified. Refresh its retained status before continuing.");
const uuid = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
function object(v: unknown, fields: string[]): Record<string, unknown> {
  if (!v || typeof v !== "object" || Array.isArray(v)) throw failure();
  const r = v as Record<string, unknown>;
  if (Object.keys(r).length !== fields.length || fields.some(k => !Object.hasOwn(r,k))) throw failure();
  return r;
}
export const brokerIdentity = (v: ExternalBrokerView) => JSON.stringify([v.original,v.approvalOriginal,v.project]);
function action(value: unknown, expected?: string): ExternalActionStatus {
  const a=object(value,["original","phase","stopped","failure"]);
  if (!uuid(a.original) || (expected !== undefined && a.original !== expected) || typeof a.stopped !== "boolean"
    || !["queued","prepared","dispatchClaimed","completed","stoppedBeforeDispatch","failedBeforeDispatch","uncertain","rejectedBeforeDispatch"].includes(String(a.phase))
    || (a.failure !== null && !["stopped","unavailable","bound","protocol","authentication","transport","journal","catalogChanged","qualification"].includes(String(a.failure)))) throw failure();
  return structuredClone(a) as unknown as ExternalActionStatus;
}
function readRequest(selection: ExternalReadSelection) {
  if (selection.kind === "file") {
    const r=object(selection,["kind","path","ref"]);
    if (typeof r.path !== "string" || r.path.length>1024 || r.path.includes("\\") || /[\x00-\x1f\x7f]/.test(r.path) || r.path.split("/").some(p=>!p||p==="."||p==="..")
      || typeof r.ref !== "string" || r.ref.length>256 || !/^refs\/(heads|tags|pull)\/[a-zA-Z0-9/_\-.]+$/.test(r.ref) || r.ref.includes("..") || r.ref.endsWith(".") || r.ref.split("/").some(p=>!p||p.startsWith(".")||p.endsWith(".lock"))) throw failure();
    return {tool:"get_file_contents",arguments:{path:r.path,ref:r.ref}};
  }
  const r=object(selection,["kind","number"]);
  if (!["issue","pullRequest"].includes(String(r.kind)) || !Number.isSafeInteger(r.number) || (r.number as number)<1 || (r.number as number)>2147483647) throw failure();
  return {tool:r.kind === "issue" ? "issue_read" : "pull_request_read",arguments:{method:"get",[r.kind === "issue" ? "issue_number" : "pullNumber"]:r.number}};
}
export function createExternalBrokerApi(invoke: Invoke): ExternalBrokerApi {
  const originals=new Map<string,string>(), actions=new Map<string,string>();
  function id(value:string) {if(!uuid(value))throw failure();}
  function parse(value:unknown,expected?:string):ExternalBrokerView {
    const v=object(value,["original","approvalOriginal","project","phase","stopped","starterJoined","sdkJoined","actions"]);
    if(!uuid(v.original)||!uuid(v.approvalOriginal)||!uuid(v.project)||(expected!==undefined&&v.original!==expected)
      ||!["qualificationRequired","starting","running","recoveryRequired"].includes(String(v.phase))
      ||typeof v.stopped!=="boolean"||typeof v.starterJoined!=="boolean"||typeof v.sdkJoined!=="boolean"||!Array.isArray(v.actions)||v.actions.length>8)throw failure();
    const result={...v,actions:v.actions.map(a=>action(a))} as unknown as ExternalBrokerView;
    if(new Set(result.actions.map(a=>a.original)).size!==result.actions.length || (originals.has(result.original)&&originals.get(result.original)!==brokerIdentity(result))
      || result.actions.some(a=>actions.has(a.original)&&actions.get(a.original)!==result.original))throw failure();
    return result;
  }
  function retain(v:ExternalBrokerView) {originals.set(v.original,brokerIdentity(v));for(const a of v.actions)actions.set(a.original,v.original);return v;}
  function retainAction(original:string,value:unknown,expected?:string) {const a=action(value,expected);if(actions.has(a.original)&&actions.get(a.original)!==original)throw failure();actions.set(a.original,original);return a;}
  function bound(original:string,actionId:string) {id(original);id(actionId);if(actions.get(actionId)!==original)throw failure();}
  return {
    async prepare(approvalOriginal) {id(approvalOriginal);const v=parse(await invoke("prepare_github_broker",{approvalOriginal}));if(v.approvalOriginal!==approvalOriginal)throw failure();return retain(v);},
    async start(original) {id(original);return retain(parse(await invoke("start_github_broker",{original}),original));},
    async status(original) {id(original);return retain(parse(await invoke("github_broker_status",{original}),original));},
    async list() {const raw=await invoke<unknown>("get_github_brokers");if(!Array.isArray(raw)||raw.length>16)throw failure();const values=raw.map(v=>parse(v));if(new Set(values.map(v=>v.original)).size!==values.length)throw failure();const owners=new Map(actions);for(const v of values)for(const a of v.actions){if(owners.has(a.original)&&owners.get(a.original)!==v.original)throw failure();owners.set(a.original,v.original);}return values.map(retain);},
    async stop(original) {id(original);await invoke("cancel_github_broker",{original});},
    async prepareRead(original,selection) {id(original);const request=readRequest(selection);const a=retainAction(original,await invoke("prepare_github_read",{original,request}));if(a.phase!=="prepared"||a.stopped)throw failure();return a;},
    async submitRead(original,actionId) {bound(original,actionId);return retainAction(original,await invoke("submit_github_read",{original,action:actionId}),actionId);},
    async stopRead(original,actionId) {bound(original,actionId);await invoke("cancel_github_read",{original,action:actionId});},
  };
}

export { action as parseExternalActionStatus };
