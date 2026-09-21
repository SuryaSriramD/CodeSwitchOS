import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type {
  AppSnapshot,
  ContextPackage,
  ContextPreviewRequest,
  CoordinatorApi,
} from "@codeswitchos/shared";
import { ContextPreview } from "./ContextPreview";
import { createDemoApi } from "./demo";

async function fixture() {
  const demo = createDemoApi();
  await demo.createProject(
    { name: "Context project", rootPath: "/tmp/context" },
    0,
  );
  await demo.proposeDemoPlan(
    {
      objective: "Build a feature",
      supervisorProvider: "claude",
      workerProviders: ["claude", "codex"],
    },
    1,
  );
  await demo.confirmPlan(2);
  const snapshot = await demo.advanceSimulation(3);
  const api: CoordinatorApi = {
    ...demo,
    transport: "native",
    previewContext: vi.fn(),
  };
  return { api, snapshot, demo };
}

function defaultRequest(snapshot: AppSnapshot): ContextPreviewRequest {
  return {
    recipientId: snapshot.team!.supervisor.id,
    expectedRevision: snapshot.revision,
    maxBytes: 32768,
    excludedEventIds: [],
  };
}

/** A typed compiler response fixture; this does not replace or test Rust compilation. */
function result(
  snapshot: AppSnapshot,
  request = defaultRequest(snapshot),
): ContextPackage {
  const team = snapshot.team!;
  const recipient = [team.supervisor, ...team.workers].find(
    (agent) => agent.id === request.recipientId,
  )!;
  const routed = new Set(
    snapshot.deliveries
      .filter((delivery) => delivery.targetAgentId === recipient.id)
      .map((delivery) => delivery.sourceEventId),
  );
  const evidence = snapshot.events.filter(
    (event) =>
      event.teamId === team.id &&
      event.conversationId === `simulation:${team.id}` &&
      event.sourceRevision != null &&
      (event.requiredContext ||
        recipient.role === "supervisor" ||
        event.actorId === recipient.id ||
        event.actorId === team.supervisor.id ||
        event.actorId === "core" ||
        routed.has(event.id)),
  );
  const includedEventIds = evidence
    .filter((event) => !request.excludedEventIds.includes(event.id))
    .map((event) => event.id);
  const providerInput = JSON.stringify({
    fixture: "compiled evidence",
    recipientId: recipient.id,
    includedEventIds,
  });
  return {
    manifest: {
      schemaVersion: 2,
      contentHash: "a".repeat(64),
      binding: {
        phase: { type: "simulation" },
        projectId: snapshot.project!.id,
        conversationId: `simulation:${team.id}`,
        teamId: team.id,
        recipientId: recipient.id,
        assignmentId: recipient.assignmentId ?? null,
        supervisorGeneration: team.supervisor.generation,
        assignmentGeneration: recipient.assignmentId
          ? recipient.generation
          : null,
        accountBindingId: null,
        accountGeneration: null,
        workspaceId: null,
        workspaceGeneration: null,
        policyRevision: 0,
        approvedPlanRevision:
          team.plan.status === "approved" ? team.plan.revision : 0,
        sourceRevision: snapshot.revision,
        evidenceWatermark: snapshot.events.at(-1)!.sequence,
        simulation: true,
      },
      includedEventIds,
      omissions: evidence
        .filter((event) => request.excludedEventIds.includes(event.id))
        .map((event) => ({
          eventId: event.id,
          sequence: event.sequence,
          reason: "userExcluded",
        })),
      maxBytes: request.maxBytes,
      actualBytes: new TextEncoder().encode(providerInput).byteLength,
      tokenCount: null,
      deliveryStatus: "notDelivered",
    },
    providerInput,
  };
}

function configureCompiler(api: CoordinatorApi, snapshot: AppSnapshot) {
  vi.mocked(api.previewContext).mockImplementation(async (request) =>
    result(snapshot, request),
  );
}

describe("context preview", () => {
  it("compiles only on request with exact revision/exclusions and invalidates displayed content when options change", async () => {
    const { api, snapshot } = await fixture();
    const user = userEvent.setup();
    configureCompiler(api, snapshot);
    render(<ContextPreview api={api} snapshot={snapshot} />);
    expect(api.previewContext).not.toHaveBeenCalled();
    const optional = snapshot.events.find(
      (event) => event.teamId === snapshot.team!.id,
    )!;
    await user.click(
      screen.getByRole("checkbox", {
        name: `Include ${optional.title} (event ${optional.sequence})`,
      }),
    );
    await user.click(screen.getByRole("button", { name: "Compile preview" }));
    const expected = {
      ...defaultRequest(snapshot),
      excludedEventIds: [optional.id],
    };
    expect(api.previewContext).toHaveBeenCalledExactlyOnceWith(expected);
    expect(
      await screen.findByRole("heading", { name: "Compiled · not delivered" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("textbox", { name: "Compiled context content" }),
    ).toHaveValue(result(snapshot, expected).providerInput);
    await user.selectOptions(
      screen.getByRole("combobox", { name: "Context byte limit" }),
      "8192",
    );
    expect(
      screen.queryByRole("textbox", { name: "Compiled context content" }),
    ).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Compile preview" }));
    await screen.findByRole("textbox", { name: "Compiled context content" });
    await user.click(screen.getAllByRole("checkbox")[0]);
    expect(
      screen.queryByRole("textbox", { name: "Compiled context content" }),
    ).not.toBeInTheDocument();
  });

  it.each(["recipient", "budget", "exclusion"] as const)(
    "ignores late output after %s changes, including when a newer preview has completed",
    async (option) => {
      const { api, snapshot } = await fixture();
      const user = userEvent.setup();
      let finish!: (value: ContextPackage) => void;
      vi.mocked(api.previewContext)
        .mockImplementationOnce(
          () =>
            new Promise((resolve) => {
              finish = resolve;
            }),
        )
        .mockImplementation(async (request) => result(snapshot, request));
      render(<ContextPreview api={api} snapshot={snapshot} />);
      await user.click(screen.getByRole("button", { name: "Compile preview" }));
      if (option === "recipient")
        await user.selectOptions(
          screen.getByRole("combobox", { name: "Context recipient" }),
          snapshot.team!.workers[0].id,
        );
      if (option === "budget")
        await user.selectOptions(
          screen.getByRole("combobox", { name: "Context byte limit" }),
          "8192",
        );
      if (option === "exclusion")
        await user.click(screen.getAllByRole("checkbox")[0]);
      expect(
        screen.getByRole("button", { name: "Compile preview" }),
      ).toBeEnabled();
      await user.click(screen.getByRole("button", { name: "Compile preview" }));
      await screen.findByRole("textbox", { name: "Compiled context content" });
      const newestRequest = vi.mocked(api.previewContext).mock.calls[1][0];
      await act(async () => finish(result(snapshot)));
      expect(
        screen.getByRole("textbox", { name: "Compiled context content" }),
      ).toHaveValue(result(snapshot, newestRequest).providerInput);
      expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    },
  );

  it("discards late results after a newer project revision", async () => {
    const { api, snapshot } = await fixture();
    const user = userEvent.setup();
    let finish!: (value: ContextPackage) => void;
    vi.mocked(api.previewContext).mockReturnValue(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    const view = render(<ContextPreview api={api} snapshot={snapshot} />);
    await user.click(screen.getByRole("button", { name: "Compile preview" }));
    view.rerender(
      <ContextPreview
        api={api}
        snapshot={{ ...snapshot, revision: snapshot.revision + 1 }}
      />,
    );
    await act(async () => finish(result(snapshot)));
    expect(
      screen.queryByRole("textbox", { name: "Compiled context content" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Compile preview" }),
    ).toBeEnabled();
  });

  it("hides a compiled package immediately when project identity changes at the same revision", async () => {
    const { api, snapshot } = await fixture();
    const user = userEvent.setup();
    configureCompiler(api, snapshot);
    const view = render(<ContextPreview api={api} snapshot={snapshot} />);
    await user.click(screen.getByRole("button", { name: "Compile preview" }));
    await screen.findByRole("textbox", { name: "Compiled context content" });
    view.rerender(
      <ContextPreview
        api={api}
        snapshot={{
          ...snapshot,
          project: { ...snapshot.project!, id: "another-project" },
        }}
      />,
    );
    expect(
      screen.queryByRole("textbox", { name: "Compiled context content" }),
    ).not.toBeInTheDocument();
  });

  it.each([
    "project",
    "recipient",
    "team",
    "generation",
    "budget",
    "byteCount",
    "delivery",
    "phase",
    "schema",
    "excludedEvidence",
  ] as const)("rejects a response with mismatched %s", async (field) => {
    const { api, snapshot } = await fixture();
    const user = userEvent.setup();
    vi.mocked(api.previewContext).mockImplementation(async (request) => {
      const wrong = result(snapshot, request);
      if (field === "phase") wrong.manifest.binding.phase = { type: "approvedExecution" };
      if (field === "schema") wrong.manifest.schemaVersion = 1;
      if (field === "project")
        wrong.manifest.binding.projectId = "another-project";
      if (field === "recipient")
        wrong.manifest.binding.recipientId = snapshot.team!.workers[0].id;
      if (field === "team") wrong.manifest.binding.teamId = "another-team";
      if (field === "generation")
        wrong.manifest.binding.supervisorGeneration += 1;
      if (field === "budget") wrong.manifest.maxBytes += 1;
      if (field === "byteCount") wrong.manifest.actualBytes += 1;
      if (field === "delivery")
        wrong.manifest.deliveryStatus = "delivered" as "notDelivered";
      if (field === "excludedEvidence")
        wrong.manifest.includedEventIds.push(request.excludedEventIds[0]);
      return wrong;
    });
    render(<ContextPreview api={api} snapshot={snapshot} />);
    if (field === "excludedEvidence")
      await user.click(screen.getAllByRole("checkbox")[0]);
    await user.click(screen.getByRole("button", { name: "Compile preview" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "does not match",
    );
    expect(
      screen.queryByRole("textbox", { name: "Compiled context content" }),
    ).not.toBeInTheDocument();
  });

  it("excludes old-team and legacy evidence while keeping required dependency evidence visible and locked", async () => {
    const { api, snapshot, demo } = await fixture();
    const withDependency = await demo.advanceSimulation(snapshot.revision);
    const required = withDependency.events.find(
      (event) => event.title === "Service contract artifact published",
    )!;
    expect(required.requiredContext).toBe(true);
    const legacy = {
      ...required,
      id: "legacy",
      title: "Legacy record",
      teamId: undefined,
      conversationId: undefined,
      sourceRevision: undefined,
    };
    const oldTeam = {
      ...required,
      id: "old-team",
      title: "Other team record",
      teamId: "old-team",
      conversationId: "simulation:old-team",
    };
    const state = {
      ...withDependency,
      events: [...withDependency.events, legacy, oldTeam],
    };
    const user = userEvent.setup();
    render(<ContextPreview api={api} snapshot={state} />);
    await user.selectOptions(
      screen.getByRole("combobox", { name: "Context recipient" }),
      state.team!.workers[1].id,
    );
    expect(
      screen.queryByRole("checkbox", { name: /Legacy record/ }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("checkbox", { name: /Other team record/ }),
    ).not.toBeInTheDocument();
    const checkbox = screen.getByRole("checkbox", {
      name: `Include ${required.title} (event ${required.sequence})`,
    });
    expect(checkbox).toBeDisabled();
    expect(checkbox).toBeChecked();
    expect(screen.getAllByText("Required dependency")).toHaveLength(2);
  });

  it("rejects a package that drops required dependency evidence for its byte budget", async () => {
    const { api, snapshot, demo } = await fixture();
    const withDependency = await demo.advanceSimulation(snapshot.revision);
    const required = withDependency.events.find(
      (event) => event.requiredContext,
    )!;
    vi.mocked(api.previewContext).mockImplementation(async (request) => {
      const packageResult = result(withDependency, request);
      packageResult.manifest.includedEventIds =
        packageResult.manifest.includedEventIds.filter(
          (id) => id !== required.id,
        );
      packageResult.manifest.omissions.push({
        eventId: required.id,
        sequence: required.sequence,
        reason: "sizeBudget",
      });
      return packageResult;
    });
    const user = userEvent.setup();
    render(<ContextPreview api={api} snapshot={withDependency} />);
    await user.click(screen.getByRole("button", { name: "Compile preview" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "does not match",
    );
    expect(
      screen.queryByRole("textbox", { name: "Compiled context content" }),
    ).not.toBeInTheDocument();
  });

  it("shows native errors without substituting a package", async () => {
    const { api, snapshot } = await fixture();
    vi.mocked(api.previewContext).mockRejectedValue(
      "Encrypted store unavailable",
    );
    const user = userEvent.setup();
    render(<ContextPreview api={api} snapshot={snapshot} />);
    await user.click(screen.getByRole("button", { name: "Compile preview" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Encrypted store unavailable",
    );
    expect(
      screen.queryByRole("textbox", { name: "Compiled context content" }),
    ).not.toBeInTheDocument();
  });

  it("does not substitute a browser package for the native compiler", async () => {
    const { api, snapshot } = await fixture();
    render(
      <ContextPreview
        api={{ ...api, transport: "browser-preview" }}
        snapshot={snapshot}
      />,
    );
    expect(
      screen.getByRole("button", { name: "Compile preview" }),
    ).toBeDisabled();
    expect(
      screen.getByRole("status", { name: "Native compiler required" }),
    ).toHaveTextContent("native desktop app");
    expect(api.previewContext).not.toHaveBeenCalled();
  });
});
