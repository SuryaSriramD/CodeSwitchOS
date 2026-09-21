import { describe, expect, it } from "vitest";
import { createDemoApi } from "./demo";

describe("browser fixture boundaries", () => {
  it("has no persisted state, rejects stale approvals, and keeps every event synthetic", async () => {
    const api = createDemoApi();
    const project = await api.createProject(
      { name: "Example", rootPath: "/tmp/example" },
      0,
    );
    const draft = await api.proposeDemoPlan(
      {
        objective: "A bounded objective",
        supervisorProvider: "claude",
        workerProviders: ["claude", "codex"],
      },
      project.revision,
    );
    await expect(api.confirmPlan(project.revision)).rejects.toThrow(
      "out of date",
    );
    const approved = await api.confirmPlan(draft.revision);
    let current = approved;
    for (let step = 0; step < 5; step += 1)
      current = await api.advanceSimulation(current.revision);
    expect(current.team?.status).toBe("completed");
    expect(
      current.deliveries.every(
        (delivery) => delivery.status === "acknowledged",
      ),
    ).toBe(true);
    expect(current.events.every((event) => event.simulation)).toBe(true);
    expect((await createDemoApi().getSnapshot()).project).toBeNull();
  });

  it("cannot advance an unapproved draft or replay a completed simulation", async () => {
    const api = createDemoApi();
    const project = await api.createProject(
      { name: "Example", rootPath: "/tmp/example" },
      0,
    );
    const draft = await api.proposeDemoPlan(
      {
        objective: "A bounded objective",
        supervisorProvider: "codex",
        workerProviders: ["codex", "codex"],
      },
      project.revision,
    );
    await expect(api.advanceSimulation(draft.revision)).rejects.toThrow(
      "Confirm the plan",
    );
    const approved = await api.confirmPlan(draft.revision);
    const stopped = await api.stopTeam(approved.revision);
    await expect(api.advanceSimulation(stopped.revision)).rejects.toThrow(
      "Confirm the plan",
    );
    await expect(api.restartSupervisor(stopped.revision)).rejects.toThrow(
      "only while a team is active",
    );
    expect(
      (await api.getSnapshot()).team?.workers.every(
        (worker) => worker.status === "stopped",
      ),
    ).toBe(true);
  });
});
