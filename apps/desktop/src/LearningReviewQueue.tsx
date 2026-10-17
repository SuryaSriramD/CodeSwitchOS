import { ReviewEnqueueMetadata } from "./ReviewEnqueueMetadata";
import { useSyncExternalStore } from "react";
import type { LearningApiOwner, LearningProject } from "./learning-owner";
import { reviewOwner } from "./learning-review-owner";
export function LearningReviewQueue({ api, project }: { api: LearningApiOwner; project: LearningProject | null }) {
  const owner = reviewOwner(api);
  useSyncExternalStore(owner.subscribe, owner.snapshot, owner.snapshot);
  const task = owner.task;
  const sameProject = (p: LearningProject) => p.id === project?.id && p.revision === project.revision;
  const page = owner.page && sameProject(owner.page.project) ? owner.page.value : null;
  const settings = page?.settings;
  return <section className="learning-review-queue" aria-label="Automatic learning reviews">
    <h3>Automatic learning reviews</h3>
    <p>Opt in to queue redacted evidence for review. Automatic inference is unavailable until the restricted reviewer is qualified. Evaluation and promotion remain explicit.</p>
    {!owner.available && <p>Review controls require the current native desktop app.</p>}
    <div className="learning-actions">
      <button disabled={!project || !owner.canStart} onClick={() => project && owner.history(project)}>Load review queue</button>
      <button disabled={!project || !owner.canStart || !settings} onClick={() => project && settings && owner.toggle(project, settings)}>{settings?.enabled ? "Disable automatic reviews" : "Enable automatic reviews"}</button>
    </div>
    {task && (!task.acknowledged || task.error || task.view?.result?.kind !== "history") && <div role="status">
      <p>Review request for {task.project.name}: {task.request.operation.kind === "history" ? "read queue" : task.request.operation.kind === "settings" ? "change review preference" : "cancel queued review"}.</p>
      {!sameProject(task.project) && <p>This request belongs to the original project. Its result is retained there.</p>}
      {task.error && <p role="alert">{task.error}</p>}
      {task.view?.stopped && <p>Stop was requested. A change that already completed remains recorded.</p>}
      {task.view?.joined && task.view.result && <p>{task.view.result.kind === "settings" ? `Review preference recorded: ${task.view.result.value.enabled ? "enabled" : "disabled"}.` : task.view.result.kind === "cancel" ? "Queued review cancelled." : "Queue snapshot loaded."}</p>}
      {task.view?.recoveryRequired && <p>The native owner remains unresolved. No replacement review is started.</p>}
      {!task.acknowledged && <div className="learning-actions">
        {!task.view?.joined && <button disabled={task.stopping} onClick={() => owner.stop()}>Stop review request</button>}
        {task.error && !task.observing && <>
          <button disabled={task.polling} onClick={() => owner.inspect()}>Inspect original request</button>
          <button disabled={task.submitting || task.polling || !!task.view?.joined} onClick={() => owner.recoverOriginal()}>Recover same request</button>
          {task.view?.joined && !task.view.recoveryRequired && <button disabled={task.acknowledging} onClick={() => owner.close()}>Acknowledge retained result</button>}
        </>}
      </div>}
    </div>}
    {page && <>
      <p>{settings ? `Automatic reviews are ${settings.enabled ? "enabled for future qualifying evidence" : "disabled"}.` : "Review settings are unavailable; learning remains disabled."} No review inference is active.</p>
      {page.quotaRemaining !== null && <p>{page.quotaRemaining} of 3 review slots available in the rolling 24-hour window. Queued evidence does not reserve a slot.</p>}
      {page.omissions.length > 0 && <details><summary>Queue limitations and omissions</summary><ul>{page.omissions.map((text, i) => <li key={i}>{text}</li>)}</ul></details>}
      {page.jobs.length === 0 ? <p>No reviews in this queue page.</p> : <ol aria-label="Review jobs">{page.jobs.map(job => <li key={job.original}>
        <p>Review {job.sequence + 1} · {job.phase} · {job.attempts} attempts</p>
        <details><summary>Preview redacted review evidence</summary><pre>{job.evidence.redactedContext}</pre><p>Source: {job.evidence.pin.kind}. This preview preserves the recorded source’s limitations.</p>{job.evidence.omissions.length > 0 && <ul>{job.evidence.omissions.map((text, i) => <li key={i}>{text}</li>)}</ul>}</details>
        <button disabled={!project || !owner.canStart || job.phase !== "queued" || job.attempts !== 0} onClick={() => project && owner.cancel(project, job)}>Cancel queued review {job.sequence + 1}</button>
      </li>)}</ol>}
      <button disabled={!project || !owner.canStart || !page.hasMore} onClick={() => project && owner.history(project, page.after, page.upperBound)}>Next review page</button>
    </>}
    <ReviewEnqueueMetadata api={api} project={project}/>
  </section>;
}
