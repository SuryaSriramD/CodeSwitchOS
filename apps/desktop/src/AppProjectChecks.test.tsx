import { chooseApplicationMenu } from "./app-test-navigation";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import { App } from "./App";
import { createDemoApi } from "./demo";
import { catalog, project } from "./project-checks.test-fixtures";

it("offers project checks below Plan review before a production team exists", async () => {
  const api = createDemoApi(); const snapshot = await api.createProject({ name: "Check project", rootPath: "/tmp/check-project" }, 0);
  snapshot.project!.id = project;
  Object.defineProperty(api, "transport", { value: "native" });
  vi.spyOn(api, "getSnapshot").mockResolvedValue(snapshot);
  vi.spyOn(api, "getProductionPlan").mockResolvedValue({ projectId: snapshot.project!.id, selection: null, team: null, executionEligible: false, executionDetail: "No production team yet" });
  const read = vi.spyOn(api, "getProjectCheckCatalog").mockResolvedValue({ ...catalog("empty"), projectId: snapshot.project!.id, projectRevision: snapshot.revision });
  const change = vi.spyOn(api, "changeProjectCheckCatalog");
  render(<App initialView="workspace" api={api} />);
  chooseApplicationMenu("Settings");
  await userEvent.click(within(screen.getByRole("region", { name: "Workbench settings" })).getByRole("button", { name: "Workspace tools" }));
  const tools = await screen.findByRole("region", { name: "Workspace tools directory" });
  await userEvent.click(within(tools).getByRole("button", { name: /^Plan review/ }));
  const panel = await screen.findByRole("region", { name: "Project-approved checks" }); expect(read).not.toHaveBeenCalled();
  await userEvent.click(within(panel).getByRole("button", { name: "Refresh check catalog" }));
  expect(read).toHaveBeenCalledExactlyOnceWith({ expectedProjectId: snapshot.project!.id, expectedProjectRevision: snapshot.revision });
  expect(within(panel).getByText("No check definitions saved.")).toBeInTheDocument(); expect(change).not.toHaveBeenCalled();
});
