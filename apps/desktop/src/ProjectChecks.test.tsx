import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { ProjectCheckCatalogView, ProjectCheckMutationRequest, ProjectCheckReceipt } from "@codeswitchos/shared";
import { ProjectChecks } from "./ProjectChecks";
import { catalog, checkId, history, id, project, receipt } from "./project-checks.test-fixtures";

const api = (value = catalog()) => ({ transport: "native" as const,
  getProjectCheckCatalog: vi.fn().mockResolvedValue(value),
  changeProjectCheckCatalog: vi.fn().mockImplementation(async (request: ProjectCheckMutationRequest) => receipt(request, value.checks[0]?.authorizationGeneration ?? 0)),
  getProjectCheckReceipt: vi.fn().mockResolvedValue(null), getProjectCheckHistory: vi.fn().mockResolvedValue(history()) });
const props = (native: ReturnType<typeof api>) => ({ api: native, projectId: project, projectRevision: 7, projectName: "Project A" });
const click = (name: string) => userEvent.click(screen.getByRole("button", { name }));
const refresh = () => click("Refresh check catalog");
async function approve() { await userEvent.click(screen.getByRole("checkbox")); await click("Approve exact check version"); }
function deferred<T>() { let resolve!: (value: T) => void; let reject!: (value: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }

describe("project check catalog", () => {
  it("requires explicit scoped read, no team, and no command execution", async () => {
    const native = api(catalog("empty")); const execute = vi.fn(); const enriched = { ...native, prepareWorkerTurn: execute };
    render(<ProjectChecks {...props(native)} api={enriched} />); expect(native.getProjectCheckCatalog).not.toHaveBeenCalled();
    await refresh(); expect(native.getProjectCheckCatalog).toHaveBeenCalledExactlyOnceWith({ expectedProjectId: project, expectedProjectRevision: 7 });
    expect(screen.getByText("No check definitions saved.")).toBeInTheDocument(); expect(execute).not.toHaveBeenCalled();
    expect(native.changeProjectCheckCatalog).not.toHaveBeenCalled();
  });
  it("saves a structured draft preserving spaces and empty arguments without approval", async () => {
    const native = api(catalog("empty")); render(<ProjectChecks {...props(native)} />); await refresh(); await click("New check definition");
    await userEvent.type(screen.getByLabelText("Check title"), "Exact argv"); await userEvent.type(screen.getByLabelText("Check program"), "pnpm");
    await click("Add argument"); await userEvent.type(screen.getByLabelText("Check argument 1"), " test file "); await click("Add argument");
    await click("Add environment name"); await userEvent.type(screen.getByLabelText("Check environment name 1"), "CI"); await click("Save check draft");
    const request = native.changeProjectCheckCatalog.mock.calls[0][0] as ProjectCheckMutationRequest;
    expect(request).toMatchObject({ expectedProjectId: project, expectedProjectRevision: 7, expectedCatalogRevision: 0,
      operation: { kind: "propose", expectedDefinitionRevision: 0, definition: { program: "pnpm", args: [" test file ", ""], requiredEnvironmentNames: ["CI"], network: "denied" } } });
    expect(request.commandId).not.toBe(request.operation.checkId); expect(native.changeProjectCheckCatalog).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("region", { name: "Saved check receipt" })).toHaveTextContent("propose recorded");
    expect(screen.queryByRole("button", { name: "Approve exact check version" })).not.toBeInTheDocument();
  });
  it("approves only the displayed saved revision and hash after review acknowledgment", async () => {
    const native = api(); render(<ProjectChecks {...props(native)} />); await refresh();
    expect(screen.getByRole("button", { name: "Approve exact check version" })).toBeDisabled();
    expect(screen.getByText('"path with spaces"')).toBeInTheDocument(); expect(screen.getByText('""')).toBeInTheDocument();
    await approve(); expect(native.changeProjectCheckCatalog).toHaveBeenCalledTimes(1);
    expect(native.changeProjectCheckCatalog.mock.calls[0][0]).toMatchObject({ expectedCatalogRevision: 1,
      operation: { kind: "approve", checkId, definitionRevision: 1, definitionHash: catalog().checks[0].version.hash } });
    expect(screen.getByRole("button", { name: "Approve exact check version" })).toBeDisabled();
    expect(screen.getByText(/historical receipt does not establish current approval/)).toBeInTheDocument();
  });
  it("resets review on refresh or editing and saving an edited draft withdraws approval", async () => {
    const native = api(); const page = render(<ProjectChecks {...props(native)} />); await refresh();
    await userEvent.click(screen.getByRole("checkbox")); await refresh(); expect(screen.getByRole("checkbox")).not.toBeChecked();
    page.unmount(); const approved = api(catalog("approved")); render(<ProjectChecks {...props(approved)} />); await refresh(); await click("Edit as new draft");
    expect(screen.getByText(/Saving a new draft withdraws existing approval/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Approve exact check version" })).not.toBeInTheDocument();
    await userEvent.clear(screen.getByLabelText("Check program")); await userEvent.type(screen.getByLabelText("Check program"), "npm"); await click("Save check draft");
    expect(approved.changeProjectCheckCatalog.mock.calls[0][0].operation).toMatchObject({ kind: "propose", checkId, expectedDefinitionRevision: 1, definition: { program: "npm" } });
  });
  it.each(["disable", "revoke"])("records exact %s without execution", async operation => {
    const native = api(catalog("approved")); render(<ProjectChecks {...props(native)} />); await refresh();
    await click(operation === "disable" ? "Disable check approval" : "Revoke this version permanently");
    expect(native.changeProjectCheckCatalog.mock.calls[0][0].operation).toEqual({ kind: operation, checkId, definitionRevision: 1, definitionHash: catalog().checks[0].version.hash });
    expect(screen.getByText(/Disable removes current approval and permits later reapproval/)).toBeInTheDocument();
  });
  it("allows disabled version reapproval but revoked version needs a new draft", async () => {
    const native = api(catalog("disabled")); const page = render(<ProjectChecks {...props(native)} />); await refresh(); await approve();
    expect(native.changeProjectCheckCatalog.mock.calls[0][0].operation.kind).toBe("approve"); page.unmount();
    const revoked = api(catalog("revoked")); render(<ProjectChecks {...props(revoked)} />); await refresh();
    expect(screen.queryByRole("button", { name: "Approve exact check version" })).not.toBeInTheDocument();
    expect(screen.getByText(/permanently revoked/)).toBeInTheDocument(); expect(screen.getByRole("button", { name: "Edit as new draft" })).toBeEnabled();
  });
  it.each(["error", "regression", "foreign project", "changed version"])("preserves saved facts and blocks edits on catalog %s", async kind => {
    const native = api(); render(<ProjectChecks {...props(native)} />); await refresh();
    if (kind === "error") native.getProjectCheckCatalog.mockRejectedValueOnce("/private/secret --token=secret");
    else { const next = kind === "regression" ? catalog("empty") : catalog();
      if (kind === "foreign project") next.projectId = id(99); if (kind === "changed version") next.checks[0].version.definition.program = "injected";
      native.getProjectCheckCatalog.mockResolvedValueOnce(next); }
    await refresh(); expect(screen.getByRole("alert")).toHaveTextContent(/previously saved facts are retained/i);
    expect(screen.getByText("pnpm")).toBeInTheDocument(); expect(screen.getByRole("button", { name: "Edit as new draft" })).toBeDisabled();
    expect(screen.queryByText(/private\/secret/)).not.toBeInTheDocument();
  });
  it("fences late reads on selection revision or API change", async () => {
    const old = api(); const late = deferred<ProjectCheckCatalogView>(); old.getProjectCheckCatalog.mockReturnValue(late.promise);
    const page = render(<ProjectChecks {...props(old)} />); await refresh();
    const replacement = api({ ...catalog("empty"), projectId: id(99), projectRevision: 8 });
    page.rerender(<ProjectChecks {...props(replacement)} projectId={id(99)} projectRevision={8} projectName="Project B" />); await refresh();
    await act(async () => late.resolve(catalog())); expect(screen.queryByText("pnpm")).not.toBeInTheDocument();
    expect(screen.getByText("No check definitions saved.")).toBeInTheDocument();
  });
  it("retains exact pending request across lost reply and only retries after receipt lookup", async () => {
    const native = api(); native.changeProjectCheckCatalog.mockRejectedValueOnce("lost reply"); render(<ProjectChecks {...props(native)} />); await refresh(); await approve();
    const original = native.changeProjectCheckCatalog.mock.calls[0][0]; expect(screen.queryByRole("button", { name: "Retry exact check request" })).not.toBeInTheDocument();
    await refresh(); await click("Check saved check outcome");
    expect(native.getProjectCheckReceipt).toHaveBeenCalledExactlyOnceWith({ projectId: project, commandId: original.commandId });
    await click("Retry exact check request"); expect(native.changeProjectCheckCatalog).toHaveBeenNthCalledWith(2, original);
    expect(screen.queryByRole("region", { name: "Pending check request" })).not.toBeInTheDocument();
  });
  it("recovers an original-project receipt without switching or replacing the current catalog", async () => {
    const native = api(); native.changeProjectCheckCatalog.mockRejectedValueOnce("lost"); const page = render(<ProjectChecks {...props(native)} />); await refresh(); await approve();
    const original = native.changeProjectCheckCatalog.mock.calls[0][0]; native.getProjectCheckReceipt.mockResolvedValue(receipt(original));
    native.getProjectCheckCatalog.mockResolvedValue({ ...catalog("empty"), projectId: id(99), projectRevision: 8 });
    page.rerender(<ProjectChecks {...props(native)} projectId={id(99)} projectRevision={8} projectName="Project B" />); await refresh(); await click("Check saved check outcome");
    expect(screen.getByRole("region", { name: "Saved check receipt" })).toHaveTextContent("Project A");
    expect(screen.getByText("No check definitions saved.")).toBeInTheDocument(); expect(screen.queryByText("pnpm")).not.toBeInTheDocument();
    expect(native.changeProjectCheckCatalog).toHaveBeenCalledTimes(1); expect(screen.getByRole("button", { name: "New check definition" })).toBeDisabled();
  });
  it.each(["success", "failure"])("retains in-flight ownership across remount and handles %s without duplicate mutation", async outcome => {
    const native = api(); const pending = deferred<ProjectCheckReceipt>(); native.changeProjectCheckCatalog.mockReturnValue(pending.promise);
    const first = render(<ProjectChecks {...props(native)} />); await refresh(); await approve(); const original = native.changeProjectCheckCatalog.mock.calls[0][0]; first.unmount();
    render(<ProjectChecks {...props(native)} />); expect(screen.getByRole("button", { name: "Check saved check outcome" })).toBeDisabled();
    await act(async () => outcome === "success" ? pending.resolve(receipt(original)) : pending.reject("lost secret"));
    if (outcome === "success") expect(screen.getByRole("region", { name: "Saved check receipt" })).toBeInTheDocument();
    else expect(screen.getByRole("button", { name: "Check saved check outcome" })).toBeEnabled();
    expect(native.changeProjectCheckCatalog).toHaveBeenCalledTimes(1); expect(native.getProjectCheckCatalog).toHaveBeenCalledTimes(1);
  });
  it("rejects a mismatched saved receipt and retains the original pending identity", async () => {
    const native = api(); native.changeProjectCheckCatalog.mockRejectedValueOnce("lost"); render(<ProjectChecks {...props(native)} />); await refresh(); await approve();
    const original = native.changeProjectCheckCatalog.mock.calls[0][0]; native.getProjectCheckReceipt.mockResolvedValue({ ...receipt(original), commandId: id(99) });
    await click("Check saved check outcome"); expect(screen.getByRole("region", { name: "Pending check request" })).toHaveTextContent(original.commandId);
    expect(screen.queryByRole("button", { name: "Retry exact check request" })).not.toBeInTheDocument();
  });
  it("retires only after fresh absence and preserves an unresolved summary while requiring a new catalog read", async () => {
    const native = api(); native.changeProjectCheckCatalog.mockRejectedValueOnce("lost"); render(<ProjectChecks {...props(native)} />); await refresh(); await approve();
    expect(screen.queryByRole("button", { name: "Retire local check retry" })).not.toBeInTheDocument();
    await click("Check saved check outcome"); await click("Retire local check retry");
    expect(screen.getByText(/Last unresolved local retry retired/)).toBeInTheDocument(); expect(screen.getByRole("button", { name: "New check definition" })).toBeDisabled();
    expect(native.changeProjectCheckCatalog).toHaveBeenCalledTimes(1);
  });
  it("pins history to the displayed version and replaces pages without retaining old definitions", async () => {
    const native = api(catalog("draft", 64)); native.getProjectCheckHistory.mockImplementation(async request => history(request.beforeRevision, 64));
    render(<ProjectChecks {...props(native)} />); await refresh(); await click("Read definition history");
    expect(native.getProjectCheckHistory).toHaveBeenNthCalledWith(1, { projectId: project, checkId, beforeRevision: 65, limit: 16 });
    for (let n = 0; n < 3; n++) { expect(within(screen.getByRole("region", { name: "Saved check definition history" })).getAllByRole("article")).toHaveLength(16); await click("Older definition versions"); }
    expect(screen.queryByRole("heading", { name: "Version 64" })).not.toBeInTheDocument(); expect(screen.getByRole("heading", { name: "Version 1" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Older definition versions" })).not.toBeInTheDocument();
  });
  it("retains a valid history page after an omitted-version response and invalidates approval on observed revocation", async () => {
    const native = api(catalog("approved")); render(<ProjectChecks {...props(native)} />); await refresh(); await click("Read definition history");
    native.getProjectCheckHistory.mockResolvedValueOnce({ ...history(), items: [] }); await click("Read definition history");
    expect(screen.getByText(/previous history page is retained/)).toBeInTheDocument(); expect(screen.getByRole("heading", { name: "Version 1" })).toBeInTheDocument();
    const revoked = history(); revoked.items[0].revoked = true; native.getProjectCheckHistory.mockResolvedValueOnce(revoked); await click("Read definition history");
    expect(screen.getByRole("button", { name: "Disable check approval" })).toBeDisabled(); expect(screen.getByRole("heading", { name: "Version 1 · permanently revoked" })).toBeInTheDocument();
  });
  it.each(["revocation", "newer version"])("fences a pending old catalog reply after history observes %s", async kind => {
    const native = api(catalog("approved")); render(<ProjectChecks {...props(native)} />); await refresh();
    const old = deferred<ProjectCheckCatalogView>(); native.getProjectCheckCatalog.mockReturnValueOnce(old.promise); await refresh();
    const changed = history(); if (kind === "revocation") changed.items[0].revoked = true; else changed.items[0].current = false;
    native.getProjectCheckHistory.mockResolvedValueOnce(changed); await click("Read definition history");
    await act(async () => old.resolve(catalog("approved")));
    expect(screen.getByRole("button", { name: "Disable check approval" })).toBeDisabled();
    await refresh(); expect(screen.getByRole("button", { name: "Disable check approval" })).toBeDisabled();
    expect(screen.getByText(/current check catalog could not be verified/)).toBeInTheDocument();
    expect(native.changeProjectCheckCatalog).not.toHaveBeenCalled();
  });
  it("retains known revocation across replacement history pages and rejects a downgrade", async () => {
    const native = api(catalog("approved")); const revoked = history(); revoked.items[0].revoked = true;
    native.getProjectCheckHistory.mockResolvedValueOnce(revoked).mockResolvedValueOnce(history());
    render(<ProjectChecks {...props(native)} />); await refresh(); await click("Read definition history"); await click("Read definition history");
    expect(screen.getByText(/previous history page is retained/)).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Version 1 · permanently revoked" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Disable check approval" })).toBeDisabled();
  });
  it("ignores late history after project navigation", async () => {
    const native = api(); const pending = deferred<ReturnType<typeof history>>(); native.getProjectCheckHistory.mockReturnValue(pending.promise);
    const page = render(<ProjectChecks {...props(native)} />); await refresh(); await click("Read definition history");
    page.rerender(<ProjectChecks {...props(native)} projectId={id(99)} projectRevision={8} projectName="Project B" />);
    await act(async () => pending.resolve(history())); expect(screen.queryByRole("region", { name: "Saved check definition history" })).not.toBeInTheDocument();
  });
  it("renders untrusted command text as escaped text and never as executable markup", async () => {
    const value = catalog(); value.checks[0].version.definition.program = "<img src=x onerror=alert(1)>";
    const native = api(value); render(<ProjectChecks {...props(native)} />); await refresh();
    expect(screen.getByText("<img src=x onerror=alert(1)>")).toBeInTheDocument(); expect(document.querySelector("img")).toBeNull();
  });
  it("keeps browser and no-project controls unavailable", async () => {
    const native = api(); const page = render(<ProjectChecks {...props(native)} projectId={null} />); expect(screen.getByRole("button", { name: "Refresh check catalog" })).toBeDisabled();
    page.rerender(<ProjectChecks {...props(native)} api={{ ...native, transport: "browser-preview" }} />);
    expect(screen.getByRole("button", { name: "Refresh check catalog" })).toBeDisabled(); expect(native.getProjectCheckCatalog).not.toHaveBeenCalled();
  });
});
