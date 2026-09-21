import { ProjectConversations } from "./ProjectConversations";
import { SupervisorDispatch } from "./SupervisorDispatch";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type FormEvent,
} from "react";
import {
  CheckCheck,
  FileCheck2,
  LockKeyhole,
  RefreshCw,
  TriangleAlert,
} from "lucide-react";
import type {
  ConversationCatalogView,
  CoordinatorApi,
  ProductionAssignment,
  ProductionSelection,
  ProductionPlanView,
  ProductionSelectionRequest,
  ProductionTeamPlan,
  Provider,
  UserAuthoredWorker,
} from "@codeswitchos/shared";
import { ProjectBaseline } from "./ProjectBaseline";
import { SupervisorInstructions } from "./SupervisorInstructions";
import { TeamInbox } from "./TeamInbox";

const providerName = (provider: Provider) =>
  provider === "claude" ? "Claude Code" : "Codex";
const message = (cause: unknown) =>
  cause instanceof Error
    ? cause.message
    : typeof cause === "string"
      ? cause
      : "Plan action failed. Refresh the saved plan before reviewing it again.";
const lines = (value: string) =>
  value
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);
const emptyWorker = (): UserAuthoredWorker => ({
  provider: "codex",
  title: "",
  scope: [],
  deliverables: [],
  acceptanceChecks: [],
  dependsOn: [],
});
const binding = (view: ProductionPlanView): ProductionSelectionRequest => ({
  expectedProjectId: view.selection!.projectId,
  expectedSelectionRevision: view.selection!.revision,
  expectedTeamId: view.selection!.teamId,
});

// The registry sorts assignments by UUID for hashing. Worker numbers and request
// dependency indexes instead belong to the persisted desktop slot identities.
function byWorkerSlot(
  assignments: ProductionAssignment[],
  slots: ProductionSelection["slots"],
) {
  const order = new Map(slots.map((slot, index) => [slot.assignmentId, index]));
  return [...assignments].sort(
    (a, b) =>
      (order.get(a.id) ?? slots.length) - (order.get(b.id) ?? slots.length),
  );
}

/** Saved plan controls and explicit, separately gated supervisor requests. */
export function ProductionPlan({
  api,
  projectId,
  projectRevision = 0,
  onOpenWorkspace,
  initialDraft,
}: {
  api: CoordinatorApi;
  projectId: string | null;
  projectRevision?: number;
  onOpenWorkspace: () => void;
  initialDraft?: { id: string; objective: string; supervisor: Provider };
}) {
  const [view, setView] = useState<ProductionPlanView | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const readEpoch = useRef(0);
  const planRef = useRef(view);
  planRef.current = view;
  const reconcileAfterAction = useRef(false);
  const selectionFloor = useRef<{ projectId: string; revision: number; conversationId: string | null } | null>(null);
  const conversationPendingRef = useRef(false);
  const [conversationPending, setConversationPending] = useState(false);
  const [conversationRefresh, setConversationRefresh] = useState(0);
  const projectRef = useRef(projectId);
  projectRef.current = projectId;
  const [failure, setFailure] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [retryAction, setRetryAction] = useState<
    (() => Promise<ProductionPlanView>) | null
  >(null);
  const [editing, setEditing] = useState(false);
  const [reviewed, setReviewed] = useState(false);
  const [objective, setObjective] = useState(initialDraft?.objective ?? "");
  const [supervisor, setSupervisor] = useState<Provider>(initialDraft?.supervisor ?? "claude");
  const [initialObjectiveUsed, setInitialObjectiveUsed] = useState(false);

  const accept = useCallback(
    (next: ProductionPlanView) => {
      if (projectRef.current !== projectId) return;
      if (next.projectId !== projectId)
        throw new Error(
          "The registered current project changed. Refresh the workspace before reviewing a plan.",
        );
      const floor = selectionFloor.current;
      if (floor?.projectId === projectId && ((next.selection?.revision ?? 0) < floor.revision
        || ((next.selection?.revision ?? 0) === floor.revision && (next.selection?.conversationId ?? null) !== floor.conversationId))) return;
      setView((previous) => {
        if (previous?.projectId === next.projectId) {
          const oldSelection = previous.selection?.revision ?? 0;
          const newSelection = next.selection?.revision ?? 0;
          if (oldSelection > newSelection) return previous;
          if (
            oldSelection === newSelection &&
            (previous.team?.revision ?? 0) > (next.team?.revision ?? 0)
          )
            return previous;
        }
        return next;
      });
    },
    [projectId],
  );

  const refresh = useCallback(async () => {
    if (api.transport !== "native") {
      setLoading(false);
      return;
    }
    const epoch = ++readEpoch.current;
    setLoading(true);
    setReviewed(false);
    try {
      const next = await api.getProductionPlan();
      if (readEpoch.current === epoch) accept(next);
    } catch (cause) {
      if (projectRef.current === projectId && readEpoch.current === epoch) setFailure(message(cause));
    } finally {
      if (projectRef.current === projectId && readEpoch.current === epoch) setLoading(false);
    }
  }, [api, accept, projectId, projectRevision]);

  useEffect(() => {
    readEpoch.current++;
    selectionFloor.current = null;
    setView(null);
    setFailure(null);
    setNotice(null);
    setEditing(false);
    setRetryAction(null);
    void refresh();
  }, [refresh]);
  useEffect(() => {
    setReviewed(false);
  }, [view?.team?.revision, view?.team?.draft?.contentHash]);

  const perform = async (
    action: () => Promise<ProductionPlanView>,
    success: string,
  ) => {
    if (busyRef.current || conversationPendingRef.current) return;
    busyRef.current = true;
    const epoch = ++readEpoch.current;
    setBusy(true);
    setFailure(null);
    setNotice(null);
    setReviewed(false);
    try {
      const next = await action();
      if (projectRef.current !== projectId || readEpoch.current !== epoch) return;
      accept(next);
      setEditing(false);
      setRetryAction(null);
      setNotice(success);
    } catch (cause) {
      if (projectRef.current !== projectId || readEpoch.current !== epoch) return;
      setFailure(message(cause));
      // Preserve the exact request and command identity for an uncertain response.
      setRetryAction(() => action);
      try {
        const recovered = await api.getProductionPlan();
        if (readEpoch.current === epoch) accept(recovered);
      } catch {
        /* Preserve the original failure. */
      }
    } finally {
      busyRef.current = false;
      setBusy(false);
      if (projectRef.current === projectId) {
        setConversationRefresh(value => value + 1);
        if (reconcileAfterAction.current) { reconcileAfterAction.current = false; void refresh(); }
      }
    }
  };

  const observeCatalog = useCallback((catalog: ConversationCatalogView) => {
    if (catalog.projectId !== projectRef.current) return;
    const previous = selectionFloor.current;
    const current = planRef.current;
    const observedRevision = previous?.projectId === catalog.projectId ? previous.revision : 0;
    const planRevision = current?.projectId === catalog.projectId ? current.selection?.revision ?? 0 : 0;
    // A delayed list must not erase an already newer plan or its unsaved editor.
    if (catalog.selectionRevision < Math.max(observedRevision, planRevision)) return;
    if (previous?.projectId === catalog.projectId && previous.revision === catalog.selectionRevision
      && previous.conversationId === catalog.selectedConversationId) return;
    selectionFloor.current = { projectId: catalog.projectId, revision: catalog.selectionRevision, conversationId: catalog.selectedConversationId };
    if (current?.projectId === catalog.projectId && (current.selection?.revision ?? 0) === catalog.selectionRevision
      && (current.selection?.conversationId ?? null) === catalog.selectedConversationId) return;
    if (busyRef.current) {
      // Preserve the original mutation response lane. Reconcile a changed binding
      // after that exact action finishes, rather than discarding its acknowledgment.
      reconcileAfterAction.current = true;
      return;
    }
    setView(null);
    setEditing(false);
    setReviewed(false);
    setRetryAction(null);
    void refresh();
  }, [refresh]);
  const observeConversationPending = useCallback((pending: boolean) => {
    if (conversationPendingRef.current === pending) return;
    conversationPendingRef.current = pending;
    setConversationPending(pending);
    readEpoch.current++;
    setView(null);
    setReviewed(false);
    setEditing(false);
    setRetryAction(null);
    if (!pending) void refresh();
  }, [refresh]);

  if (api.transport === "browser-preview")
    return (
      <div className="production-plan-content">
        <section className="card production-plan-unavailable">
          <LockKeyhole size={24} />
          <h2>Production plans require the desktop app</h2>
          <p>
            Browser preview supports the coordination demo. Open the native
            application to save and approve an encrypted production plan.
          </p>
          <p>
            No production team, approval or execution authority is created in
            browser preview.
          </p>
        </section>
        <ProjectConversations api={api} projectId={projectId} projectRevision={projectRevision} />
        <ProjectBaseline api={api} projectId={projectId} />
      </div>
    );

  const team = conversationPending ? undefined : view?.team;
  const draft = team?.draft;
  const slots = view?.selection?.slots ?? [];
  const assignments = draft ? byWorkerSlot(draft.assignments, slots) : [];
  const editableDraft = assignments.every(
    (assignment, index) =>
      assignment.id === slots[index]?.assignmentId &&
      assignment.workerId === slots[index]?.workerId,
  );
  const disabled = busy || loading || conversationPending;
  const canApprove =
    team?.status === "draft" && Boolean(draft) && !(editing && editableDraft);
  return (
    <div className="production-plan-content">
      <ProjectConversations api={api} projectId={projectId} projectRevision={projectRevision}
        initialDraft={view?.selection && !initialObjectiveUsed ? initialDraft : undefined}
        minimumSelectionRevision={view?.projectId === projectId ? view.selection?.revision ?? 0 : 0}
        disabled={busy} onCatalog={observeCatalog} onPendingChange={observeConversationPending} refreshSignal={conversationRefresh} />
      <div className="production-plan-intro">
        <p>
          <FileCheck2 size={18} /> Save your supervisor choice and authored
          assignments in the encrypted plan registry. Review the saved draft
          before approving it.
        </p>
        <button
          className="button secondary"
          disabled={disabled}
          onClick={() => {
            setFailure(null);
            setRetryAction(null);
            void refresh();
          }}
        >
          <RefreshCw size={14} />
          Refresh saved plan
        </button>
      </div>
      <section
        className="production-execution-status"
        aria-label="Production execution status"
      >
        <LockKeyhole size={18} />
        <div>
          <strong>Execution unavailable</strong>
          <p>
            {view?.executionDetail ??
              "Plan approval records your consent to assignment metadata. Provider and workspace execution gates remain separate."}
          </p>
        </div>
      </section>
      <SupervisorDispatch api={api} projectId={projectId} view={loading || conversationPending ? null : view} />
      <ProjectBaseline
        key={projectId ?? "no-project"}
        api={api}
        projectId={projectId}
      />
      {team?.status === "approved" && projectId && <TeamInbox
        key={`${team.teamId}:${team.revision}`}
        api={api} teamId={team.teamId} projectId={projectId} teamRevision={team.revision}
        workerAssignments={assignments}
      />}
      {team?.status === "approved" && view?.selection && <SupervisorInstructions
        key={`instructions:${team.teamId}:${team.revision}`} api={api} selection={view.selection} team={team}
      />}
      {failure && (
        <div className="error-banner" role="alert">
          <TriangleAlert size={18} />
          <div>
            <strong>Plan action could not complete</strong>
            <p>{failure}</p>
            <p>
              Inspect the saved revision before approving again. Native failures
              never create demo approvals.
            </p>
            {retryAction && (
              <button
                className="button secondary"
                disabled={disabled}
                onClick={() =>
                  void perform(
                    retryAction,
                    "Saved request reconciled. Review the current plan below.",
                  )
                }
              >
                Retry exact request
              </button>
            )}
          </div>
        </div>
      )}
      {notice && (
        <p className="connection-notice" role="status">
          <CheckCheck size={16} />
          {notice}
        </p>
      )}
      {loading && !view ? (
        <p role="status">Opening saved plan…</p>
      ) : !projectId ? (
        <section className="card production-plan-unavailable">
          <h2>Register a project first</h2>
          <p>
            Production plans bind to the current registered project. Open
            Workspace to register its local folder.
          </p>
          <button className="button primary" onClick={onOpenWorkspace}>
            Open Workspace
          </button>
        </section>
      ) : view && !view.selection ? (
        <form
          className="card production-team-form"
          onSubmit={(event) => {
            event.preventDefault();
            setInitialObjectiveUsed(true);
            const request = {
              commandId: crypto.randomUUID(),
              expectedProjectId: projectId,
              expectedSelectionRevision: 0,
              objective: objective.trim(),
              supervisorProvider: supervisor,
            };
            void perform(
              () => api.createProductionTeam(request),
              "Production team saved. Add your worker assignments.",
            );
          }}
        >
          <h2>Create a production team</h2>
          <p>
            This creates a persistent conversation and team for this project. No
            supervisor model is called.
          </p>
          <label>
            Production objective
            <textarea
              required
              maxLength={16384}
              value={objective}
              onChange={(event) => setObjective(event.target.value)}
              placeholder="Describe the product change and intended outcome"
            />
          </label>
          <label>
            Production supervisor
            <select
              value={supervisor}
              onChange={(event) =>
                setSupervisor(event.target.value as Provider)
              }
            >
              <option value="claude">Claude Code</option>
              <option value="codex">Codex</option>
            </select>
          </label>
          <button
            className="button primary"
            disabled={disabled || !objective.trim()}
            type="submit"
          >
            Save production team
          </button>
        </form>
      ) : view?.selection && !team ? (
        <section className="card production-plan-unavailable">
          <h2>Finish saving this team</h2>
          <p>
            The team identity was saved, but registration was interrupted.
            Continue with the same saved conversation and team.
          </p>
          <p>{view.selection.objective}</p>
          <p>Supervisor: {providerName(view.selection.supervisorProvider)}</p>
          <code>{view.selection.teamId}</code>
          <button
            className="button primary"
            disabled={disabled}
            onClick={() => {
              const request = binding(view);
              void perform(
                () => api.finishProductionTeam(request),
                "Team registration recovered. Add your worker assignments.",
              );
            }}
          >
            Finish team registration
          </button>
        </section>
      ) : team && view ? (
        <>
          <section className="card production-team-summary">
            <div className="section-header">
              <div>
                <span className="mini-label">PRODUCTION TEAM</span>
                <h2>{team.objective}</h2>
              </div>
              <span
                className={`badge ${team.status === "approved" ? "green" : "amber"}`}
              >
                {team.status}
              </span>
            </div>
            <p>
              Supervisor:{" "}
              <strong>{providerName(team.supervisorProvider)}</strong> ·
              generation {team.supervisorGeneration}
            </p>
            <details>
              <summary>Saved identities and provenance</summary>
              <dl className="production-identities">
                <div>
                  <dt>Project</dt>
                  <dd>
                    <code>{team.projectId}</code>
                  </dd>
                </div>
                <div>
                  <dt>Conversation</dt>
                  <dd>
                    <code>{team.conversationId}</code>
                  </dd>
                </div>
                <div>
                  <dt>Team</dt>
                  <dd>
                    <code>{team.teamId}</code>
                  </dd>
                </div>
                <div>
                  <dt>Supervisor</dt>
                  <dd>
                    <code>{team.supervisorId}</code>
                  </dd>
                </div>
                <div>
                  <dt>Plan record</dt>
                  <dd>Revision {team.revision}</dd>
                </div>
                <div>
                  <dt>Last change</dt>
                  <dd>
                    {team.lastChange.actor.type === "user"
                      ? "User"
                      : "Current supervisor"}{" "}
                    · core generation {team.lastChange.coreGeneration}
                  </dd>
                </div>
              </dl>
            </details>
            {(view.selection?.redacted ||
              draft?.proposedBy.redacted ||
              team.lastChange.redacted) && (
              <p className="fine-print">
                Recognized secret patterns were redacted. Review the stored text
                below.
              </p>
            )}
          </section>
          {team.status === "stopped" ? (
            <p className="account-blocker">
              This production team is stopped. Its approval is withdrawn;
              supervisor replacement is required before another draft.
            </p>
          ) : !draft || (editing && editableDraft) ? (
            <WorkerDraftEditor
              key={`${team.teamId}:${team.revision}`}
              team={team}
              slots={slots}
              disabled={disabled}
              onCancel={draft ? () => setEditing(false) : undefined}
              onSave={(workers) => {
                const request = {
                  commandId: crypto.randomUUID(),
                  selection: binding(view),
                  expectedRevision: team.revision,
                  expectedDraftRevision: team.draftRevision,
                  workers,
                };
                void perform(
                  () => api.saveProductionDraft(request),
                  "Draft saved. Review its assignments and exact hash before approval.",
                );
              }}
            />
          ) : (
            <section
              className="card production-plan-review"
              aria-label="Saved production draft"
            >
              <div className="section-header">
                <h2>
                  {team.status === "approved"
                    ? "Approved production plan"
                    : "Review saved production draft"}
                </h2>
                <span className="badge">Draft {draft.revision}</span>
              </div>
              <p>
                {draft.proposedBy.actor.type === "user"
                  ? "User-authored assignments"
                  : "Supervisor-proposed assignments"}
                . Scope, deliverables and checks describe the plan; they do not
                grant tool or shell permissions.
              </p>
              <div className="production-worker-grid">
                {assignments.map((assignment, index) => (
                  <article
                    className="production-assignment"
                    key={assignment.id}
                    aria-label={`Saved worker ${index + 1}`}
                  >
                    <span className="mini-label">
                      WORKER {index + 1} · {providerName(assignment.provider)}
                    </span>
                    <h3>{assignment.title}</h3>
                    <dl>
                      <div>
                        <dt>Scope</dt>
                        <dd>
                          <ul>
                            {assignment.scope.map((item, i) => (
                              <li key={i}>{item}</li>
                            ))}
                          </ul>
                        </dd>
                      </div>
                      <div>
                        <dt>Deliverables</dt>
                        <dd>
                          <ul>
                            {assignment.deliverables.map((item, i) => (
                              <li key={i}>{item}</li>
                            ))}
                          </ul>
                        </dd>
                      </div>
                      <div>
                        <dt>Acceptance checks</dt>
                        <dd>
                          <ul>
                            {assignment.acceptanceChecks.map((item, i) => (
                              <li key={i}>{item}</li>
                            ))}
                          </ul>
                        </dd>
                      </div>
                      <div>
                        <dt>Dependencies</dt>
                        <dd>
                          {assignment.dependsOn.length
                            ? assignment.dependsOn
                                .map(
                                  (id) =>
                                    draft.assignments.find(
                                      (candidate) => candidate.id === id,
                                    )?.title ?? id,
                                )
                                .join(", ")
                            : "None"}
                        </dd>
                      </div>
                    </dl>
                    <details>
                      <summary>Assignment identity</summary>
                      <p>
                        Assignment <code>{assignment.id}</code>
                      </p>
                      <p>
                        Worker <code>{assignment.workerId}</code>
                      </p>
                      <p>Generation {assignment.generation}</p>
                    </details>
                  </article>
                ))}
              </div>
              <div className="production-hash">
                <strong>Exact draft hash</strong>
                <code>{draft.contentHash}</code>
              </div>
              {team.status === "approved" && (
                <p className="connection-notice">
                  <CheckCheck size={16} />
                  User approved draft {team.approved?.revision}. Execution
                  remains unavailable.
                </p>
              )}
              {canApprove && (
                <label className="production-consent">
                  <input
                    type="checkbox"
                    checked={reviewed}
                    onChange={(event) => setReviewed(event.target.checked)}
                    disabled={disabled}
                  />
                  <span>
                    I reviewed draft {draft.revision}, including its
                    assignments, dependencies and exact hash.
                  </span>
                </label>
              )}
              {!editableDraft && (
                <p className="account-blocker">
                  This draft does not match the saved worker slots. Refresh the
                  team mapping before revising its assignments.
                </p>
              )}
              <div className="production-plan-actions">
                <button
                  className="button secondary"
                  disabled={disabled || !editableDraft}
                  onClick={() => {
                    setReviewed(false);
                    setEditing(true);
                    setNotice(null);
                    setRetryAction(null);
                  }}
                >
                  Revise assignments
                </button>
                {canApprove && (
                  <button
                    className="button primary"
                    disabled={disabled || !reviewed}
                    onClick={() => {
                      const request = {
                        commandId: crypto.randomUUID(),
                        selection: binding(view),
                        expectedRevision: team.revision,
                        draftRevision: draft.revision,
                        contentHash: draft.contentHash,
                      };
                      void perform(
                        () => api.approveProductionPlan(request),
                        "Exact draft approved and saved. Execution remains unavailable.",
                      );
                    }}
                  >
                    <FileCheck2 size={15} />
                    Approve exact draft
                  </button>
                )}
              </div>
            </section>
          )}
        </>
      ) : null}
    </div>
  );
}

function WorkerDraftEditor({
  team,
  slots,
  disabled,
  onCancel,
  onSave,
}: {
  team: ProductionTeamPlan;
  slots: ProductionSelection["slots"];
  disabled: boolean;
  onCancel?: () => void;
  onSave: (workers: UserAuthoredWorker[]) => void;
}) {
  const assignments = team.draft
    ? byWorkerSlot(team.draft.assignments, slots)
    : undefined;
  const [workers, setWorkers] = useState<UserAuthoredWorker[]>(
    () =>
      assignments?.map((assignment) => ({
        provider: assignment.provider,
        title: assignment.title,
        scope: assignment.scope,
        deliverables: assignment.deliverables,
        acceptanceChecks: assignment.acceptanceChecks,
        dependsOn: assignment.dependsOn.map((id) =>
          slots.findIndex((slot) => slot.assignmentId === id),
        ),
      })) ?? [emptyWorker()],
  );
  const update = (index: number, change: Partial<UserAuthoredWorker>) =>
    setWorkers((current) =>
      current.map((worker, i) =>
        i === index ? { ...worker, ...change } : worker,
      ),
    );
  const ready = workers.every(
    (worker) =>
      worker.title.trim() &&
      worker.scope.length &&
      worker.deliverables.length &&
      worker.acceptanceChecks.length,
  );
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (ready) onSave(workers);
  };
  return (
    <form className="card production-draft-editor" onSubmit={submit}>
      <h2>Author worker assignments</h2>
      <p>
        Write one or two bounded assignments for the selected supervisor to
        oversee. Saving a revision withdraws any previous plan approval.
      </p>
      <label className="production-worker-count">
        Worker count
        <select
          value={workers.length}
          disabled={disabled}
          onChange={(event) =>
            setWorkers((current) =>
              Number(event.target.value) === 1
                ? [{ ...current[0], dependsOn: [] }]
                : [...current, emptyWorker()],
            )
          }
        >
          <option value={1}>One worker</option>
          <option value={2}>Two workers</option>
        </select>
      </label>
      <div className="production-worker-grid">
        {workers.map((worker, index) => (
          <fieldset
            className="production-worker-form"
            key={index}
            disabled={disabled}
          >
            <legend>Worker {index + 1}</legend>
            <label>
              Worker {index + 1} provider
              <select
                value={worker.provider}
                onChange={(event) =>
                  update(index, { provider: event.target.value as Provider })
                }
              >
                <option value="claude">Claude Code</option>
                <option value="codex">Codex</option>
              </select>
            </label>
            <label>
              Worker {index + 1} title
              <input
                required
                maxLength={512}
                value={worker.title}
                onChange={(event) =>
                  update(index, { title: event.target.value })
                }
              />
            </label>
            {(["scope", "deliverables", "acceptanceChecks"] as const).map(
              (key) => (
                <label key={key}>
                  Worker {index + 1}{" "}
                  {key === "acceptanceChecks" ? "acceptance checks" : key}
                  <span className="fine-print">One item per line</span>
                  <LineInput
                    value={worker[key]}
                    onChange={(value) => update(index, { [key]: value })}
                  />
                </label>
              ),
            )}
            <label>
              Worker {index + 1} dependency
              <select
                value={worker.dependsOn[0] ?? "none"}
                onChange={(event) =>
                  update(index, {
                    dependsOn:
                      event.target.value === "none"
                        ? []
                        : [Number(event.target.value)],
                  })
                }
              >
                <option value="none">Independent</option>
                {workers.map((_, peer) =>
                  peer !== index ? (
                    <option value={peer} key={peer}>
                      After worker {peer + 1}
                    </option>
                  ) : null,
                )}
              </select>
            </label>
          </fieldset>
        ))}
      </div>
      <div className="production-plan-actions">
        {onCancel && (
          <button
            type="button"
            className="button secondary"
            disabled={disabled}
            onClick={onCancel}
          >
            Cancel edits
          </button>
        )}
        <button
          type="submit"
          className="button primary"
          disabled={disabled || !ready}
        >
          Save draft for review
        </button>
      </div>
    </form>
  );
}

function LineInput({
  value,
  onChange,
}: {
  value: string[];
  onChange: (value: string[]) => void;
}) {
  const [text, setText] = useState(value.join("\n"));
  return (
    <textarea
      required
      value={text}
      onChange={(event) => {
        setText(event.target.value);
        onChange(lines(event.target.value));
      }}
    />
  );
}
