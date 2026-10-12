import { useEffect, useState, useSyncExternalStore } from "react";
import type { CoordinatorApi, Provider } from "@codeswitchos/shared";
import { issueTaskOwner } from "./github-issue-task-owner";
export function GithubIssueTask({api, project, session, issue, issueNumber, enabled}: {api:CoordinatorApi; project:string; session:string; issue:string; issueNumber:number; enabled:boolean}) {
  const owner = issueTaskOwner(api, project, session, issue), state = useSyncExternalStore(owner.subscribe, owner.getSnapshot);
  const [provider,setProvider] = useState<Provider>("codex"), [title,setTitle] = useState(`Implement issue #${issueNumber}`), [instructions,setInstructions] = useState("");
  useEffect(() => { void owner.refresh(); }, [owner]);
  if ((api.transport !== "native" || !api.githubIssueTasks) && !state.attempted && !state.pending && state.rows.length === 0) return null;
  const current = owner.current();
  return <section aria-label={`Local task for issue ${issueNumber}`}><h6>Prepare this issue locally</h6>
    <p>Create an isolated copy of the clean committed source for the selected provider. Running the provider and publishing changes require their own approvals and qualification.</p>
    {!current && <p role="alert">The native source changed. This task is available for status and Stop only.</p>}
    <fieldset disabled={!enabled || !current || state.attempted || state.rows.length > 0}><legend>Local task details</legend>
      <label>Provider<select value={provider} onChange={e=>setProvider(e.target.value as Provider)}><option value="codex">Codex</option><option value="claude">Claude</option></select></label>
      <label>Task title<input maxLength={240} value={title} onChange={e=>setTitle(e.target.value)}/></label>
      <label>Implementation instructions<textarea maxLength={16384} value={instructions} onChange={e=>setInstructions(e.target.value)}/></label>
      <button className="button secondary" disabled={!title.trim() || !instructions.trim() || state.pending} onClick={()=>{void owner.prepare(provider,title,instructions);}}>Prepare local task</button>
    </fieldset>
    <button className="button secondary" disabled={state.refreshing} onClick={()=>{void owner.refresh();}}>Refresh retained issue tasks</button>
    {state.pending && <button className="button secondary" onClick={()=>{void owner.stop();}}>Stop local preparation</button>}
    {state.failure && <p role="alert">{state.failure}</p>}
    {state.rows.map(row=><article key={row.original} aria-label={`Local issue task ${row.original}`}>
      <p>{row.stopped ? "Stop requested; inspect the original outcome." : row.result?.phase === "prepared" ? "Isolated copy created. Provider execution still requires admission." : row.joined ? "Original preparation ended. Inspect its outcome before continuing." : row.started ? "Creating the isolated working copy…" : "Task prepared. The isolated copy has not been created."}</p>
      <small>Task reference: {row.original}</small>
      {row.result && <dl><dt>Title</dt><dd>{row.result.title}</dd><dt>Repository</dt><dd>{row.result.owner}/{row.result.repository}</dd><dt>Provider</dt><dd>{row.result.provider}</dd><dt>Source commit</dt><dd>{row.result.sourceCommit}</dd><dt>Copy reference</dt><dd>{row.result.copyId}</dd></dl>}
      {row.error && <p role="alert">The original task could not complete. Its native resources remain available for recovery.</p>}
      <button className="button secondary" disabled={!enabled || state.pending || row.started || row.stopped || !owner.canSubmit(row.original)} onClick={()=>{void owner.submit(row.original);}}>Create isolated copy</button>
      <button className="button secondary" onClick={()=>{void owner.status(row.original);}}>Refresh task status</button>
      <button className="button secondary" onClick={()=>{void owner.stop(row.original);}}>{row.stopped ? "Request task Stop again" : "Stop task"}</button>
    </article>)}
  </section>;
}
