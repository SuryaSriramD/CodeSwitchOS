import { deferred } from "./project-conversations-test-fixtures";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type {
  ConversationCatalogView,
  ProductionPlanView,
  ProductionTeamPlan,
} from "@codeswitchos/shared";
import { ProductionPlan } from "./ProductionPlan";
import { createDemoApi } from "./demo";

const project = "a0000000-0000-4000-8000-000000000001";
const teamId = "a0000000-0000-4000-8000-000000000002";
const conversation = "a0000000-0000-4000-8000-000000000003";
const supervisor = "a0000000-0000-4000-8000-000000000004";
const provenance = {
  actor: { type: "user" as const },
  coreInstance: "fixture-core",
  coreGeneration: 1,
  redacted: false,
};
const selection = {
  revision: 1,
  projectId: project,
  teamId,
  conversationId: conversation,
  supervisorId: supervisor,
  supervisorProvider: "claude" as const,
  objective: "Build login",
  redacted: false,
  slots: [
    { assignmentId: "assignment-1", workerId: "worker-1" },
    { assignmentId: "assignment-2", workerId: "worker-2" },
  ],
  registrationDigest: "fixture-registration-digest",
};
function fixture(
  status: ProductionTeamPlan["status"] = "draft",
): ProductionPlanView {
  const assignments = [
    {
      id: "assignment-1",
      workerId: "worker-1",
      generation: 1,
      provider: "codex" as const,
      title: "Build the API",
      scope: ["src/api"],
      deliverables: ["Login endpoint"],
      acceptanceChecks: ["Authentication tests pass"],
      dependsOn: [],
    },
    {
      id: "assignment-2",
      workerId: "worker-2",
      generation: 1,
      provider: "claude" as const,
      title: "Build the form",
      scope: ["src/ui"],
      deliverables: ["Login form"],
      acceptanceChecks: ["Form tests pass"],
      dependsOn: ["assignment-1"],
    },
  ];
  const draft =
    status === "empty"
      ? null
      : {
          revision: 1,
          contentHash: "a".repeat(64),
          assignments,
          proposedBy: provenance,
        };
  return {
    projectId: project,
    selection,
    executionEligible: false,
    executionDetail:
      "Approval saves assignment consent only. Native execution is unavailable.",
    team: {
      revision: status === "empty" ? 1 : status === "approved" ? 3 : 2,
      teamId,
      projectId: project,
      conversationId: conversation,
      supervisorId: supervisor,
      supervisorProvider: "claude",
      supervisorGeneration: 1,
      objectiveRevision: 1,
      objective: "Build login",
      draftRevision: draft?.revision ?? 0,
      status,
      draft,
      approved:
        status === "approved"
          ? {
              revision: 1,
              contentHash: draft!.contentHash,
              assignments,
              approvedBy: provenance,
            }
          : null,
      assignmentHistory: Object.fromEntries(
        assignments.map((assignment) => [assignment.id, assignment]),
      ),
      lastChange: provenance,
    },
  };
}

function conversationCatalog(value = fixture()): ConversationCatalogView {
  return { projectId: project, projectRevision: 0, revision: 0,
    selectionRevision: value.selection?.revision ?? 0, selectedConversationId: value.selection?.conversationId ?? null,
    conversations: value.selection ? [{ conversationId: value.selection.conversationId, teamId: value.selection.teamId,
      title: "Saved team", titleRedacted: false, planState: value.team ? "registered" : "reserved" }] : [],
    limit: 64, executionAvailable: false };
}
async function setup(value = fixture()) {
  const api = createDemoApi();
  Object.defineProperty(api, "transport", { value: "native" });
  api.getProductionPlan = vi.fn().mockResolvedValue(value);
  api.getConversationCatalog = vi.fn().mockResolvedValue(conversationCatalog(value));
  api.getProjectBaseline = vi
    .fn()
    .mockResolvedValue({
      projectId: project,
      selectionRevision: 0,
      selected: null,
    });
  api.createProductionTeam = vi.fn().mockResolvedValue(fixture("empty"));
  api.saveProductionDraft = vi.fn().mockResolvedValue(fixture());
  api.approveProductionPlan = vi.fn().mockResolvedValue(fixture("approved"));
  api.finishProductionTeam = vi.fn().mockResolvedValue(fixture("empty"));
  api.inspectConnection = vi.fn();
  api.confirmPlan = vi.fn();
  api.advanceSimulation = vi.fn();
  const user = userEvent.setup();
  const rendered = render(
    <ProductionPlan api={api} projectId={project} onOpenWorkspace={vi.fn()} />,
  );
  await waitFor(() =>
    expect(screen.queryByText("Opening saved plan…")).not.toBeInTheDocument(),
  );
  return { api, user, ...rendered };
}

describe("production plan review", () => {
  it("preserves typed draft when the original empty catalog arrives after legacy create succeeded", async () => {
    const api = createDemoApi(); Object.defineProperty(api, "transport", { value: "native" });
    const empty = { ...fixture(), selection: null, team: null };
    const originalList = deferred<ConversationCatalogView>();
    const reconciliation = deferred<ConversationCatalogView>();
    api.getConversationCatalog = vi.fn().mockImplementationOnce(() => originalList.promise)
      .mockImplementationOnce(() => reconciliation.promise);
    api.getProductionPlan = vi.fn().mockResolvedValue(empty);
    api.createProductionTeam = vi.fn().mockResolvedValue(fixture("empty"));
    const user = userEvent.setup();
    render(<ProductionPlan api={api} projectId={project} onOpenWorkspace={vi.fn()} />);
    await user.type(await screen.findByLabelText("Production objective"), "Create the original team");
    await user.click(screen.getByRole("button", { name: "Save production team" }));
    const title = await screen.findByRole("textbox", { name: "Worker 1 title" });
    await user.type(title, "Unsaved draft must survive");
    expect(api.getConversationCatalog).toHaveBeenCalledTimes(2);
    await act(async () => { originalList.resolve(conversationCatalog(empty)); await originalList.promise; });
    expect(screen.getByRole("textbox", { name: "Worker 1 title" })).toHaveValue("Unsaved draft must survive");
    expect(screen.queryByRole("heading", { name: "Create a production team" })).not.toBeInTheDocument();
    await act(async () => { reconciliation.resolve(conversationCatalog(fixture("empty"))); await reconciliation.promise; });
    expect(screen.getByRole("textbox", { name: "Worker 1 title" })).toHaveValue("Unsaved draft must survive");
    expect(api.createProductionTeam).toHaveBeenCalledTimes(1);
    expect(api.getProductionPlan).toHaveBeenCalledTimes(1);
  });

  it("keeps the original approval reply when the initial same-selection catalog arrives late", async () => {
    const api = createDemoApi(); Object.defineProperty(api, "transport", { value: "native" });
    const list = deferred<ConversationCatalogView>(); const approval = deferred<ProductionPlanView>();
    api.getConversationCatalog = vi.fn().mockImplementationOnce(() => list.promise).mockImplementation(() => new Promise(() => {}));
    api.getProductionPlan = vi.fn().mockResolvedValue(fixture());
    api.approveProductionPlan = vi.fn(() => approval.promise);
    const user = userEvent.setup();
    render(<ProductionPlan api={api} projectId={project} onOpenWorkspace={vi.fn()} />);
    await user.click(await screen.findByRole("checkbox", { name: /I reviewed draft 1/ }));
    await user.click(screen.getByRole("button", { name: "Approve exact draft" }));
    const original = vi.mocked(api.approveProductionPlan).mock.calls[0][0];
    await act(async () => { list.resolve(conversationCatalog()); await list.promise; });
    await act(async () => { approval.resolve(fixture("approved")); await approval.promise; });
    expect(await screen.findByRole("heading", { name: "Approved production plan" })).toBeInTheDocument();
    expect(api.approveProductionPlan).toHaveBeenCalledExactlyOnceWith(original);
    expect(api.getProductionPlan).toHaveBeenCalledTimes(1);
  });

  it("ignores an old plan reply after a catalog selects a different conversation", async () => {
    const { api, user } = await setup();
    const old = deferred<ProductionPlanView>();
    const changed = fixture(); changed.selection = { ...selection, revision: 2, conversationId: "b0000000-0000-4000-8000-000000000003", teamId: "b0000000-0000-4000-8000-000000000002" };
    changed.team = null;
    api.getProductionPlan = vi.fn().mockImplementationOnce(() => old.promise).mockResolvedValue(changed);
    await user.click(screen.getByRole("button", { name: "Refresh saved plan" }));
    api.getConversationCatalog = vi.fn().mockResolvedValue({ ...conversationCatalog(changed), revision: 1 });
    await user.click(screen.getByRole("button", { name: "Refresh conversations" }));
    expect(await screen.findByRole("button", { name: "Finish team registration" })).toBeInTheDocument();
    await act(async () => { old.resolve(fixture()); await old.promise; });
    expect(screen.getByRole("button", { name: "Finish team registration" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Approve exact draft" })).not.toBeInTheDocument();
  });


  it("embeds explicit supervisor controls without automatically preparing or confirming a turn", async () => {
    const { api } = await setup();
    api.prepareSupervisorTurn = vi.fn();
    api.confirmSupervisorTurn = vi.fn();
    const region = screen.getByRole("region", { name: "Supervisor requests and confirmation" });
    expect(within(region).getByRole("button", { name: "Prepare planning request" })).toBeEnabled();
    expect(api.prepareSupervisorTurn).not.toHaveBeenCalled();
    expect(api.confirmSupervisorTurn).not.toHaveBeenCalled();
  });
  it("preserves worker identity and dependency indexes when canonical UUID order reverses the saved slots", async () => {
    const value = fixture();
    const firstId = "f0000000-0000-4000-8000-000000000001";
    const secondId = "10000000-0000-4000-8000-000000000001";
    value.selection = {
      ...selection,
      slots: [
        { assignmentId: firstId, workerId: "worker-1" },
        { assignmentId: secondId, workerId: "worker-2" },
      ],
    };
    const [first, second] = value.team!.draft!.assignments;
    first.id = firstId;
    second.id = secondId;
    second.dependsOn = [firstId];
    value.team!.draft!.assignments = [second, first]; // Registry canonical UUID order.
    value.team!.assignmentHistory = { [firstId]: first, [secondId]: second };
    const { api, user } = await setup(value);
    expect(
      within(screen.getByRole("article", { name: "Saved worker 1" })).getByRole(
        "heading",
        { name: "Build the API" },
      ),
    ).toBeInTheDocument();
    expect(
      within(screen.getByRole("article", { name: "Saved worker 2" })).getByRole(
        "heading",
        { name: "Build the form" },
      ),
    ).toBeInTheDocument();
    await user.click(
      screen.getByRole("button", { name: "Revise assignments" }),
    );
    expect(screen.getByRole("textbox", { name: "Worker 1 title" })).toHaveValue(
      "Build the API",
    );
    expect(
      screen.getByRole("combobox", { name: "Worker 1 provider" }),
    ).toHaveValue("codex");
    expect(
      screen.getByRole("combobox", { name: "Worker 2 provider" }),
    ).toHaveValue("claude");
    expect(
      screen.getByRole("combobox", { name: "Worker 2 dependency" }),
    ).toHaveValue("0");
    await user.clear(screen.getByRole("textbox", { name: "Worker 2 title" }));
    await user.type(
      screen.getByRole("textbox", { name: "Worker 2 title" }),
      "Improve the form",
    );
    await user.click(
      screen.getByRole("button", { name: "Save draft for review" }),
    );
    await screen.findByRole("heading", {
      name: "Review saved production draft",
    });
    const workers = vi.mocked(api.saveProductionDraft).mock.calls[0][0].workers;
    expect(workers[0]).toMatchObject({
      title: "Build the API",
      provider: "codex",
      dependsOn: [],
    });
    expect(workers[1]).toMatchObject({
      title: "Improve the form",
      provider: "claude",
      dependsOn: [0],
    });
  });

  it("creates a selected production team and authors a single worker without inference or demo approval", async () => {
    const { api, user } = await setup({
      ...fixture(),
      selection: null,
      team: null,
    });
    await user.type(
      screen.getByRole("textbox", { name: "Production objective" }),
      "Build a search endpoint",
    );
    await user.selectOptions(
      screen.getByRole("combobox", { name: "Production supervisor" }),
      "codex",
    );
    await user.click(
      screen.getByRole("button", { name: "Save production team" }),
    );
    await screen.findByRole("heading", { name: "Author worker assignments" });
    expect(api.createProductionTeam).toHaveBeenCalledExactlyOnceWith({
      commandId: expect.any(String),
      expectedProjectId: project,
      expectedSelectionRevision: 0,
      objective: "Build a search endpoint",
      supervisorProvider: "codex",
    });
    await user.selectOptions(
      screen.getByRole("combobox", { name: "Worker 1 provider" }),
      "claude",
    );
    await user.type(
      screen.getByRole("textbox", { name: "Worker 1 title" }),
      "Search API",
    );
    await user.type(
      screen.getByRole("textbox", { name: /Worker 1 scope/ }),
      "src/search\nsrc/routes",
    );
    await user.type(
      screen.getByRole("textbox", { name: /Worker 1 deliverables/ }),
      "Search endpoint",
    );
    await user.type(
      screen.getByRole("textbox", { name: /Worker 1 acceptance checks/ }),
      "Search tests pass",
    );
    await user.click(
      screen.getByRole("button", { name: "Save draft for review" }),
    );
    await screen.findByRole("heading", {
      name: "Review saved production draft",
    });
    expect(api.saveProductionDraft).toHaveBeenCalledExactlyOnceWith({
      commandId: expect.any(String),
      selection: {
        expectedProjectId: project,
        expectedTeamId: teamId,
        expectedSelectionRevision: 1,
      },
      expectedRevision: 1,
      expectedDraftRevision: 0,
      workers: [
        {
          provider: "claude",
          title: "Search API",
          scope: ["src/search", "src/routes"],
          deliverables: ["Search endpoint"],
          acceptanceChecks: ["Search tests pass"],
          dependsOn: [],
        },
      ],
    });
    expect(api.approveProductionPlan).not.toHaveBeenCalled();
    expect(api.confirmPlan).not.toHaveBeenCalled();
    expect(api.inspectConnection).not.toHaveBeenCalled();
    expect(api.advanceSimulation).not.toHaveBeenCalled();
  });

  it("reviews every saved assignment and approves the exact displayed revision and hash", async () => {
    const { api, user } = await setup();
    expect(
      screen.getByRole("button", { name: "Approve exact draft" }),
    ).toBeDisabled();
    const second = screen.getByRole("article", { name: "Saved worker 2" });
    expect(within(second).getByText("Build the API")).toBeInTheDocument();
    expect(screen.getByText("a".repeat(64))).toBeInTheDocument();
    expect(screen.getByText(conversation)).toBeInTheDocument();
    await user.click(
      screen.getByRole("checkbox", { name: /I reviewed draft 1/ }),
    );
    await user.click(
      screen.getByRole("button", { name: "Approve exact draft" }),
    );
    await screen.findByRole("heading", { name: "Approved production plan" });
    expect(api.approveProductionPlan).toHaveBeenCalledExactlyOnceWith({
      commandId: expect.any(String),
      selection: {
        expectedProjectId: project,
        expectedTeamId: teamId,
        expectedSelectionRevision: 1,
      },
      expectedRevision: 2,
      draftRevision: 1,
      contentHash: "a".repeat(64),
    });
    expect(
      screen.getByRole("region", { name: "Production execution status" }),
    ).toHaveTextContent("Execution unavailable");
    expect(
      screen.queryByRole("button", { name: /start|execute/i }),
    ).not.toBeInTheDocument();
    expect(api.confirmPlan).not.toHaveBeenCalled();
  });

  it("refreshes a rejected stale approval and requires review of the new draft", async () => {
    const { api, user } = await setup();
    const revised = fixture();
    revised.team!.revision = 3;
    revised.team!.draftRevision = 2;
    revised.team!.draft!.revision = 2;
    revised.team!.draft!.contentHash = "b".repeat(64);
    api.approveProductionPlan = vi
      .fn()
      .mockRejectedValue("The draft changed before approval");
    api.getProductionPlan = vi.fn().mockResolvedValue(revised);
    await user.click(
      screen.getByRole("checkbox", { name: /I reviewed draft 1/ }),
    );
    await user.click(
      screen.getByRole("button", { name: "Approve exact draft" }),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "The draft changed before approval",
    );
    await screen.findByText("b".repeat(64));
    expect(
      screen.getByRole("checkbox", { name: /I reviewed draft 2/ }),
    ).not.toBeChecked();
    expect(
      screen.getByRole("button", { name: "Approve exact draft" }),
    ).toBeDisabled();
    expect(api.approveProductionPlan).toHaveBeenCalledTimes(1);
  });

  it("retries an uncertain request with the same command identity and exact approval", async () => {
    const { api, user } = await setup();
    api.approveProductionPlan = vi
      .fn()
      .mockRejectedValueOnce("Response interrupted")
      .mockResolvedValueOnce(fixture("approved"));
    await user.click(
      screen.getByRole("checkbox", { name: /I reviewed draft 1/ }),
    );
    await user.click(
      screen.getByRole("button", { name: "Approve exact draft" }),
    );
    await user.click(
      await screen.findByRole("button", { name: "Retry exact request" }),
    );
    await screen.findByRole("heading", { name: "Approved production plan" });
    const calls = vi.mocked(api.approveProductionPlan).mock.calls;
    expect(calls).toHaveLength(2);
    expect(calls[1][0]).toEqual(calls[0][0]);
  });

  it("reopens the persisted approved team without creating or approving another", async () => {
    const { api } = await setup(fixture("approved"));
    expect(
      screen.getByRole("heading", { name: "Approved production plan" }),
    ).toBeInTheDocument();
    expect(screen.getByText(teamId)).toBeInTheDocument();
    expect(api.createProductionTeam).not.toHaveBeenCalled();
    expect(api.approveProductionPlan).not.toHaveBeenCalled();
  });

  it("recovers interrupted registration only after an explicit action using saved IDs", async () => {
    const { api, user } = await setup({ ...fixture(), team: null });
    expect(
      screen.getByRole("heading", { name: "Finish saving this team" }),
    ).toBeInTheDocument();
    expect(api.finishProductionTeam).not.toHaveBeenCalled();
    await user.click(
      screen.getByRole("button", { name: "Finish team registration" }),
    );
    await screen.findByRole("heading", { name: "Author worker assignments" });
    expect(api.finishProductionTeam).toHaveBeenCalledExactlyOnceWith({
      expectedProjectId: project,
      expectedSelectionRevision: 1,
      expectedTeamId: teamId,
    });
    expect(api.createProductionTeam).not.toHaveBeenCalled();
  });

  it("edits two workers and serializes dependencies as indexes before the broker resolves IDs", async () => {
    const { api, user } = await setup(fixture("empty"));
    await user.selectOptions(
      screen.getByRole("combobox", { name: "Worker count" }),
      "2",
    );
    for (const index of [1, 2]) {
      await user.type(
        screen.getByRole("textbox", { name: `Worker ${index} title` }),
        `Task ${index}`,
      );
      for (const label of ["scope", "deliverables", "acceptance checks"])
        await user.type(
          screen.getByRole("textbox", {
            name: new RegExp(`Worker ${index} ${label}`),
          }),
          `Value ${index}`,
        );
    }
    await user.selectOptions(
      screen.getByRole("combobox", { name: "Worker 2 dependency" }),
      "0",
    );
    await user.click(
      screen.getByRole("button", { name: "Save draft for review" }),
    );
    await screen.findByRole("heading", {
      name: "Review saved production draft",
    });
    expect(
      vi.mocked(api.saveProductionDraft).mock.calls[0][0].workers[1].dependsOn,
    ).toEqual([0]);
  });

  it("does not accept an old project's late read after project selection changes", async () => {
    const { api, rerender } = await setup();
    let resolveOld!: (value: ProductionPlanView) => void;
    api.getProductionPlan = vi
      .fn()
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveOld = resolve;
          }),
      )
      .mockResolvedValue({
        ...fixture(),
        projectId: "new-project",
        selection: null,
        team: null,
      });
    await userEvent.click(
      screen.getByRole("button", { name: "Refresh saved plan" }),
    );
    rerender(
      <ProductionPlan
        api={api}
        projectId="new-project"
        onOpenWorkspace={vi.fn()}
      />,
    );
    await screen.findByRole("heading", { name: "Create a production team" });
    await act(async () => resolveOld(fixture()));
    expect(
      screen.queryByRole("heading", { name: "Review saved production draft" }),
    ).not.toBeInTheDocument();
  });

  it("keeps production unavailable in browser preview without reading or creating records", async () => {
    const api = createDemoApi();
    api.getProductionPlan = vi.fn();
    render(
      <ProductionPlan
        api={api}
        projectId={project}
        onOpenWorkspace={vi.fn()}
      />,
    );
    expect(
      screen.getByRole("heading", {
        name: "Production plans require the desktop app",
      }),
    ).toBeInTheDocument();
    expect(api.getProductionPlan).not.toHaveBeenCalled();
    await expect(
      api.approveProductionPlan({
        commandId: "test",
        selection: {
          expectedProjectId: project,
          expectedSelectionRevision: 1,
          expectedTeamId: teamId,
        },
        expectedRevision: 2,
        draftRevision: 1,
        contentHash: "a".repeat(64),
      }),
    ).rejects.toThrow("native desktop");
  });

  it("keeps native read failures visible without showing a demo or draft editor", async () => {
    const api = createDemoApi();
    Object.defineProperty(api, "transport", { value: "native" });
    api.getProductionPlan = vi
      .fn()
      .mockRejectedValue("Encrypted store unavailable");
    api.getConversationCatalog = vi.fn().mockResolvedValue(conversationCatalog({ ...fixture(), selection: null, team: null }));
    api.getProjectBaseline = vi
      .fn()
      .mockResolvedValue({
        projectId: project,
        selectionRevision: 0,
        selected: null,
      });
    render(
      <ProductionPlan
        api={api}
        projectId={project}
        onOpenWorkspace={vi.fn()}
      />,
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Encrypted store unavailable",
    );
    expect(
      screen.queryByRole("heading", { name: "Create a production team" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Approve exact draft" }),
    ).not.toBeInTheDocument();
  });
});
