import { useEffect, useState } from "react";
import type { CoordinatorApi, TeamInboxIngestionStatus } from "@codeswitchos/shared";

const phases: Record<TeamInboxIngestionStatus["phase"], string> = {
  idle: "Background context sync is starting.",
  running: "Checking recorded agent activity.",
  partial: "Context sync is checking more teams and updates.",
  waiting: "Watching for new recorded activity.",
  retrying: "Background context sync will retry. Saved checkpoints are preserved.",
  stopped: "Background context sync stopped. Reopen the app to start it again.",
};
const count = (n: number) => Number.isSafeInteger(n) && n >= 0;

const uuid = (v: unknown) => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
const hash = (v: unknown) => typeof v === "string" && /^[0-9a-f]{64}$/.test(v);
function validTrigger(scan: NonNullable<TeamInboxIngestionStatus["lastBatch"]>["triggerScans"][number]) {
  const r = scan.recipient, p = scan.progress;
  return uuid(scan.teamId) && count(scan.teamRevision) && scan.teamRevision > 0
    && r.teamId === scan.teamId && [r.projectId, r.conversationId, r.agentId].every(uuid)
    && r.role === "supervisor" && r.assignmentId === null && r.parentAgentId === null && r.parentGeneration === null
    && count(r.generation) && r.generation > 0 && count(r.approvedPlanRevision) && r.approvedPlanRevision > 0 && hash(r.approvedPlanHash)
    && [p.revision, p.scannedThrough, p.observedQueueBound, p.triggerCount].every(count)
    && p.triggerCount <= p.revision && p.triggerCount <= p.scannedThrough && p.scannedThrough <= p.observedQueueBound
    // Backfill commits advance the revision without moving the public cursor.
    && typeof p.hasMore === "boolean" && (p.hasMore || p.scannedThrough === p.observedQueueBound)
    && (scan.createdTriggerId === null || (hash(scan.createdTriggerId) && p.triggerCount > 0))
    && scan.executionAvailable === false;
}

function validCheckDiscovery(d: NonNullable<TeamInboxIngestionStatus["lastBatch"]>["checkDiscovery"]) {
  if (d === undefined) return true; // Historical wire: unknown coverage, not idle.
  if (!d || !count(d.pass) || d.pass === 0 || !count(d.scannedKeys) || d.scannedKeys > 1
    || typeof d.completedPass !== "boolean" || typeof d.hasMore !== "boolean" || d.completedPass === d.hasMore
    || ![null, "pendingObservation", "routed", "alreadyRouted", "historicalPlan"].includes(d.disposition)
    || ![null, "discoveryUnavailable", "invalidBatchKey", "observationUnavailable"].includes(d.issue)) return false;
  if (d.issue === "discoveryUnavailable") return d.scannedKeys === 0 && d.hasMore && d.disposition === null;
  if (d.scannedKeys === 0) return d.completedPass && d.issue === null && d.disposition === null;
  return d.issue === null ? d.disposition !== null : d.disposition === null;
}
const checkDispositions = {
  pendingObservation: "The sampled batch has no command outcome yet; it will be revisited.",
  routed: "An authenticated command observation was routed for supervisor review.",
  alreadyRouted: "The sampled command observation was already routed; no duplicate was added.",
  historicalPlan: "The sampled outcome belongs to an earlier plan; it was not routed to the current supervisor.",
} as const;
function valid(status: TeamInboxIngestionStatus) {
  try {
    if (!Object.hasOwn(phases, status.phase)
      || ![null, "storageUnavailable", "ownerFenced", "ownerFailed"].includes(status.error)) return false;
    const batch = status.lastBatch, coverage = status.coverage;
    if (batch !== null && (!batch.coreInstance || !count(batch.coreGeneration) || batch.coreGeneration === 0
      || ![batch.pass, batch.scannedKeys, batch.eligibleTeams].every(count)
      || batch.scannedKeys > 4 || batch.eligibleTeams > batch.scannedKeys
      || !Array.isArray(batch.checkpoints) || batch.checkpoints.length > batch.eligibleTeams
      || !Array.isArray(batch.triggerScans) || batch.triggerScans.length > batch.checkpoints.length
      || batch.triggerScans.some(scan => !validTrigger(scan) || !batch.checkpoints.some(c => c.teamId === scan.teamId && c.projectId === scan.recipient.projectId))
      || new Set(batch.triggerScans.map(scan => scan.teamId)).size !== batch.triggerScans.length
      || !Array.isArray(batch.issues) || batch.issues.length > batch.scannedKeys
      || batch.issues.some(issue => !["invalidTeamKey", "teamUnavailable", "ingestionUnavailable", "triggerScanUnavailable"].includes(issue.code))
      || typeof batch.discoveryHasMore !== "boolean" || typeof batch.completedPass !== "boolean"
      || !validCheckDiscovery(batch.checkDiscovery)
      || batch.executionAvailable !== false)) return false;
    return coverage === null || ([coverage.pass, coverage.scannedKeys, coverage.eligibleTeams, coverage.teamsWithBacklog, coverage.triggerTeamsChecked, coverage.teamsWithTriggerBacklog, coverage.recordedTriggers, coverage.failedTeams].every(count)
      && coverage.eligibleTeams <= coverage.scannedKeys && coverage.teamsWithBacklog <= coverage.eligibleTeams
      && coverage.triggerTeamsChecked <= coverage.eligibleTeams && coverage.teamsWithTriggerBacklog <= coverage.triggerTeamsChecked
      && (coverage.triggerTeamsChecked > 0 || coverage.recordedTriggers === 0)
      && batch !== null && coverage.triggerTeamsChecked >= batch.triggerScans.length
      && coverage.teamsWithTriggerBacklog >= batch.triggerScans.filter(scan => scan.progress.hasMore).length
      && coverage.recordedTriggers >= batch.triggerScans.reduce((sum, scan) => sum + scan.progress.triggerCount, 0)
      && coverage.failedTeams <= coverage.scannedKeys && typeof coverage.complete === "boolean"
      && batch !== null && coverage.pass === batch.pass);
  } catch { return false; }
}

/** Reads the native owner's status. It never starts a scan, advances an inbox, or dispatches a turn. */
export function InboxSyncStatus({ api }: { api: CoordinatorApi }) {
  const [saved, setSaved] = useState<{ api: CoordinatorApi; status: TeamInboxIngestionStatus | null } | null>(null);
  useEffect(() => {
    if (api.transport !== "native") return;
    let active = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const read = async () => {
      try {
        const status = await api.getTeamInboxIngestionStatus();
        if (active) setSaved({ api, status: valid(status) ? status : null });
      } catch { if (active) setSaved({ api, status: null }); }
      finally { if (active) timer = setTimeout(() => void read(), 2_000); }
    };
    void read();
    return () => { active = false; clearTimeout(timer); };
  }, [api]);
  if (api.transport !== "native") return null;
  const current = saved?.api === api ? saved : null;
  const status = current?.status;
  return <section className="fine-print" aria-label="Background context sync">
    <p>{!current ? "Reading background context sync status…" : !status
      ? "Background context sync status is unavailable. Refresh shared evidence to inspect recorded progress."
      : phases[status.phase]}</p>
    {status?.coverage && <p>
      Latest scan: {status.coverage.eligibleTeams} approved {status.coverage.eligibleTeams === 1 ? "team" : "teams"} checked · {status.coverage.teamsWithBacklog} with pending updates · {status.coverage.failedTeams} {status.coverage.failedTeams === 1 ? "check needs" : "checks need"} attention.
      {status.coverage.complete ? " This scan finished; new activity may have arrived since each check." : " More teams may await this scan."}
    </p>}
    {status?.coverage && <p>
      Supervisor review scan: {status.coverage.recordedTriggers} historical triggers recorded across {status.coverage.triggerTeamsChecked} checked {status.coverage.triggerTeamsChecked === 1 ? "team" : "teams"} · {status.coverage.teamsWithTriggerBacklog} {status.coverage.teamsWithTriggerBacklog === 1 ? "team" : "teams"} with evidence still to scan for triggers.
      {" These counts do not show unresolved reviews or whether a supervisor has received them. Background sync does not start a supervisor turn."}
    </p>}
    {status?.lastBatch && <p>
      {status.lastBatch.checkDiscovery ? <>
        Check-command discovery: pass {status.lastBatch.checkDiscovery.pass} · {status.lastBatch.checkDiscovery.scannedKeys} batch key inspected.
        {status.lastBatch.checkDiscovery.issue ? " A check record could not be inspected; this lane will retry on a later pass." : status.lastBatch.checkDiscovery.disposition ? ` ${checkDispositions[status.lastBatch.checkDiscovery.disposition]}` : " No batch key in this bounded pass."}
        {status.lastBatch.checkDiscovery.hasMore ? " More keys await this pass." : " This key pass finished; pending outcomes and new batches require another pass."}
        {" Command observations do not prove complete required checks or candidate validation."}
      </> : "Check-command discovery coverage is unavailable in this historical status."}
    </p>}
    <p>{status?.phase !== "stopped" && "Sync runs while the app is open. "}Refresh the inbox to view its latest recorded evidence.</p>
  </section>;
}
