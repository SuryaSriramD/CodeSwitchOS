import { useEffect, useMemo, useRef, useState } from "react";
import { Activity, ArrowUpRight, CalendarDays, ChartNoAxesCombined, CircleHelp, Layers, MessageSquare, RefreshCw } from "lucide-react";
import type { AppSnapshot, ConversationCatalogView, CoordinatorApi } from "@codeswitchos/shared";
import { validateConversationCatalog } from "./project-conversations-validation";
import { summarizeUsageActivity, type UsageRange } from "./usage-records";
import "./UsageOverview.css";

type UsageApi = Pick<CoordinatorApi, "transport" | "getConversationCatalog">;
export type UsageOverviewProps = { api: UsageApi; snapshot: AppSnapshot; now?: number };
const formatCount = (value: number) => value.toLocaleString();
const dateLabel = (date: string) => new Date(`${date}T00:00:00Z`).toLocaleDateString(undefined, { month: "short", day: "numeric", timeZone: "UTC" });

/** Local read-only reporting. No provider calls, execution actions, or allowance estimates. */
export function UsageOverview({ api, snapshot, now = Date.now() }: UsageOverviewProps) {
  const [tab, setTab] = useState<"overview" | "models">("overview");
  const [range, setRange] = useState<UsageRange>("all");
  const scope = useMemo(() => ({ api, projectId: snapshot.project?.id ?? null, revision: snapshot.revision, active: true }),
    [api, snapshot.project?.id, snapshot.revision]);
  const current = useRef(scope); current.current = scope;
  const sequence = useRef(0);
  const pending = useRef<{ scope: typeof scope; sequence: number } | null>(null);
  const [read, setRead] = useState<{ scope: typeof scope; status: "loading" | "ready" | "error"; catalog: ConversationCatalogView | null } | null>(null);
  const native = api.transport === "native";
  const available = native && Boolean(snapshot.project);
  const reading = read?.scope === scope ? read : null;
  const catalog = reading?.status === "ready" ? reading.catalog : null;
  const activity = useMemo(() => summarizeUsageActivity(available ? snapshot.events : [], range, now), [available, snapshot.events, range, now]);
  const live = (owner: typeof scope, ticket: number) => owner.active && current.current === owner && ticket === sequence.current;

  async function refreshConversations() {
    if (api.transport !== "native" || !scope.projectId || pending.current?.scope === scope) return;
    const owner = scope, ticket = ++sequence.current;
    const request = { expectedProjectId: scope.projectId, expectedProjectRevision: scope.revision };
    pending.current = { scope: owner, sequence: ticket };
    setRead({ scope: owner, status: "loading", catalog: null });
    try {
      const value = validateConversationCatalog(await api.getConversationCatalog(request), request);
      if (live(owner, ticket)) setRead({ scope: owner, status: "ready", catalog: value });
    } catch {
      if (live(owner, ticket)) setRead({ scope: owner, status: "error", catalog: null });
    } finally {
      if (pending.current?.scope === owner && pending.current.sequence === ticket) pending.current = null;
    }
  }
  useEffect(() => {
    scope.active = true;
    void refreshConversations();
    return () => { scope.active = false; };
  }, [scope]);

  const rangeLabel = range === "all" ? "All loaded history" : range === "30d" ? "Last 30 days" : "Last 7 days";
  return <section className="usage-overview" aria-label="Project usage">
    <header className="usage-heading"><div><span className="usage-eyebrow">INSIGHTS</span><h1>Usage</h1>
      <p>{snapshot.project ? <><strong>{snapshot.project.name}</strong><span> · </span>Local records for this project</> : "Understand your project's activity and recorded usage."}</p></div>
      <span className="usage-source-badge"><span />{native ? "Local records" : "Browser preview"}</span>
    </header>
    <div className="usage-toolbar">
      <div className="usage-tabs" role="tablist" aria-label="Usage view" onKeyDown={event => {
        if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
        event.preventDefault();
        const next = event.key === "Home" ? "overview" : event.key === "End" ? "models" : tab === "overview" ? "models" : "overview";
        setTab(next);
        event.currentTarget.querySelector<HTMLButtonElement>(`[data-tab="${next}"]`)?.focus();
      }}>
        <button type="button" id="usage-overview-tab" data-tab="overview" tabIndex={tab === "overview" ? 0 : -1} role="tab" aria-selected={tab === "overview"} aria-controls="usage-overview-panel" onClick={() => setTab("overview")}><ChartNoAxesCombined size={15} aria-hidden="true" />Overview</button>
        <button type="button" id="usage-models-tab" data-tab="models" tabIndex={tab === "models" ? 0 : -1} role="tab" aria-selected={tab === "models"} aria-controls="usage-models-panel" onClick={() => setTab("models")}><Layers size={15} aria-hidden="true" />Models</button>
      </div>
      <div className="usage-period" role="group" aria-label="Activity period">
        {(["all", "30d", "7d"] as const).map(value => <button type="button" key={value} aria-pressed={range === value}
          disabled={!available || tab !== "overview"} onClick={() => setRange(value)}>{value === "all" ? "All" : value === "30d" ? "30d" : "7d"}</button>)}
      </div>
    </div>
    {!native && <p className="usage-status-note" role="status">Browser preview has no provider usage records. Simulation activity is excluded.</p>}
    {native && !snapshot.project && <p className="usage-status-note" role="status">Open a project to see its saved conversations and recorded activity.</p>}
    {tab === "overview" ? <div id="usage-overview-panel" role="tabpanel" aria-labelledby="usage-overview-tab">
      <div className="usage-metrics">
        <article className="usage-metric" aria-label="Total tokens"><div className="usage-metric-title"><span>Total tokens</span><ChartNoAxesCombined size={15} aria-hidden="true" /></div><strong className="usage-value" aria-label="Unavailable">—</strong><p>No token total available</p></article>
        <article className="usage-metric" aria-label="Provider sessions"><div className="usage-metric-title"><span>Provider sessions</span><Layers size={15} aria-hidden="true" /></div><strong className="usage-value" aria-label="Unavailable">—</strong><p>Session totals are unavailable</p></article>
        <article className="usage-metric" aria-label="Saved conversations"><div className="usage-metric-title"><span>Conversations</span><MessageSquare size={15} aria-hidden="true" /></div>
          <strong className="usage-value" aria-label={catalog ? `${catalog.conversations.length} saved conversations` : "Unavailable"}>{catalog ? formatCount(catalog.conversations.length) : "—"}</strong>
          <p>{reading?.status === "loading" ? "Reading saved conversations…" : reading?.status === "error" ? "Could not read saved conversations" : available ? "All saved conversations" : "Requires a local project"}</p>
        </article>
        <article className="usage-metric" aria-label="Active days"><div className="usage-metric-title"><span>Active days</span><CalendarDays size={15} aria-hidden="true" /></div>
          <strong className="usage-value" aria-label={available ? `${activity.activeDays} days with recorded activity` : "Unavailable"}>{available ? formatCount(activity.activeDays) : "—"}</strong><p>{available ? `${rangeLabel} · UTC` : "Requires a local project"}</p>
        </article>
      </div>
      <div className="usage-coverage"><CircleHelp size={14} aria-hidden="true" /><p>Token and session totals are unavailable in the current usage data. Saved conversations are not provider sessions. Subscription allowance is not measured here.</p></div>
      <section className="usage-activity-card" aria-label="Recorded project activity">
        <header><div><h3>Project activity</h3><p>{available ? <><strong>{formatCount(activity.total)}</strong> recorded {activity.total === 1 ? "event" : "events"} · {rangeLabel.toLowerCase()}</> : "Activity appears when local project records are available."}</p></div><Activity size={18} aria-hidden="true" /></header>
        {available ? <>
          <div className="usage-calendar-labels"><span>{dateLabel(activity.chartStart)}</span><span>{dateLabel(activity.chartEnd)}</span></div>
          <div className="usage-calendar-layout"><div className="usage-weekdays" aria-hidden="true"><span>Sun</span><span /><span>Tue</span><span /><span>Thu</span><span /><span>Sat</span></div>
            <div className="usage-calendar" role="img" aria-label={`Recorded activity from ${activity.chartStart} to ${activity.chartEnd}; counts reflect loaded evidence only.`}>
              {activity.cells.map(day => <span key={day.date} className={`usage-day ${!day.inRange ? "outside" : day.count === 0 ? "level-0" : day.count < 3 ? "level-1" : day.count < 8 ? "level-2" : day.count < 16 ? "level-3" : "level-4"}`}
                title={day.inRange ? `${day.date}: ${day.count} recorded ${day.count === 1 ? "event" : "events"}` : undefined} />)}
            </div>
          </div>
          <div className="usage-calendar-footer"><span>{range === "all" ? "Calendar shows the last 52 weeks" : `${rangeLabel} shown`} · UTC</span><div className="usage-legend" aria-hidden="true"><span>Less</span>{[0, 1, 2, 3, 4].map(level => <i key={level} className={`usage-day level-${level}`} />)}<span>More</span></div></div>
          {activity.total === 0 && <p className="usage-no-activity">No non-simulation events in the loaded records for this period.</p>}
          {activity.days.length > 0 && <details className="usage-daily-totals"><summary>View recorded daily totals</summary><ul>{activity.days.map(([date, count]) => <li key={date}><time dateTime={date}>{date}</time><span>{formatCount(count)} {count === 1 ? "event" : "events"}</span></li>)}</ul></details>}
        </> : <div className="usage-activity-empty"><Activity size={24} aria-hidden="true" /><p>No local activity data</p><span>Open a project in the desktop app to view recorded activity.</span></div>}
      </section>
      <footer className="usage-record-footer"><p>Activity uses the loaded project evidence only; it may not cover every provider action. Date filters apply to activity. Conversation totals include all saved conversations.</p>
        <button type="button" onClick={() => void refreshConversations()} disabled={!available || reading?.status === "loading"}><RefreshCw size={13} aria-hidden="true" />Refresh conversations</button>
      </footer>
      {reading?.status === "error" && <p className="usage-read-error" role="alert">The conversation count could not be verified for this project. Refresh conversations to try again.</p>}
    </div> : <div id="usage-models-panel" role="tabpanel" aria-labelledby="usage-models-tab">
      <section className="usage-models-card"><header><div><h3>Model usage</h3><p>Recorded input, output, and cached tokens by model.</p></div><ArrowUpRight size={17} aria-hidden="true" /></header>
        <div className="usage-model-table"><table><thead><tr><th>Model</th><th>Input tokens</th><th>Output tokens</th><th>Total tokens</th></tr></thead><tbody><tr><td colSpan={4}><div className="usage-model-empty"><Layers size={26} aria-hidden="true" /><h4>Model usage is not available yet</h4><p>The current records do not expose model names or token consumption. No model totals can be calculated from this history.</p></div></td></tr></tbody></table></div>
      </section>
      <p className="usage-model-footnote">Provider names, conversation counts, and context sizes are not model usage measurements.</p>
    </div>}
  </section>;
}
