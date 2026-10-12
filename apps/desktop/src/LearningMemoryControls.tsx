import { useState, useSyncExternalStore } from "react";
import type { ChatExportMemorySelector, LearningCandidateRef, MemoryOperation } from "@codeswitchos/shared";
import type { LearningApiOwner, LearningProject } from "./learning-owner";
import { MemoryArchiveExport } from "./ChatArchiveExport";
import { memoryOwner } from "./learning-memory-owner";
export function LearningMemoryControls({ api, project, candidate }: { api: LearningApiOwner; project: LearningProject; candidate: LearningCandidateRef }) {
 const owner = memoryOwner(api); useSyncExternalStore(owner.subscribe, owner.snapshot, owner.snapshot);
 const [error, setError] = useState<string | null>(null), [replacement, setReplacement] = useState({ proposalId: "", version: "1", candidateDigest: "" });
 const [includeActive, setIncludeActive] = useState(false), [selectedVersions,setSelectedVersions] = useState<ChatExportMemorySelector[]>([]);
 const inspected = owner.currentInspection(project, candidate);
 const history = owner.currentHistory(project, candidate);
 const selectedControls = selectedVersions.filter(v => v.candidate.projectId === project.id && v.proposal === candidate.proposalId && history?.records.some(r => r.original === v.original && r.revision === v.revision && r.candidate.candidateDigest === v.candidate.candidateDigest));
 const task = owner.task, current = task?.project.id === project.id && task.project.revision === project.revision;
 const run = (operation: () => Promise<unknown> | unknown) => { setError(null); void Promise.resolve().then(operation).catch(e => setError(e instanceof Error ? e.message : String(e))); };
 const change = (operation: MemoryOperation) => run(() => owner.change(project, candidate, operation));
 return <section aria-label="Memory controls"><h3>Memory controls</h3>
 <p>Enable requires this exact memory to have been evaluated and explicitly promoted. Changes affect future turns; saved evaluations remain available.</p>
 {!owner.available && <p>These controls require the native desktop app.</p>}
 <button disabled={!owner.canStart} onClick={() => run(() => owner.warm(project, candidate))}>Inspect memory controls</button>
 {inspected && <><p role="status">{inspected.record ? `${inspected.record.state.status} · control version ${inspected.record.revision}${inspected.record.state.pinned ? " · pinned" : ""}` : "No authenticated control is available. Choose an explicit change to establish one."}</p>
 <div className="learning-actions">{([['enable', 'Enable reviewed memory'], ['disable', 'Disable memory'], [inspected.record?.state.pinned ? 'unpin' : 'pin', inspected.record?.state.pinned ? 'Unpin memory' : 'Pin reviewed memory'], ['reject', 'Reject memory'], ['expire', 'Expire memory'], ['delete', 'Delete from future context']] as const).map(([kind, label]) => <button key={kind} disabled={!owner.canStart} onClick={() => change({ kind })}>{label}</button>)}</div>
 {inspected.omissions.map((text, i) => <p key={i}>{text}</p>)}
 <details><summary>Supersede with an exact proposal</summary><p>The replacement remains subject to its own evaluation and explicit promotion.</p><label>Replacement proposal<input value={replacement.proposalId} onChange={e => setReplacement({ ...replacement, proposalId: e.target.value })}/></label><label>Proposal version<input type="number" min="1" value={replacement.version} onChange={e => setReplacement({ ...replacement, version: e.target.value })}/></label><label>Candidate digest<input value={replacement.candidateDigest} onChange={e => setReplacement({ ...replacement, candidateDigest: e.target.value })}/></label><button disabled={!owner.canStart || !replacement.proposalId || !replacement.candidateDigest || !Number.isSafeInteger(Number(replacement.version)) || Number(replacement.version) < 1} onClick={() => change({ kind: "supersede", replacement: { projectId: project.id, proposalId: replacement.proposalId, version: Number(replacement.version), candidateDigest: replacement.candidateDigest } })}>Supersede memory</button></details>
 <button disabled={!owner.canStart || !inspected.record} onClick={() => run(() => owner.loadHistory(project, candidate))}>Load control history</button></>}
 {history && <><ol>{history.records.map(record => <li key={record.revision}>Version {record.revision} · {record.state.status}{record.state.pinned ? ' · pinned' : ''}<button disabled={!owner.canStart || !inspected || record.revision >= (inspected.record?.revision ?? 0)} onClick={() => change({ kind: "rollback", revision: record.revision })}>Restore control version {record.revision}</button><label><input type="checkbox" checked={selectedVersions.some(v => v.original === record.original)} disabled={!owner.canStart || selectedVersions.length >= 16 && !selectedVersions.some(v => v.original === record.original)} onChange={e => setSelectedVersions(e.target.checked ? [...selectedVersions,{proposal:record.proposal,original:record.original,revision:record.revision,candidate:record.candidate}] : selectedVersions.filter(v => v.original !== record.original))}/>Include control version {record.revision} in export</label><details><summary>Original control receipt</summary><pre>{JSON.stringify(record, null, 2)}</pre></details></li>)}</ol>{history.nextBefore !== null && <button disabled={!owner.canStart} onClick={() => run(() => owner.loadHistory(project, candidate, history.nextBefore))}>Older control versions</button>}</>}
 {task && !task.acknowledged && <div role="status"><p>{current ? "Memory request" : `Retained request for ${task.project.name}`} · {task.request.requestId}</p><p>{task.view?.joined ? "Original result retained." : "Inspecting the original request."}</p>
 <button disabled={task.polling || task.acknowledged} onClick={() => owner.inspectOriginal()}>Inspect original memory request</button>
 <button disabled={task.stopping || task.acknowledged} onClick={() => owner.stop()}>Stop memory request</button>
 {task.error && !task.view?.joined && <button disabled={task.submitting || task.polling || task.observing} onClick={() => owner.recoverOriginal()}>Recover original memory request</button>}
 {task.view?.joined && !task.view.recoveryRequired && <button disabled={task.acknowledging} onClick={() => owner.acknowledge()}>Acknowledge retained result</button>}
 {task.error && <p role="alert">{task.error}</p>}</div>}
 {api.previewMemoryExport && <><label><input type="checkbox" checked={includeActive} disabled={!inspected?.selectionRevision || !owner.canStart} onChange={e=>setIncludeActive(e.target.checked)}/>Include the inspected active learning selection</label>
 <MemoryArchiveExport api={api} projectId={project.id} snapshotRevision={project.revision}
 selection={{activeSelectionRevision:includeActive ? inspected?.selectionRevision ?? null : null,controls:selectedControls}}
 enabled={owner.canStart && !!inspected && (!includeActive || !!inspected.selectionRevision) && (includeActive || selectedControls.length > 0)}/></>}
 {error && <p role="alert">{error}</p>}
 </section>;
}
