import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { LearningCandidate, LearningCandidateRef, LearningDataQuery, LearningDraft, LearningEvidenceRequest, LearningInspection, LearningProcedure, LearningReceipt, LearningRisk, SkillVersionRef } from "@codeswitchos/shared";
import { learningOwner, type LearningApiOwner, type LearningProject } from "./learning-owner";
import { evidenceRequest, learningEvidencePin, sameLearning, validateLearningDraft } from "./learning-validation";
import { readSkillFile, skillSha256 } from "./skills-hub-file";
import { CheckpointSearch } from "./CheckpointSearch";
import { ChatArchive } from "./ChatArchive";
import { FileEvidence } from "./FileEvidence";
import { NativeCheckEvidence } from "./NativeCheckEvidence";
import { NativeProcessEvidence } from "./NativeProcessEvidence";
import "./LearningProposals.css";
import { LearningMemoryControls } from "./LearningMemoryControls";
import { memoryOwner } from "./learning-memory-owner";
import { LearningReviewQueue } from "./LearningReviewQueue";
import {LearningEvaluation} from "./features/learning/LearningEvaluation";
type Kind = "memoryAdd" | "skillCreate" | "skillPatch";
const procedureKeys = ["preconditions", "inputs", "outputs", "steps", "verification", "failureHandling", "rollback"] as const;
const fieldNames: Record<typeof procedureKeys[number], string> = {
    preconditions: "Preconditions", inputs: "Inputs", outputs: "Outputs", steps: "Steps", verification: "Verification", failureHandling: "Failure handling", rollback: "Rollback"
};
interface Form {
    formId: string;
    project: LearningProject;
    proposalId: string;
    previous: LearningCandidateRef | null;
    title: string;
    rationale: string;
    risk: LearningRisk;
    confidence: string;
    kind: Kind;
    text: string;
    applicability: string;
    procedure: Record<typeof procedureKeys[number], string>;
    evidence: LearningEvidenceRequest[];
    baseline: SkillVersionRef | null;
}
function newForm(project: LearningProject, prior?: LearningInspection): Form {
    const c = prior?.candidate ?? null, p = c?.content;
    return {
        formId: crypto.randomUUID(), project: { ...project }, proposalId: prior?.receipt.request.reference.proposalId ?? crypto.randomUUID(), previous: prior?.receipt.request.reference ?? null, title: c?.title ?? "", rationale: c?.rationale ?? "", risk: c?.risk ?? "low", confidence: String(c?.confidenceBasisPoints ?? 0), kind: p?.kind ?? "memoryAdd", text: p?.kind === "memoryAdd" ? p.text : "", applicability: p && p.kind !== "memoryAdd" ? p.procedure.applicability : "", procedure: Object.fromEntries(procedureKeys.map(k => [k, p && p.kind !== "memoryAdd" ? p.procedure[k].join("\n") : ""])) as Form["procedure"], evidence: c?.evidence.map(learningEvidencePin) ?? [], baseline: p?.kind === "skillPatch" ? p.baseline : null
    };
}
function labelEvidence(e: LearningEvidenceRequest) {
    if (e.kind === "nativeObservation") return `Recorded ${e.pin.kind === "ordinaryChat" ? "conversation" : e.pin.kind} evidence`;
    return e.kind === "skillVersion" ? `Skill ${e.reference.namespace}/${e.reference.name} · ${e.reference.version}` : `Imported history · section ${e.pin.sectionIndex + 1}`;
}
export function LearningProposals({ api, projectId, projectRevision, projectName }: {
    api: LearningApiOwner;
    projectId: string | null;
    projectRevision: number;
    projectName: string;
}) {
    const heading = useRef<HTMLHeadingElement>(null);
    const owner = learningOwner(api);
    useSyncExternalStore(owner.subscribe, owner.snapshot, owner.snapshot);
    const project: LearningProject | null = projectId ? {
        id: projectId, revision: projectRevision, name: projectName
    } : null;
    const [form, setForm] = useState<Form | null>(null), [error, setError] = useState<string | null>(null), [file, setFile] = useState<{
        name: string;
        content: string;
        inputHash: string;
        project: LearningProject;
        formId: string;
        choiceId: string;
    } | null>(null), [reading, setReading] = useState(false);
    const current = useRef({
        api, projectId, projectRevision, active: true, fileEpoch: 0
    });
    current.current.api = api;
    current.current.projectId = projectId;
    current.current.projectRevision = projectRevision;
    useEffect(() => {
        current.current.active = true;
        return () => {
            current.current.active = false;
            current.current.fileEpoch++;
        };
    }, [api]);
    useEffect(() => {
        current.current.fileEpoch++;
        setReading(false);
        setFile(null);
    }, [projectId, projectRevision, api]);
    const sameProject = (p: LearningProject) => p.id === projectId && p.revision === projectRevision;
    const editable = !!form && sameProject(form.project) && api.transport === "native" && !owner.saveUnresolved;
    const canRead = owner.canRead && !reading;
    const update = (patch: Partial<Form>) => setForm(f => f ? { ...f, ...patch } : null);
    const read = (query: LearningDataQuery, p: LearningProject) => {
        setError(null);
        owner.newRead({ kind: "data", query }, p);
    };
    const start = (prior?: LearningInspection) => {
        if (!project || !canRead)
            return;
        if (prior && (!prior.candidate || prior.receipt.request.reference.projectId !== project.id))
            return;
        setForm(newForm(project, prior));
        setFile(null);
        setError(null);
        current.current.fileEpoch++;
    };
    const addEvidence = (input: LearningEvidenceRequest) => {
        if (!editable || !form)
            return;
        const e = evidenceRequest(input);
        if (form.evidence.some(x => sameLearning(x, e)))
            return;
        if (form.evidence.length >= 16) {
            setError("Choose at most 16 evidence references.");
            return;
        }
        update({ evidence: [...form.evidence, e] });
    };
    const loadSources = (kind: "sourcesHistory" | "sourcesSkills") => {
        if (!project || !editable)
            return;
        const scope = { expectedProjectId: project.id, expectedProjectRevision: project.revision };
        read(kind === "sourcesHistory" ? {
            kind, request: {
                ...scope, expectedHistoryRevision: null, after: 0, limit: 16
            }
        } : {
            kind, request: {
                scope, expectedRegistryRevision: null, after: 0, limit: 16
            }
        }, project);
    };
    const selectFile = async (f: File) => {
        if (!project || !editable)
            return;
        const p = { ...project }, formId = form!.formId, choiceId = crypto.randomUUID(), epoch = ++current.current.fileEpoch;
        setFile(null);
        setReading(true);
        setError(null);
        try {
            const content = await readSkillFile(f), inputHash = await skillSha256(content);
            const live = current.current;
            if (live.active && live.api === api && live.fileEpoch === epoch && live.projectId === p.id && live.projectRevision === p.revision)
                setFile({
                    name: f.name, content, inputHash, project: p, formId, choiceId
                });
        }
        catch (e) {
            if (current.current.active && current.current.fileEpoch === epoch)
                setError(e instanceof Error ? e.message : "File unavailable.");
        }
        finally {
            if (current.current.active && current.current.fileEpoch === epoch)
                setReading(false);
        }
    };
    const prepare = () => {
        if (!form || !project || !editable || !canRead)
            return;
        try {
            const bundle = owner.bundle;
            const procedure: LearningProcedure = {
                applicability: form.applicability, ...Object.fromEntries(procedureKeys.map(k => [k, form.procedure[k].split("\n").filter(line => line.trim().length > 0)]))
            } as LearningProcedure;
            let content: LearningDraft["content"] = { kind: "memoryAdd", text: form.text };
            if (form.kind !== "memoryAdd") {
                if (!bundle || !file || file.formId !== form.formId || bundle.choice?.formId !== form.formId || bundle.choice?.choiceId !== file.choiceId || bundle.view.inputHash !== file.inputHash || !sameProject(bundle.project) || !sameProject(file.project))
                    throw new Error("Preview this selected complete bundle before preparing the proposal.");
                if (form.kind === "skillPatch") {
                    if (!form.baseline)
                        throw new Error("Choose the exact saved skill version to patch.");
                    content = {
                        kind: form.kind, baseline: form.baseline, reference: bundle.view.reference, procedure
                    };
                }
                else
                    content = {
                        kind: form.kind, reference: bundle.view.reference, procedure
                    };
            }
            const draft = validateLearningDraft({
                scope: { expectedProjectId: project.id, expectedProjectRevision: project.revision }, proposalId: form.proposalId, expectedVersion: form.previous?.version ?? 0, previous: form.previous, title: form.title, rationale: form.rationale, confidenceBasisPoints: Number(form.confidence), risk: form.risk, content, evidence: form.evidence
            });
            owner.newRead({
                kind: "prepare", draft, bundlePreviewId: form.kind === "memoryAdd" ? null : bundle!.view.previewId
            }, project);
            setError(null);
        }
        catch (e) {
            setError(e instanceof Error ? e.message : "Complete the proposal fields.");
        }
    };
    const discardRead = (button: HTMLButtonElement) => {
        const previous = owner.read, hadFocus = button.ownerDocument.activeElement === button;
        owner.discardUnstarted();
        if (previous && owner.read === null && hadFocus)
            heading.current?.focus();
    };
    const finishRecovery = (button: HTMLButtonElement) => {
        const previous = owner.save, hadFocus = button.ownerDocument.activeElement === button;
        owner.finishSave();
        if (previous && owner.save === null && hadFocus)
            heading.current?.focus();
    };
    const r = owner.read, result = r?.view?.result, s = owner.save, p = owner.prepared;
    const inspect = (receipt: LearningReceipt, origin: LearningProject) => read({ kind: "inspect", request: receipt.request.reference }, origin);
    const receiptRow = (receipt: LearningReceipt, origin: LearningProject) => <li key={`${receipt.request.reference.proposalId}:${receipt.request.reference.version}`}>
    <span>Proposal {receipt.request.reference.proposalId} · Version {receipt.request.reference.version}</span>
    <span>Staged · Unevaluated</span>
    <button aria-label={`Inspect proposal ${receipt.request.reference.proposalId}, version ${receipt.request.reference.version}`} disabled={!canRead} onClick={() => inspect(receipt, origin)}>Inspect proposal</button>
    <button aria-label={`Version history for proposal ${receipt.request.reference.proposalId}, version ${receipt.request.reference.version}`} disabled={!canRead} onClick={() => read({
            kind: "history", request: {
                projectId: receipt.request.reference.projectId, proposalId: receipt.request.reference.proposalId, before: null, limit: 16
            }
        }, origin)}>Version history</button>
    <button aria-label={`Recover saved receipt for proposal ${receipt.request.reference.proposalId}, version ${receipt.request.reference.version}`} disabled={owner.saveUnresolved || !!owner.read?.busy} onClick={() => owner.recoverHistorical(receipt, origin)}>Recover saved receipt</button>
    <Details value={receipt} title="Original request and saved evidence"/>
    </li>;
    return <section className="learning-proposals" aria-label="Learning proposals">
    <h2 ref={heading} tabIndex={-1}>Learning proposals</h2>
    <p>Save proposed memory and skills for later evaluation. Staging does not approve or activate them.</p>
    <LearningReviewQueue api={api} project={project}/>
    {api.transport !== "native" && <p>Authoring and saved proposals are available in the native desktop app.</p>}
    <div className="learning-actions">
    <button disabled={!project || !canRead} onClick={() => start()}>New learning proposal</button>
    <button disabled={!project || !canRead} onClick={() => project && read({
            kind: "list", request: {
                projectId: project.id, cursor: null, limit: 16
            }
        }, project)}>Load staged proposals</button>
    </div>
    {form && <fieldset disabled={!editable || !!owner.read?.busy || reading}>
        <legend>Proposal for {form.project.name}
        </legend>
        {!sameProject(form.project) && <p>This draft belongs to the original project. Return there to continue, or explicitly start a new proposal.</p>}
      <label>Proposal type<select value={form.kind} onChange={e => update({ kind: e.target.value as Kind })}>
        <option value="memoryAdd">Memory addition</option>
        <option value="skillCreate">Complete skill creation</option>
        <option value="skillPatch">Complete skill patch</option>
        </select>
        </label>
      <label>Title<input value={form.title} onChange={e => update({ title: e.target.value })}/>
        </label>
        <label>Rationale<textarea value={form.rationale} onChange={e => update({ rationale: e.target.value })}/>
        </label>
      <label>Declared confidence (0–10000 basis points)<input type="number" min="0" max="10000" value={form.confidence} onChange={e => update({ confidence: e.target.value })}/>
        </label>
        <label>Declared risk<select value={form.risk} onChange={e => update({ risk: e.target.value as LearningRisk })}>
        <option value="low">Low</option>
        <option value="medium">Medium</option>
        <option value="high">High</option>
        </select>
        </label>
        <p>Confidence and risk are your declarations; no evaluation has run for this proposal.</p>
      {form.kind === "memoryAdd" ? <label>Proposed memory<textarea value={form.text} onChange={e => update({ text: e.target.value })}/>
            </label> : <>
            <label>Complete proposed skill bundle<input type="file" accept="application/json,.json" onChange={e => {
                    const f = e.target.files?.[0];
                    e.target.value = "";
                    if (f)
                        void selectFile(f);
                }}/>
            </label>
            <p>Choose a portable bundle of at most 24 MiB, including every proposed file.</p>
                {file && file.formId === form.formId && sameProject(file.project) && <p>
                {file.name}
                <button disabled={!canRead} onClick={() => owner.newRead({
                        kind: "bundle", scope: { expectedProjectId: file.project.id, expectedProjectRevision: file.project.revision }, inputHash: file.inputHash, content: file.content, choice: { formId: file.formId, choiceId: file.choiceId }
                    }, file.project)}>Preview proposed bundle</button>
                </p>}
            {owner.bundle && file && owner.bundle.choice?.formId === form.formId && owner.bundle.choice?.choiceId === file.choiceId && owner.bundle.view.inputHash === file.inputHash && sameProject(owner.bundle.project) && <p>Proposed bundle: {owner.bundle.view.reference.namespace}/{owner.bundle.view.reference.name} · {owner.bundle.view.reference.version} · {owner.bundle.view.files.length} files. It has not been imported.</p>}
      {form.kind === "skillPatch" && <p>Patch baseline: {form.baseline ? `${form.baseline.namespace}/${form.baseline.name} · ${form.baseline.version}` : "Choose an exact saved version below."}
                </p>}
      <label>Applicability<textarea value={form.applicability} onChange={e => update({ applicability: e.target.value })}/>
            </label>
                {procedureKeys.map(k => <label key={k}>
                {fieldNames[k]} (one item per line)<textarea value={form.procedure[k]} onChange={e => update({ procedure: { ...form.procedure, [k]: e.target.value } })}/>
                </label>)}
            </>}
      <h3>Original evidence</h3>
        <p>Choose 1–16 exact references. Imported history is User-provided historical text, not a verified model or check result.</p>
        <button disabled={!canRead} onClick={() => loadSources("sourcesHistory")}>Load history evidence</button>
        <button disabled={!canRead} onClick={() => loadSources("sourcesSkills")}>Load skill evidence</button>
        {editable && <details key={form.formId}><summary>Choose recorded project evidence</summary>
          <p>Open an original record before selecting it. Preparation rechecks its source and access; unavailable or oversized observations cannot be included.</p>
          <ChatArchive api={api} snapshot={{ revision: projectRevision, project: { id: form.project.id } }} onSelect={value => addEvidence({ kind: "nativeObservation", pin: { kind: "ordinaryChat", conversationId: value.event.identity.conversationId, commandId: value.event.commandId, eventId: value.event.eventId } })} />
          <FileEvidence api={api} snapshot={{ revision: projectRevision, project: { id: form.project.id } }} onSelect={value => addEvidence({ kind: "nativeObservation", pin: { kind: "file", reference: value.observation.reference } })} />
          <NativeCheckEvidence api={api} snapshot={{ revision: projectRevision, project: { id: form.project.id } }} onSelect={value => addEvidence({ kind: "nativeObservation", pin: { kind: "check", reference: value.reference } })} />
          <CheckpointSearch api={api} snapshot={{ revision: projectRevision, project: { id: form.project.id } }} onSelect={reference => addEvidence({ kind: "nativeObservation", pin: { kind: "checkpoint", reference } })} />
          <NativeProcessEvidence api={api} snapshot={{ revision: projectRevision, project: { id: form.project.id } }} onSelect={value => addEvidence({ kind: "nativeObservation", pin: { kind: "process", reference: value.reference } })} />
        </details>}

        <ul>
            {form.evidence.map((e, i) => <li key={i}>
            {labelEvidence(e)}
            <button onClick={() => update({ evidence: form.evidence.filter((_, n) => n !== i) })}>Remove evidence {i + 1}
            </button>
            <Details value={e} title="Exact source reference"/>
            </li>)}
        </ul>
        <button disabled={!canRead || form.evidence.length === 0} onClick={prepare}>Prepare proposal</button>
        </fieldset>}
    {reading && <p role="status">Reading the selected bundle…</p>}
        {error && <p role="alert">
        {error}
        </p>}
    {r && <section aria-label="Learning read">
        <h3>Read for {r.project.name}
        </h3>
        {!sameProject(r.project) && <p>Showing historical data for the original project.</p>}
        {r.busy && <p role="status">Waiting for this request. Closing the panel does not cancel it.</p>}
            {r.error && <p role="alert">
            {r.error}
            </p>}
        {r.view?.phase === "failed" && <p role="alert">The read finished without verifiable data. Start a new read explicitly to try again.</p>}
        {r.view?.phase === "retired" && <p>The previous read finished, but its cached details expired.</p>}
        <button disabled={!r.busy || r.recovery.busy} onClick={() => owner.recoverRead()}>Recover this read</button>
        {!r.started && <button onClick={e => discardRead(e.currentTarget)}>Discard unstarted read</button>}
      {result?.kind === "sourcesHistory" && <>
            <ul>
                {result.value.items.map(c => <li key={c.conversationId}>
                {c.fileName} · {c.sectionCount} sections<button disabled={!canRead || !sameProject(r.project)} onClick={() => read({
                        kind: "sourceSections", request: {
                            expectedProjectId: r.project.id, expectedProjectRevision: r.project.revision, conversationId: c.conversationId, rawHash: c.rawHash, after: 0, limit: 16
                        }
                    }, r.project)}>Read evidence sections</button>
                </li>)}
            </ul>
                {result.value.nextAfter !== null && <button disabled={!canRead || !sameProject(r.project)} onClick={() => read({
                        kind: "sourcesHistory", request: {
                            expectedProjectId: r.project.id, expectedProjectRevision: r.project.revision, expectedHistoryRevision: result.value.historyRevision, after: result.value.nextAfter!, limit: 16
                        }
                    }, r.project)}>Next history documents</button>}
            </>}
      {result?.kind === "sourceSections" && <>
            <h4>
            {result.value.conversation.fileName}
            </h4>
                {result.value.sections.map(section => <article key={section.pin.sectionIndex}>
                <pre>
                {section.text}
                </pre>
                <button disabled={!editable || !sameProject(r.project) || form?.evidence.some(e => e.kind === "importedHistorySection" && sameLearning(e.pin, section.pin))} onClick={() => addEvidence({ kind: "importedHistorySection", pin: section.pin })}>Use history section {section.pin.sectionIndex + 1}
                </button>
                </article>)}
                {result.value.nextAfter !== null && <button disabled={!canRead || !sameProject(r.project)} onClick={() => read({
                        kind: "sourceSections", request: {
                            expectedProjectId: r.project.id, expectedProjectRevision: r.project.revision, conversationId: result.value.conversation.conversationId, rawHash: result.value.conversation.rawHash, after: result.value.nextAfter!, limit: 16
                        }
                    }, r.project)}>Next evidence sections</button>}
            </>}
      {result?.kind === "sourcesSkills" && <>
            <ul>
                {result.value.items.map(item => <li key={item.reference.bundleHash}>
                {item.reference.namespace}/{item.reference.name} · {item.reference.version}
                <button disabled={!editable || !sameProject(r.project) || form?.evidence.some(e => e.kind === "skillVersion" && sameLearning(e.reference, item.reference))} onClick={() => addEvidence({ kind: "skillVersion", reference: item.reference })}>Use skill evidence</button>
                {form?.kind === "skillPatch" && <button disabled={!editable || !sameProject(r.project)} onClick={() => update({ baseline: item.reference })}>Use as patch baseline</button>}
                <Details value={item.reference} title="Exact saved skill version"/>
                </li>)}
            </ul>
                {result.value.nextAfter !== null && <button disabled={!canRead || !sameProject(r.project)} onClick={() => read({
                        kind: "sourcesSkills", request: {
                            scope: { expectedProjectId: r.project.id, expectedProjectRevision: r.project.revision }, expectedRegistryRevision: result.value.registryRevision, after: result.value.nextAfter!, limit: 16
                        }
                    }, r.project)}>Next saved skills</button>}
            </>}
      {result?.kind === "list" && <>
            <ul>
            {result.value.items.map((item, i) => item.receipt ? receiptRow(item.receipt, r.project) : <li key={i}>A saved proposal could not be verified: {item.issue}.</li>)}
            </ul>
            {result.value.items.length === 0 && <p>No staged proposals were found in this page.</p>}
                {result.value.nextCursor !== null && <button disabled={!canRead} onClick={() => read({
                        kind: "list", request: {
                            projectId: r.project.id, cursor: result.value.nextCursor, limit: 16
                        }
                    }, r.project)}>Next proposal page</button>}
            </>}
      {result?.kind === "history" && <>
            <ul>
            {result.value.items.map(receipt => receiptRow(receipt, r.project))}
            </ul>
                {result.value.nextBefore !== null && <button disabled={!canRead} onClick={() => read({
                        kind: "history", request: {
                            projectId: r.project.id, proposalId: result.value.proposalId, before: result.value.nextBefore, limit: 16
                        }
                    }, r.project)}>Older proposal versions</button>}
            </>}
      {result?.kind === "inspect" && <>
            <Inspection view={result.value}/>
            {api.transport === "native" && projectId && result.value.candidate && result.value.receipt.request.reference.projectId === projectId && <LearningEvaluation projectId={projectId} candidate={result.value.receipt.request.reference} beforePrepare={() => memoryOwner(api).warm({ id: projectId, revision: projectRevision, name: projectName }, result.value.receipt.request.reference)}/>}
            {project && result.value.candidate?.content.kind === "memoryAdd" && result.value.receipt.request.reference.projectId === project.id && <LearningMemoryControls api={api} project={project} candidate={result.value.receipt.request.reference}/>}
            <button disabled={!project || !canRead || !result.value.candidate || result.value.receipt.request.reference.projectId !== projectId} onClick={() => start(result.value)}>Draft a new version</button>
            </>}
      {result?.kind === "bundle" && <Details value={result.value} title="Complete proposed bundle file inventory"/>}
        <Details value={r.identity ?? { readId: r.readId }} title="Read identity"/>
    </section>}
    {p && <section aria-label="Prepared learning proposal">
        <h3>Prepared for {p.project.name}
        </h3>
        <Candidate view={p.view.candidate} staged={false}/>
        <p>Staging preserves this exact proposal for later evaluation. It does not approve or activate it.</p>
        <button disabled={!project || !sameProject(p.project) || owner.saveUnresolved || !!r?.busy || api.transport !== "native"} onClick={() => project && owner.stage(project)}>Stage this proposal</button>
        <Details value={p.view.reference} title="Exact candidate identity"/>
        </section>}
    {s && <section aria-label="Learning save">
        <h3>Save for {s.project.name}
        </h3>
            {s.receipt ? <p role="status">Staged · Unevaluated · Version {s.receipt.request.reference.version}
            </p> : <p role="status">
            {s.view?.phase === "notEntered" ? "The save did not enter the core." : "Save result unknown until its original request is recovered."}
            </p>}
        {s.receiptOnly && <p>The saved proposal was recovered. This reply did not include current worker status.</p>}
        {!s.receiptOnly && s.view?.inFlight && <p>The original save is still running. Navigation does not cancel it.</p>}
            {s.error && <p role="alert">
            {s.error}
            </p>}
        <button disabled={s.status.busy} onClick={() => owner.recoverStage(false)}>Recover save status</button>
        <button disabled={s.lookup.busy} onClick={() => owner.recoverStage(true)}>Check saved receipt</button>
        <button disabled={!!s.receipt || !project || !sameProject(s.project) || s.originalAwaiting || !s.view?.retryAvailable || s.view.revision < s.minimumRevision || p?.view.previewId !== s.request.previewId || !!r?.busy} onClick={() => project && owner.retryStage(project)}>Retry this same save</button>
        <button disabled={owner.saveUnresolved && !(s.preview === null && s.receipt && !s.status.busy && !s.lookup.busy)} onClick={e => finishRecovery(e.currentTarget)}>Finish recovery</button>
        <Details value={{
                request: s.request, operation: s.view, operationIsHistorical: s.receiptOnly, receipt: s.receipt
            }} title="Original save request and receipt"/>
        </section>}
  </section>;
}
function Details({ value, title }: {
    value: unknown;
    title: string;
}) {
    return <details>
    <summary>
    {title}
    </summary>
    <pre>
    {JSON.stringify(value, null, 2)}
    </pre>
    </details>;
}
function Candidate({ view: c, staged = true }: {
    view: LearningCandidate;
    staged?: boolean;
}) {
    return <>
    <h4>
    {c.title}
    </h4>
    <p>
    {c.content.kind === "memoryAdd" ? "Memory proposal" : c.content.kind === "skillCreate" ? "Skill creation proposal" : "Skill patch proposal"} · {staged ? "Staged" : "Prepared"} · Unevaluated</p>
    <p>
    {c.rationale}
    </p>
    <p>User-declared confidence: {c.confidenceBasisPoints / 100}% · Risk: {c.risk}
    </p>
        {c.content.kind === "memoryAdd" ? <pre>
        {c.content.text}
        </pre> : <>
        <p>
        {c.content.reference.namespace}/{c.content.reference.name} · {c.content.reference.version}
        </p>
        <Details value={c.content.procedure} title="Proposed procedure"/>
        </>}
    <p>Authored through the User submission boundary.</p>
    <Details value={{
            evidence: c.evidence, baseline: c.baseline, author: c.author, proposedBundle: c.proposedBundle
        }} title="Original evidence and authorship"/>
    </>;
}
function Inspection({ view: v }: {
    view: LearningInspection;
}) {
    return <>
    <h3>Saved proposal inspection</h3>
    <p>Candidate bytes: {v.candidateBytes}. Proposed bundle: {v.proposedBundleBytes ?? "not applicable"}.</p>
    {v.candidate ? <Candidate view={v.candidate}/> : <p>The candidate bytes are unavailable. The saved receipt remains visible.</p>}
    <ul>
        {v.evidence.map((e, i) => <li key={i}>
        {labelEvidence(learningEvidencePin(e.evidence))}: {e.availability}
        </li>)}
    </ul>
        {v.baseline && <p>Patch baseline: {v.baseline.availability}
        </p>}
    <p>These are historical data observations; they grant no evaluation, approval or activation.</p>
    <Details value={v.receipt} title="Saved receipt"/>
    </>;
}
