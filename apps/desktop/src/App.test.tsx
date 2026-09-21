import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { App } from "./App";
import { createDemoApi } from "./demo";
import planWire from "./__fixtures__/supervisor-review-selection.json";
import type { InboxRecipient, ProductionPlanView, TeamInboxRecipients, ExperimentSigningPreflight, StartupStatus } from "@codeswitchos/shared";

async function openProject() {
  const api = createDemoApi();
  const user = userEvent.setup();
  render(<App initialView="workspace" api={api} />);
  await user.click(
    await screen.findByRole("button", { name: "Use an example project" }),
  );
  await user.click(
    screen.getByRole("button", { name: "Create simulation project" }),
  );
  await screen.findByRole("textbox", { name: "Team objective" });
  return { api, user };
}

describe("signing diagnostics before encrypted startup", () => {
  const compatible: ExperimentSigningPreflight = {
    state: "metadataCompatibleUnverified",
    reasons: [],
    readOnly: true,
    keychainAcceptanceObserved: false,
    executionAvailable: false,
  };

  it("allows only explicit single-flight inspection while storage is waiting, including after navigation", async () => {
    const api = createDemoApi();
    Object.defineProperty(api, "transport", { value: "native" });
    let releaseStartup!: (status: StartupStatus) => void;
    api.getStartupStatus = vi.fn(() => new Promise<StartupStatus>(resolve => { releaseStartup = resolve; }));
    api.getSnapshot = vi.fn();
    api.providerReadiness = vi.fn().mockResolvedValue([]);
    api.retryStartup = vi.fn();
    let finish!: (result: ExperimentSigningPreflight) => void;
    api.inspectExperimentSigning = vi.fn(() => new Promise<ExperimentSigningPreflight>(resolve => { finish = resolve; }));
    const mounted = render(<App initialView="workspace" api={api} />);
    try {
      expect(screen.getByText("Checking startup status…")).toBeInTheDocument();
      expect(api.inspectExperimentSigning).not.toHaveBeenCalled();
      const inspect = screen.getByRole("button", { name: "Inspect signing setup" });
      fireEvent.click(inspect);
      fireEvent.click(inspect);
      fireEvent.click(screen.getByRole("button", { name: "Connections" }));
      expect(screen.getByRole("button", { name: "Inspecting signing setup…" })).toBeDisabled();
      expect(api.inspectExperimentSigning).toHaveBeenCalledExactlyOnceWith();
      await act(async () => finish(compatible));
      expect(screen.getByRole("heading", { name: "Metadata compatible; Keychain access unverified" })).toBeInTheDocument();
      expect(screen.getByText("Checking startup status…")).toBeInTheDocument();
      expect(api.providerReadiness).not.toHaveBeenCalled();
      expect(api.getSnapshot).not.toHaveBeenCalled();
      expect(api.retryStartup).not.toHaveBeenCalled();
    } finally {
      mounted.unmount();
      await act(async () => { releaseStartup?.({ phase: "failed", attempt: 1, error: "Synthetic startup stopped" }); finish?.(compatible); });
    }
  });

  it("keeps failed-startup inspection independent of database retry and preserves a verified result after read failure", async () => {
    const api = createDemoApi();
    Object.defineProperty(api, "transport", { value: "native" });
    api.getStartupStatus = vi.fn().mockResolvedValue({ phase: "failed", attempt: 1, error: "Storage unavailable" });
    api.getSnapshot = vi.fn();
    api.retryStartup = vi.fn();
    api.inspectExperimentSigning = vi.fn().mockResolvedValueOnce(compatible).mockRejectedValueOnce(new Error("private native detail"));
    render(<App initialView="workspace" api={api} />);
    await screen.findByRole("heading", { name: "Workspace is unavailable" });
    expect(api.inspectExperimentSigning).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Inspect signing setup" }));
    await userEvent.click(screen.getByRole("button", { name: "Inspect signing setup" }));
    expect(screen.getByRole("heading", { name: "Metadata compatible; Keychain access unverified" })).toBeInTheDocument();
    expect(screen.getByText(/Signing inspection could not be verified/)).toBeInTheDocument();
    expect(screen.queryByText("private native detail")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Retry startup" })).toBeEnabled();
    expect(api.getSnapshot).not.toHaveBeenCalled();
    expect(api.retryStartup).not.toHaveBeenCalled();
  });

  it("discards a startup-panel reply after storage opens without automatically inspecting again", async () => {
    const api = createDemoApi();
    const initialized = { ...(await api.getSnapshot()), storage: "encrypted" as const };
    Object.defineProperty(api, "transport", { value: "native" });
    let ready!: (status: StartupStatus) => void;
    let inspected!: (result: ExperimentSigningPreflight) => void;
    api.getStartupStatus = vi.fn(() => new Promise<StartupStatus>(resolve => { ready = resolve; }));
    api.getSnapshot = vi.fn().mockResolvedValue(initialized);
    api.inspectExperimentSigning = vi.fn(() => new Promise<ExperimentSigningPreflight>(resolve => { inspected = resolve; }));
    const mounted = render(<App initialView="workspace" api={api} />);
    try {
      fireEvent.click(screen.getByRole("button", { name: "Inspect signing setup" }));
      await act(async () => ready({ phase: "ready", attempt: 1, error: null }));
      expect(screen.queryByRole("region", { name: "Signing setup inspection" })).not.toBeInTheDocument();
      await act(async () => inspected(compatible));
      fireEvent.click(screen.getByRole("button", { name: "Connections" }));
      expect(screen.getAllByRole("region", { name: "Signing setup inspection" })).toHaveLength(1);
      expect(screen.getByText("No signing inspection has been requested.")).toBeInTheDocument();
      expect(screen.queryByRole("heading", { name: "Metadata compatible; Keychain access unverified" })).not.toBeInTheDocument();
      expect(api.inspectExperimentSigning).toHaveBeenCalledTimes(1);
    } finally {
      mounted.unmount();
      await act(async () => { ready?.({ phase: "ready", attempt: 1, error: null }); inspected?.(compatible); });
    }
  });

  it("does not expose the native startup diagnostic in browser preview", async () => {
    const api = createDemoApi();
    let releaseStartup!: (status: StartupStatus) => void;
    api.getStartupStatus = vi.fn(() => new Promise<StartupStatus>(resolve => { releaseStartup = resolve; }));
    api.inspectExperimentSigning = vi.fn();
    const mounted = render(<App initialView="workspace" api={api} />);
    try {
      expect(screen.queryByRole("region", { name: "Signing setup inspection" })).not.toBeInTheDocument();
      expect(api.inspectExperimentSigning).not.toHaveBeenCalled();
    } finally {
      mounted.unmount();
      await act(async () => releaseStartup?.({ phase: "ready", attempt: 0, error: null }));
    }
  });
});

describe("project coordination UI", () => {
  it("lets the user discard an unapproved draft and start a new objective", async () => {
    const { api, user } = await openProject();
    await user.click(
      screen.getByRole("button", { name: "Draft simulated plan" }),
    );
    await user.click(
      await screen.findByRole("button", { name: "Discard draft" }),
    );
    await screen.findByRole("textbox", { name: "Team objective" });
    expect(
      screen.queryByRole("button", { name: "Confirm plan & start simulation" }),
    ).not.toBeInTheDocument();
    expect((await api.getSnapshot()).team?.status).toBe("stopped");
    await user.clear(screen.getByRole("textbox", { name: "Team objective" }));
    await user.type(
      screen.getByRole("textbox", { name: "Team objective" }),
      "A revised objective",
    );
    await user.click(
      screen.getByRole("button", { name: "Draft simulated plan" }),
    );
    await screen.findByRole("button", {
      name: "Confirm plan & start simulation",
    });
    expect((await api.getSnapshot()).team?.objective).toBe(
      "A revised objective",
    );
  });

  it("keeps a newer committed plan when an earlier refresh response arrives late", async () => {
    const { api, user } = await openProject();
    const oldSnapshot = await api.getSnapshot();
    let finishRefresh!: () => void;
    api.getSnapshot = vi.fn().mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finishRefresh = () => resolve(oldSnapshot);
        }),
    );
    await user.click(screen.getByRole("button", { name: "Refresh workspace" }));
    await user.click(
      screen.getByRole("button", { name: "Draft simulated plan" }),
    );
    await screen.findByRole("button", {
      name: "Confirm plan & start simulation",
    });
    await act(async () => finishRefresh());
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Confirm plan & start simulation" }),
      ).toBeInTheDocument(),
    );
    expect(
      screen.queryByRole("textbox", { name: "Team objective" }),
    ).not.toBeInTheDocument();
  });

  it("keeps workers idle until the user confirms the exact simulated plan", async () => {
    const { api, user } = await openProject();
    await user.selectOptions(
      screen.getByRole("combobox", { name: "Supervisor" }),
      "codex",
    );
    await user.selectOptions(
      screen.getByRole("combobox", { name: "Worker pair" }),
      "codex,codex",
    );
    await user.click(
      screen.getByRole("button", { name: "Draft simulated plan" }),
    );
    await screen.findByRole("heading", { name: "Review the assignment plan" });

    const draft = await api.getSnapshot();
    expect(draft.team?.plan.status).toBe("draft");
    expect(draft.team?.supervisor.provider).toBe("codex");
    expect(
      draft.team?.workers.every((worker) => worker.status === "idle"),
    ).toBe(true);
    expect(
      screen.queryByRole("button", { name: "Advance simulation" }),
    ).not.toBeInTheDocument();

    await user.click(
      screen.getByRole("button", { name: "Confirm plan & start simulation" }),
    );
    await screen.findByRole("button", { name: "Advance simulation" });
    const approved = await api.getSnapshot();
    expect(approved.team?.plan.status).toBe("approved");
    expect(
      approved.team?.workers.every((worker) => worker.status === "working"),
    ).toBe(true);
    expect(
      approved.team?.workers.every((worker) => worker.provider === "codex"),
    ).toBe(true);
    expect(
      screen.getByText(/No provider inference or repository changes/),
    ).toBeInTheDocument();
  });

  it("keeps queued context stale, separates materialization, and fences stop after active recovery", async () => {
    const { api, user } = await openProject();
    await user.click(
      screen.getByRole("button", { name: "Draft simulated plan" }),
    );
    await user.click(
      await screen.findByRole("button", {
        name: "Confirm plan & start simulation",
      }),
    );
    const baseline = await api.getSnapshot();
    await user.click(
      await screen.findByRole("button", { name: "Advance simulation" }),
    );
    await user.click(
      screen.getByRole("button", { name: "Advance simulation" }),
    );
    await waitFor(() =>
      expect(
        screen.getAllByText("queued", { selector: ".delivery .badge" }),
      ).toHaveLength(2),
    );
    const queued = await api.getSnapshot();
    expect(queued.team?.workers[1].status).toBe("blocked");
    expect(queued.team?.supervisor.contextWatermark).toBe(
      baseline.team?.supervisor.contextWatermark,
    );

    await user.click(
      screen.getByRole("button", { name: "Advance simulation" }),
    );
    await waitFor(() =>
      expect(
        screen.getAllByText("included", { selector: ".delivery .badge" }),
      ).toHaveLength(2),
    );
    const included = await api.getSnapshot();
    expect(included.team?.workers[1].status).toBe("blocked");
    expect(included.team?.supervisor.contextWatermark).toBe(
      included.deliveries[0].watermark,
    );
    expect(
      included.events.some(
        (event) => event.title === "Dependency version materialized in fixture",
      ),
    ).toBe(false);

    await user.click(
      screen.getByRole("button", { name: "Advance simulation" }),
    );
    await screen.findByRole("heading", {
      name: "Dependency version materialized in fixture",
    });
    const running = await api.getSnapshot();
    expect(running.team?.workers[1].status).toBe("working");
    await user.click(screen.getByRole("button", { name: "Simulate recovery" }));
    await screen.findByRole("heading", {
      name: "Supervisor recovered under a fresh generation",
    });
    const restored = await api.getSnapshot();
    expect(restored.team?.supervisor.generation).toBe(
      (running.team?.supervisor.generation ?? 0) + 1,
    );
    expect(restored.team?.workers).toEqual(running.team?.workers);
    expect(restored.events.slice(0, running.events.length)).toEqual(
      running.events,
    );

    await user.click(screen.getByRole("button", { name: "Stop all" }));
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Advance simulation" }),
      ).toBeDisabled(),
    );
    const stopped = await api.getSnapshot();
    expect(
      stopped.team?.workers.every((worker) => worker.status === "stopped"),
    ).toBe(true);
    expect(
      screen.getByRole("button", { name: "Simulate recovery" }),
    ).toBeDisabled();
  });

  it("searches evidence and combines the search with kind filtering", async () => {
    const { user } = await openProject();
    await user.click(
      screen.getByRole("button", { name: "Draft simulated plan" }),
    );
    await user.click(
      await screen.findByRole("button", {
        name: "Confirm plan & start simulation",
      }),
    );
    await user.click(
      await screen.findByRole("button", { name: "Advance simulation" }),
    );
    await user.click(
      screen.getByRole("button", { name: "Advance simulation" }),
    );
    await user.click(screen.getByRole("button", { name: "Evidence" }));
    await user.type(
      screen.getByRole("textbox", { name: "Search evidence" }),
      "contract artifact",
    );
    await waitFor(() =>
      expect(
        screen.getByText("1 event matching “contract artifact”"),
      ).toBeInTheDocument(),
    );
    expect(
      screen.getByRole("heading", {
        name: "Service contract artifact published",
      }),
    ).toBeInTheDocument();
    await user.selectOptions(
      screen.getByRole("combobox", { name: "Evidence kind" }),
      "validated",
    );
    expect(
      screen.getByRole("heading", { name: "No evidence to show" }),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear search" }));
    await user.selectOptions(
      screen.getByRole("combobox", { name: "Evidence kind" }),
      "all",
    );
    await screen.findByRole("heading", { name: "Simulation project opened" });
  });

  it("retries failed native initialization explicitly without a browser storage fallback", async () => {
    const api = createDemoApi();
    const initialized = {
      ...(await api.getSnapshot()),
      storage: "encrypted" as const,
    };
    const user = userEvent.setup();
    Object.defineProperty(api, "transport", { value: "native" });
    api.getSnapshot = vi.fn().mockResolvedValue(initialized);
    api.getStartupStatus = vi
      .fn()
      .mockResolvedValueOnce({
        phase: "failed",
        attempt: 1,
        error: "Keychain access unavailable",
      })
      .mockResolvedValue({ phase: "ready", attempt: 3, error: null });
    api.retryStartup = vi
      .fn()
      .mockResolvedValueOnce({
        phase: "failed",
        attempt: 2,
        error: "Keychain is still locked",
      })
      .mockResolvedValueOnce({ phase: "starting", attempt: 3, error: null });
    render(<App initialView="workspace" api={api} />);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Keychain access unavailable",
    );
    expect(
      screen.getByRole("heading", { name: "Workspace is unavailable" }),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Create simulation project" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByText(
        "The application has not switched to unencrypted or browser storage.",
      ),
    ).toBeInTheDocument();
    expect(api.getSnapshot).not.toHaveBeenCalled();
    expect(api.retryStartup).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Retry startup" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Keychain is still locked",
    );
    expect(
      screen.queryByRole("button", { name: "Create simulation project" }),
    ).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Retry startup" }));
    await screen.findByRole("button", { name: "Register local project" });
    expect(screen.getByText("Encrypted local state")).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(api.retryStartup).toHaveBeenCalledTimes(2);
    expect(api.getSnapshot).toHaveBeenCalledTimes(1);
    expect(api.getStartupStatus).toHaveBeenCalledTimes(2);
  });

  it("keeps navigation responsive during unlock, polls without overlap and loads state only when ready", async () => {
    vi.useFakeTimers();
    let releaseStartup: ((status: StartupStatus) => void) | undefined;
    let mounted: ReturnType<typeof render> | undefined;
    try {
      const api = createDemoApi();
      api.providerReadiness = vi.fn().mockResolvedValue([]);
      const initialized = {
        ...(await api.getSnapshot()),
        storage: "encrypted" as const,
      };
      Object.defineProperty(api, "transport", { value: "native" });
      let reply!: (status: StartupStatus) => void;
      api.getStartupStatus = vi
        .fn()
        .mockImplementationOnce(
          () =>
            new Promise<StartupStatus>((resolve) => {
              reply = resolve; releaseStartup = resolve;
            }),
        )
        .mockResolvedValue({ phase: "ready", attempt: 1, error: null });
      api.getSnapshot = vi.fn().mockResolvedValue(initialized);
      api.retryStartup = vi.fn();
      mounted = render(<App initialView="workspace" api={api} />);
      await act(async () => {});
      expect(
        screen.getByText("Checking startup status…"),
      ).toBeInTheDocument();
      expect(api.providerReadiness).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole("button", { name: "Capabilities" }));
      expect(
        screen.getByRole("heading", { name: "Capability readiness" }),
      ).toBeInTheDocument();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(2000);
      });
      expect(api.getStartupStatus).toHaveBeenCalledTimes(1);
      expect(api.getSnapshot).not.toHaveBeenCalled();
      expect(
        screen.queryByRole("button", { name: "Retry startup" }),
      ).not.toBeInTheDocument();
      expect(screen.queryByRole("alert")).not.toBeInTheDocument();
      await act(async () => {
        reply({ phase: "starting", attempt: 1, error: null });
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(500);
      });
      fireEvent.click(screen.getByRole("button", { name: "Workspace" }));
      expect(
        screen.getByRole("button", { name: "Register local project" }),
      ).toBeInTheDocument();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(2000);
      });
      expect(api.getStartupStatus).toHaveBeenCalledTimes(2);
      expect(api.getSnapshot).toHaveBeenCalledTimes(1);
      expect(api.retryStartup).not.toHaveBeenCalled();
    } finally {
      mounted?.unmount();
      await act(async () => releaseStartup?.({ phase: "failed", attempt: 1, error: "Synthetic cleanup" }));
      vi.useRealTimers();
    }
  });

  it("discards a startup reply after unmount without polling or loading a snapshot", async () => {
    vi.useFakeTimers();
    let releaseStartup: ((status: StartupStatus) => void) | undefined;
    let mounted: ReturnType<typeof render> | undefined;
    try {
      const api = createDemoApi();
      let reply!: (status: StartupStatus) => void;
      api.getStartupStatus = vi.fn(
        () =>
          new Promise<StartupStatus>((resolve) => {
            reply = resolve; releaseStartup = resolve;
          }),
      );
      api.getSnapshot = vi.fn();
      const view = render(<App initialView="workspace" api={api} />); mounted = view;
      view.unmount();
      await act(async () => {
        reply({ phase: "starting", attempt: 1, error: null });
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(2000);
      });
      expect(api.getStartupStatus).toHaveBeenCalledTimes(1);
      expect(api.getSnapshot).not.toHaveBeenCalled();
    } finally {
      mounted?.unmount();
      await act(async () => releaseStartup?.({ phase: "failed", attempt: 1, error: "Synthetic cleanup" }));
      vi.useRealTimers();
    }
  });

  it("labels installed runtimes as separate from execution eligibility", async () => {
    const api = createDemoApi();
    api.providerReadiness = vi.fn().mockResolvedValue([
      {
        provider: "claude",
        installed: true,
        version: "2.fixture",
        authentication: "unchecked",
        executionEligible: false,
        detail: "Sandbox and billing not qualified.",
      },
      {
        provider: "codex",
        installed: false,
        version: null,
        authentication: "unchecked",
        executionEligible: false,
        detail: "Not found.",
      },
    ]);
    Object.defineProperty(api, "transport", { value: "native" });
    const user = userEvent.setup();
    render(<App initialView="workspace" api={api} />);
    await screen.findByRole("button", { name: "Use an example project" });
    await user.click(screen.getByRole("button", { name: "Connections" }));
    expect(screen.getAllByText("Execution unavailable")).toHaveLength(2);
    expect(screen.getByText("2.fixture")).toBeInTheDocument();
    const card = screen
      .getByRole("heading", { name: "Claude Code" })
      .closest("article")!;
    expect(within(card).getByText("unchecked")).toBeInTheDocument();
  });
});


// Native placement uses an original Rust plan and synthetic read-only collections.
async function nativeWorkspaceFixture() {
  const demo = createDemoApi(), initial = await demo.getSnapshot();
  const plan = structuredClone(planWire.plan) as ProductionPlanView, team = plan.team!, approved = team.approved!;
  const supervisor = structuredClone(planWire.page.recipient) as InboxRecipient;
  const roster: TeamInboxRecipients = { teamId: team.teamId, teamRevision: team.revision, recipients: [supervisor,
    ...approved.assignments.map(a => ({ ...supervisor, role: "worker" as const, agentId: a.workerId, generation: a.generation,
      assignmentId: a.id, parentAgentId: team.supervisorId, parentGeneration: team.supervisorGeneration }))] };
  const api = { ...demo, transport: "native" as const,
    getSnapshot: vi.fn(async () => ({ ...initial, revision: 1, project: { id: plan.projectId!, name: "Actual selected project", rootPath: "/fixture", createdAt: "2026-09-18T00:00:00Z" }, team: null })),
    getProductionPlan: vi.fn(async () => plan), getTeamInboxRecipients: vi.fn(async () => roster),
    getWorkerTurns: vi.fn(async () => []), getWorkerInputRequests: vi.fn(async () => []),
    getSupervisorRequests: vi.fn(async () => []), getSupervisorTurns: vi.fn(async () => []),
    getDependencyInputs: vi.fn(async () => ({ projectId: plan.projectId!, projectRevision: 1, edges: [], executionAvailable: false as const })),
    proposeDemoPlan: vi.fn(), previewTeamContext: vi.fn(), reconcileTeamInbox: vi.fn(),
  };
  return { api, plan, roster };
}

describe("native team workspace application placement", () => {
  it("replaces native simulation controls with the selected production team", async () => {
    const f = await nativeWorkspaceFixture(); render(<App initialView="workspace" api={f.api} />);
    await screen.findByRole("heading", { name: f.plan.team!.objective });
    expect(screen.getByRole("region", { name: "Native agent roster" })).toBeInTheDocument();
    expect(screen.queryByRole("textbox", { name: "Team objective" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Draft simulated plan" })).not.toBeInTheDocument();
    expect(f.api.proposeDemoPlan).not.toHaveBeenCalled(); expect(f.api.reconcileTeamInbox).not.toHaveBeenCalled();
  });
  it("connects an exact roster recipient to Context while preserving imported-history inspection", async () => {
    const f = await nativeWorkspaceFixture(); render(<App initialView="workspace" api={f.api} />);
    const action = await screen.findByRole("button", { name: `Inspect shared context for ${f.plan.team!.supervisorId}` });
    await waitFor(() => expect(action).toBeEnabled()); fireEvent.click(action);
    await screen.findByRole("button", { name: "Compile shared context preview" });
    expect(screen.getByRole("heading", { name: "Production shared context" })).toHaveFocus();
    expect(screen.getByRole("region", { name: "Imported history context" })).toBeInTheDocument();
    expect(f.api.previewTeamContext).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Compile shared context preview" }));
    await waitFor(() => expect(f.api.previewTeamContext).toHaveBeenCalledWith(expect.objectContaining({ recipient: f.roster.recipients[0], expectedTeamRevision: f.plan.team!.revision })));
    fireEvent.click(screen.getByRole("button", { name: "Workspace" }));
    await screen.findByRole("heading", { name: "Selected conversation team" });
    fireEvent.click(screen.getByRole("button", { name: "Context" }));
    await screen.findByRole("combobox", { name: "Production context recipient" });
    expect(screen.queryByRole("button", { name: "Compile shared context preview" })).not.toBeInTheDocument();
  });
  it("keeps the browser simulation explicitly labeled and independent of production reads", async () => {
    const { api } = await openProject();
    api.getProductionPlan = vi.fn();
    expect(screen.getByText(/Browser simulation · deterministic example team and evidence/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Draft simulated plan" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Context" }));
    expect(api.getProductionPlan).not.toHaveBeenCalled();
    expect(screen.queryByRole("heading", { name: "Production shared context" })).not.toBeInTheDocument();
  });
});


describe("worker tool scope application placement", () => {
  it("connects the selected project to explicit scope choices without preparing a turn", async () => {
    const f = await nativeWorkspaceFixture(), projectId = f.plan.projectId!;
    const uid = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
    const identity = { jobId: uid(1), projectId, conversationId: uid(3), teamId: uid(4), workspaceId: uid(5), captureId: uid(6),
      snapshotId: "a".repeat(64), captureDigest: "b".repeat(64), assignmentId: uid(7), assignmentGeneration: 1,
      approvedPlanRevision: 2, approvedPlanHash: "c".repeat(64), provider: "codex" as const, originalJobDigest: "d".repeat(64) };
    f.api.getWorkerLaunches = vi.fn().mockResolvedValue([{ jobId: uid(1), expectedJobRevision: 3, preparationAvailable: false, reason: "Qualification unavailable", request: null }]);
    f.api.prepareWorkerTurn = vi.fn(); f.api.setWorkerToolScope = vi.fn();
    f.api.getWorkerToolScopeContext = vi.fn().mockResolvedValue({ request: { jobId: uid(1), expectedJobRevision: 3 }, identity,
      binding: { identity, observedJobRevision: 3, projectRevision: 1, selectionRevision: 1, teamRevision: 1,
        accountBindingId: null, accountGeneration: null, admissionPolicyRevision: null, digest: "e".repeat(64) },
      projectName: "Actual selected project", conversationTitle: "Original conversation", assignmentTitle: "Original parser assignment",
      current: null, saveAvailable: true, revokeAvailable: false, unavailableReason: null, qualificationAvailable: false, executionAvailable: false });
    render(<App initialView="workspace" api={f.api} />); await screen.findByRole("heading", { name: f.plan.team!.objective });
    fireEvent.click(screen.getByRole("button", { name: "Worker turns" }));
    const inspect = await screen.findByRole("button", { name: "Inspect tool scope" });
    expect(f.api.getWorkerToolScopeContext).not.toHaveBeenCalled(); fireEvent.click(inspect);
    await screen.findByRole("checkbox", { name: "Consider command requests for individual review" });
    expect(f.api.getWorkerToolScopeContext).toHaveBeenCalledExactlyOnceWith({ jobId: uid(1), expectedJobRevision: 3 });
    expect(screen.getByRole("button", { name: "Review scope choices" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Prepare turn for review" })).toBeDisabled();
    expect(f.api.prepareWorkerTurn).not.toHaveBeenCalled(); expect(f.api.setWorkerToolScope).not.toHaveBeenCalled();
  });
});

describe("explicit cold startup choices", () => {
  it("offers workspace or offline entry without opening storage or probing providers", async () => {
    const { fixture, choice } = await import("./offline-backup-test-fixtures");
    const f = fixture(); f.setStartup(choice()); f.api.getSnapshot = vi.fn(); f.api.providerReadiness = vi.fn();
    render(<App initialView="workspace" api={f.api} />);
    await screen.findByRole("heading", { name: "Choose how to open CodeSwitchOS" });
    expect(f.api.retryStartup).not.toHaveBeenCalled(); expect(f.api.enterOfflineBackup).not.toHaveBeenCalled();
    expect(f.api.getSnapshot).not.toHaveBeenCalled(); expect(f.api.providerReadiness).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Offline backup / recovery" }));
    await screen.findByRole("heading", { name: "Offline backup and recovery" });
    expect(f.api.enterOfflineBackup).toHaveBeenCalledOnce(); expect(f.api.startOfflineBackupOperation).not.toHaveBeenCalled();
    expect(f.api.retryStartup).not.toHaveBeenCalled(); expect(f.api.providerReadiness).not.toHaveBeenCalled();
  });
  it("opens only on the explicit workspace action and probes only after Ready", async () => {
    const { fixture, choice } = await import("./offline-backup-test-fixtures");
    const f = fixture(); f.setStartup(choice()); const initial = await f.api.getSnapshot();
    f.api.getSnapshot = vi.fn().mockResolvedValue({ ...initial, storage: "encrypted" }); f.api.providerReadiness = vi.fn().mockResolvedValue([]);
    render(<App initialView="workspace" api={f.api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Open workspace" }));
    await screen.findByRole("button", { name: "Register local project" });
    expect(f.api.retryStartup).toHaveBeenCalledOnce(); expect(f.api.getSnapshot).toHaveBeenCalledOnce(); expect(f.api.providerReadiness).toHaveBeenCalledOnce();
    expect(f.api.enterOfflineBackup).not.toHaveBeenCalled();
  });
  it("returns focus to startup choices only after explicit successful offline exit", async () => {
    const { fixture } = await import("./offline-backup-test-fixtures");
    const f = fixture(); render(<App initialView="workspace" api={f.api} />);
    const leave = await screen.findByRole("button", { name: "Return to startup choices" });
    await waitFor(() => expect(leave).toBeEnabled()); await userEvent.click(leave);
    const heading = await screen.findByRole("heading", { name: "Choose how to open CodeSwitchOS" });
    await waitFor(() => expect(heading).toHaveFocus()); expect(f.api.retryStartup).not.toHaveBeenCalled();
  });
  it("recovers a lost entry reply without releasing its physical request or opening workspace", async () => {
    const { fixture, choice, maintenance, deferred } = await import("./offline-backup-test-fixtures");
    const f = fixture(), pending = deferred<StartupStatus>(); f.setStartup(choice()); f.api.enterOfflineBackup = vi.fn(() => pending.promise);
    f.api.getSnapshot = vi.fn(); f.api.providerReadiness = vi.fn(); const mounted = render(<App initialView="workspace" api={f.api} />);
    try {
      fireEvent.click(await screen.findByRole("button", { name: "Offline backup / recovery" }));
      f.setStartup(maintenance()); fireEvent.click(screen.getByRole("button", { name: "Refresh startup status" }));
      await screen.findByRole("heading", { name: "Offline backup and recovery" });
      expect(screen.getByRole("button", { name: "Choose new private destination" })).toBeDisabled();
      expect(f.api.retryStartup).not.toHaveBeenCalled(); expect(f.api.getSnapshot).not.toHaveBeenCalled(); expect(f.api.providerReadiness).not.toHaveBeenCalled();
      await act(async () => pending.resolve(maintenance()));
      await waitFor(() => expect(screen.getByRole("button", { name: "Choose new private destination" })).toBeEnabled());
    } finally { mounted.unmount(); await act(async () => pending.resolve(maintenance())); }
  });
  it("recovers a lost leave reply through independent startup refresh while retaining its physical wait", async () => {
    const { fixture, choice, deferred } = await import("./offline-backup-test-fixtures");
    const f = fixture(), pending = deferred<StartupStatus>(); f.api.leaveOfflineBackup = vi.fn(() => pending.promise);
    const mounted = render(<App initialView="workspace" api={f.api} />);
    try {
      const leave = await screen.findByRole("button", { name: "Return to startup choices" });
      await waitFor(() => expect(leave).toBeEnabled()); fireEvent.click(leave);
      f.setStartup(choice()); await userEvent.click(screen.getByRole("button", { name: "Refresh startup status" }));
      await screen.findByRole("heading", { name: "Choose how to open CodeSwitchOS" });
      expect(screen.getByRole("button", { name: "Open workspace" })).toBeDisabled();
      expect(screen.getByRole("button", { name: "Offline backup / recovery" })).toBeDisabled();
      expect(f.api.retryStartup).not.toHaveBeenCalled(); expect(f.api.leaveOfflineBackup).toHaveBeenCalledTimes(1);
      await act(async () => pending.reject(new Error("original leave reply lost")));
      await waitFor(() => expect(screen.getByRole("button", { name: "Open workspace" })).toBeEnabled());
      expect(screen.queryByText(/startup action was not confirmed/)).not.toBeInTheDocument();
    } finally { mounted.unmount(); await act(async () => pending.resolve(choice())); }
  });

});
