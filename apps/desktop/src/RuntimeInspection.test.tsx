import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { CodexRuntimeInspection, InspectCodexRuntimeRequest, RuntimeInspectionHistoryPage, RuntimeInspectionHistoryRequest, RuntimeInspectionRecord } from "@codeswitchos/shared";
import { createDemoApi } from "./demo";
import { RuntimeInspection } from "./RuntimeInspection";

const observation: CodexRuntimeInspection = {
  provider: "codex", observedAt: "2026-09-16T10:00:00Z", runtimeVersion: "codex-cli 0.153.4",
  inspectionCwd: "/", inspectionDigest: "b".repeat(64), executionEligible: false,
  credentialPrecedenceVerified: false,
  executable: { path: "/fixture/codex", sha256: "a".repeat(64), sizeBytes: 100, device: "1", inode: "2",
    fileMode: 33261, modifiedAtNs: "1:000000000", changedAtNs: "1:000000000" },
  environment: { credentialOverridesPresent: false, providerEndpointOverridesPresent: false, runtimeHomeOverridePresent: false },
  configuration: { sandbox: "readOnly", approval: "onRequest", forcedLogin: "chatgpt", modelProvider: "openai",
    workspaceNetworkAccess: null, customProvidersPresent: null, mcpConfigurationPresent: null, hooksConfigurationPresent: null },
  connection: { provider: "codex", installed: true, version: "codex-cli 0.153.4", authentication: "authenticated",
    authMode: "subscription", accountFingerprint: "c".repeat(64), accountLabel: "Fixture account",
    observedAt: "2026-09-16T10:00:00Z", billingSource: "unknown", credentialPrecedenceVerified: false,
    executionEligible: false, detail: "Installation observation only." },
  limitations: ["installationScopeOnly", "partialConfiguration", "measuredFileOnly", "accountIdentityIncomplete",
    "credentialPrecedenceUnverified", "chargeExposureUnknown", "containmentUnverified", "lifecycleUnverified"],
};

const record = (commandId = "saved-a", fields: Partial<RuntimeInspectionRecord> = {}): RuntimeInspectionRecord => ({
  commandId, sequence: 1, revision: 2, coreInstance: "core-a", coreGeneration: 1,
  startedAt: "2026-09-16T09:59:00Z", completedAt: "2026-09-16T10:00:01Z", state: "completed",
  report: observation, issue: null, sources: [{ commandId: "source-command", eventId: "event-a", eventSequence: 4, revision: 2, kind: "runtimeInspectionCompleted" }],
  executionEligible: false, ...fields,
});
const page = (items: RuntimeInspectionRecord[] = [], nextBeforeSequence: number | null = null): RuntimeInspectionHistoryPage => ({ items, nextBeforeSequence });
const native = () => ({
  ...createDemoApi(), transport: "native" as const,
  inspectCodexRuntime: vi.fn<(input: InspectCodexRuntimeRequest) => Promise<RuntimeInspectionRecord>>(async input => record(input.commandId)),
  getRuntimeInspection: vi.fn<(input: InspectCodexRuntimeRequest) => Promise<RuntimeInspectionRecord | null>>().mockResolvedValue(null),
  getRuntimeInspectionHistory: vi.fn<(input: RuntimeInspectionHistoryRequest) => Promise<RuntimeInspectionHistoryPage>>().mockResolvedValue(page()),
  connectProvider: vi.fn(),
});
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

describe("durable runtime inspection", () => {
  it("loads saved observations on mount without probing or enabling execution", async () => {
    const api = native(); api.getRuntimeInspectionHistory.mockResolvedValue(page([record()]));
    render(<RuntimeInspection api={api} browser={false} />);
    const saved = await screen.findByRole("article", { name: "Saved inspection" });
    expect(api.getRuntimeInspectionHistory).toHaveBeenCalledExactlyOnceWith({ beforeSequence: null, limit: 16 });
    expect(within(saved).getByText("Latest saved inspection")).toBeInTheDocument();
    expect(within(saved).getByText(observation.observedAt)).toBeInTheDocument();
    expect(within(saved).getByText(/Installation settings at/)).toBeInTheDocument();
    expect(screen.queryByText("Inspection requested in this session")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Run|Enable|Enroll/ })).not.toBeInTheDocument();
    expect(api.inspectCodexRuntime).not.toHaveBeenCalled();
    expect(api.connectProvider).not.toHaveBeenCalled();
  });

  it("starts an inspection only from explicit intent and labels its source separately", async () => {
    const api = native(); render(<RuntimeInspection api={api} browser={false} />);
    await screen.findByText("No saved inspections on this page.");
    expect(api.inspectCodexRuntime).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Inspect Codex runtime" }));
    const current = await screen.findByRole("article", { name: "Inspection request" });
    expect(within(current).getByText("Observation returned in this session")).toBeInTheDocument();
    expect(within(current).getByText(/This response may be an existing saved result/)).toBeInTheDocument();
    expect(within(current).getByText("Read only (reported)")).toBeInTheDocument();
    expect(api.inspectCodexRuntime).toHaveBeenCalledExactlyOnceWith({ commandId: expect.any(String) });
    expect(Object.keys(api.inspectCodexRuntime.mock.calls[0][0])).toEqual(["commandId"]);
    expect(api.connectProvider).not.toHaveBeenCalled();
  });

  it("performs neither saved reads nor probes in browser preview", () => {
    const api = native(); render(<RuntimeInspection api={api} browser />);
    expect(screen.getByRole("button", { name: "Inspect Codex runtime" })).toBeDisabled();
    expect(api.getRuntimeInspectionHistory).not.toHaveBeenCalled();
    expect(api.inspectCodexRuntime).not.toHaveBeenCalled();
  });

  it("keeps an earlier successful report when the latest saved inspection failed", async () => {
    const api = native(); api.getRuntimeInspectionHistory.mockResolvedValue(page([
      record("new-failed", { sequence: 2, state: "failed", report: null, issue: "probeFailed" }), record(),
    ]));
    render(<RuntimeInspection api={api} browser={false} />);
    const rows = await screen.findAllByRole("article", { name: "Saved inspection" });
    expect(within(rows[0]).getByText("Latest saved inspection")).toBeInTheDocument();
    expect(within(rows[0]).getByText(/No successful report was recorded/)).toBeInTheDocument();
    expect(within(rows[1]).getByText("Read only (reported)")).toBeInTheDocument();
    expect(api.inspectCodexRuntime).not.toHaveBeenCalled();
  });

  it("retains the exact uncertain command across navigation and resolves it by read only", async () => {
    const api = native(); api.inspectCodexRuntime.mockRejectedValueOnce(new Error("private failure"));
    const first = render(<RuntimeInspection api={api} browser={false} />);
    await userEvent.click(screen.getByRole("button", { name: "Inspect Codex runtime" }));
    await screen.findByText(/The inspection reply is uncertain/);
    const input = api.inspectCodexRuntime.mock.calls[0][0];
    first.unmount(); render(<RuntimeInspection api={api} browser={false} />);
    api.getRuntimeInspection.mockResolvedValue(record(input.commandId));
    await userEvent.click(screen.getByRole("button", { name: "Check saved result" }));
    await screen.findByText("Recovered saved result");
    expect(api.getRuntimeInspection).toHaveBeenCalledExactlyOnceWith(input);
    expect(api.inspectCodexRuntime).toHaveBeenCalledOnce();
    expect(screen.queryByText(/private failure/)).not.toBeInTheDocument();
  });

  it("retries the original inspection command after an uncertain reply and navigation", async () => {
    const api = native(); api.inspectCodexRuntime.mockRejectedValueOnce("lost reply");
    const first = render(<RuntimeInspection api={api} browser={false} />);
    await userEvent.click(screen.getByRole("button", { name: "Inspect Codex runtime" }));
    await screen.findByText(/The inspection reply is uncertain/);
    const original = api.inspectCodexRuntime.mock.calls[0][0];
    first.unmount(); render(<RuntimeInspection api={api} browser={false} />);
    await userEvent.click(screen.getByRole("button", { name: "Retry exact inspection" }));
    expect(api.inspectCodexRuntime.mock.calls[1][0]).toEqual(original);
    await screen.findByText("Inspection report recorded. Execution remains unavailable.");
  });

  it("keeps a blocked inspection single across navigation while history remains independent", async () => {
    const api = native(); const response = deferred<RuntimeInspectionRecord>();
    api.inspectCodexRuntime.mockReturnValueOnce(response.promise);
    const first = render(<RuntimeInspection api={api} browser={false} />);
    await userEvent.click(screen.getByRole("button", { name: "Inspect Codex runtime" }));
    first.unmount(); render(<RuntimeInspection api={api} browser={false} />);
    expect(screen.getByRole("button", { name: "Inspecting runtime…" })).toBeDisabled();
    await waitFor(() => expect(screen.getByRole("button", { name: "Refresh saved inspections" })).toBeEnabled());
    await userEvent.click(screen.getByRole("button", { name: "Refresh saved inspections" }));
    expect(api.getRuntimeInspectionHistory.mock.calls.length).toBeGreaterThanOrEqual(3);
    const request = api.inspectCodexRuntime.mock.calls[0][0];
    await act(async () => response.resolve(record(request.commandId)));
    expect(api.inspectCodexRuntime).toHaveBeenCalledOnce();
    expect(screen.getByText("Inspection report recorded. Execution remains unavailable.")).toBeInTheDocument();
  });

  it("ignores an earlier history response after an explicit persisted result", async () => {
    const api = native(); const old = deferred<RuntimeInspectionHistoryPage>();
    api.getRuntimeInspectionHistory.mockReturnValueOnce(old.promise).mockResolvedValue(page([record("new-history", { sequence: 2 })]));
    render(<RuntimeInspection api={api} browser={false} />);
    await userEvent.click(screen.getByRole("button", { name: "Inspect Codex runtime" }));
    await screen.findByRole("article", { name: "Saved inspection" });
    await act(async () => old.resolve(page([record("outdated-history")])));
    expect(screen.queryByText("outdated-history")).not.toBeInTheDocument();
    expect(screen.getByText("new-history")).toBeInTheDocument();
    expect(screen.getByRole("article", { name: "Inspection request" })).toBeInTheDocument();
  });

  it("discards both old API history and probe replies from the replacement view", async () => {
    const oldApi = native(); const oldHistory = deferred<RuntimeInspectionHistoryPage>(); const oldProbe = deferred<RuntimeInspectionRecord>();
    oldApi.getRuntimeInspectionHistory.mockReturnValue(oldHistory.promise); oldApi.inspectCodexRuntime.mockReturnValue(oldProbe.promise);
    const view = render(<RuntimeInspection api={oldApi} browser={false} />);
    await userEvent.click(screen.getByRole("button", { name: "Inspect Codex runtime" }));
    const newApi = native(); view.rerender(<RuntimeInspection api={newApi} browser={false} />);
    await screen.findByText("No saved inspections on this page.");
    await act(async () => {
      oldHistory.resolve(page([record("old-history")])); oldProbe.resolve(record(oldApi.inspectCodexRuntime.mock.calls[0][0].commandId));
    });
    expect(screen.queryByRole("article")).not.toBeInTheDocument();
    expect(newApi.inspectCodexRuntime).not.toHaveBeenCalled();
  });

  it("paginates independently and retries exactly the failed history boundary", async () => {
    const api = native(); api.getRuntimeInspectionHistory.mockResolvedValueOnce(page([record("first", { sequence: 3 })], 3))
      .mockRejectedValueOnce(new Error("private pagination detail")).mockResolvedValueOnce(page([record("older", { sequence: 2 })]));
    render(<RuntimeInspection api={api} browser={false} />);
    await userEvent.click(await screen.findByRole("button", { name: "Older inspections" }));
    await userEvent.click(await screen.findByRole("button", { name: "Retry history page" }));
    await screen.findByText("older");
    expect(api.getRuntimeInspectionHistory.mock.calls[1][0]).toEqual({ beforeSequence: 3, limit: 16 });
    expect(api.getRuntimeInspectionHistory.mock.calls[2][0]).toEqual(api.getRuntimeInspectionHistory.mock.calls[1][0]);
    expect(screen.queryByText("first")).not.toBeInTheDocument();
    expect(api.inspectCodexRuntime).not.toHaveBeenCalled();
  });

  it.each([
    { executionEligible: true }, { credentialPrecedenceVerified: true }, { inspectionCwd: "/wrong" },
  ])("rejects incompatible saved qualification or scope %j", async fields => {
    const api = native(); api.getRuntimeInspectionHistory.mockResolvedValue(page([record("invalid", { report: { ...observation, ...fields } })]));
    render(<RuntimeInspection api={api} browser={false} />);
    await screen.findByText(/Saved inspection history could not be verified/);
    expect(screen.queryByRole("article")).not.toBeInTheDocument();
  });

  it("rejects an explicit response for a different request without replacing the original retry identity", async () => {
    const api = native(); api.inspectCodexRuntime.mockResolvedValueOnce(record("wrong-command"));
    render(<RuntimeInspection api={api} browser={false} />);
    await userEvent.click(screen.getByRole("button", { name: "Inspect Codex runtime" }));
    await screen.findByText(/The inspection reply is uncertain/);
    await userEvent.click(screen.getByRole("button", { name: "Retry exact inspection" }));
    expect(api.inspectCodexRuntime.mock.calls[1][0]).toEqual(api.inspectCodexRuntime.mock.calls[0][0]);
    expect(screen.queryByText("wrong-command")).not.toBeInTheDocument();
  });

  it("allows a deliberate separate inspection while retaining the prior pending request", async () => {
    const api = native(); api.inspectCodexRuntime.mockImplementationOnce(async input => record(input.commandId, { revision: 1, state: "pending", report: null, completedAt: null }));
    render(<RuntimeInspection api={api} browser={false} />);
    await userEvent.click(screen.getByRole("button", { name: "Inspect Codex runtime" }));
    await screen.findByText(/This does not establish that an inspection is still running/);
    const original = api.inspectCodexRuntime.mock.calls[0][0];
    await userEvent.click(screen.getByRole("button", { name: "Start a separate inspection" }));
    expect(api.inspectCodexRuntime.mock.calls[1][0].commandId).not.toEqual(original.commandId);
    expect(screen.getAllByRole("article", { name: "Inspection request" })).toHaveLength(2);
    await userEvent.click(screen.getByRole("button", { name: "Check saved result" }));
    expect(api.getRuntimeInspection).toHaveBeenCalledExactlyOnceWith(original);
  });

  it("keeps a missing saved outcome unresolved and retries its original command", async () => {
    const api = native(); api.inspectCodexRuntime.mockRejectedValueOnce("lost");
    render(<RuntimeInspection api={api} browser={false} />);
    await userEvent.click(screen.getByRole("button", { name: "Inspect Codex runtime" }));
    await userEvent.click(await screen.findByRole("button", { name: "Check saved result" }));
    await screen.findByText(/No saved outcome was found/);
    await userEvent.click(screen.getByRole("button", { name: "Retry exact inspection" }));
    expect(api.inspectCodexRuntime.mock.calls[1][0]).toEqual(api.inspectCodexRuntime.mock.calls[0][0]);
  });

  it("never restarts historical pending or interrupted records on reopen", async () => {
    const api = native(); api.getRuntimeInspectionHistory.mockResolvedValue(page([
      record("pending", { sequence: 2, revision: 1, state: "pending", report: null, completedAt: null }),
      record("interrupted", { state: "interrupted", report: null, issue: "ownerLost" }),
    ]));
    render(<RuntimeInspection api={api} browser={false} />);
    await screen.findByText(/It will not restart automatically/);
    expect(screen.queryByRole("button", { name: "Retry exact inspection" })).not.toBeInTheDocument();
    expect(api.inspectCodexRuntime).not.toHaveBeenCalled();
    expect(api.getRuntimeInspection).not.toHaveBeenCalled();
  });

  it("rejects oversized and nonadvancing history pages", async () => {
    const api = native(); api.getRuntimeInspectionHistory.mockResolvedValueOnce(page(Array.from({ length: 17 }, (_, i) => record(`row-${i}`, { sequence: 20 - i }))));
    render(<RuntimeInspection api={api} browser={false} />);
    await screen.findByText(/Saved inspection history could not be verified/);
    api.getRuntimeInspectionHistory.mockResolvedValueOnce(page([record("first", { sequence: 3 })], 3));
    await userEvent.click(screen.getByRole("button", { name: "Retry history page" }));
    api.getRuntimeInspectionHistory.mockResolvedValueOnce(page([record("bad", { sequence: 2 })], 3));
    await userEvent.click(await screen.findByRole("button", { name: "Older inspections" }));
    await screen.findByText(/Saved inspection history could not be verified/);
    expect(screen.queryByText("bad")).not.toBeInTheDocument();
  });

  it("keeps read failures independent from an explicit probe", async () => {
    const api = native(); api.getRuntimeInspectionHistory.mockRejectedValue("private history error");
    render(<RuntimeInspection api={api} browser={false} />);
    await screen.findByText(/Saved inspection history could not be verified/);
    await userEvent.click(screen.getByRole("button", { name: "Inspect Codex runtime" }));
    await screen.findByText("Inspection report recorded. Execution remains unavailable.");
    expect(screen.queryByText(/private history error/)).not.toBeInTheDocument();
  });

  it("retains an earlier saved report when a new failed probe cannot refresh history", async () => {
    const api = native(); api.getRuntimeInspectionHistory.mockResolvedValueOnce(page([record("previous-success")])).mockRejectedValue("storage unavailable");
    api.inspectCodexRuntime.mockImplementationOnce(async input => record(input.commandId, { sequence: 2, state: "failed", report: null, issue: "probeFailed" }));
    render(<RuntimeInspection api={api} browser={false} />);
    await screen.findByText("previous-success");
    await userEvent.click(screen.getByRole("button", { name: "Inspect Codex runtime" }));
    await screen.findByText(/Saved inspection history could not be verified/);
    const saved = screen.getByRole("article", { name: "Saved inspection" });
    expect(within(saved).getByText("previous-success")).toBeInTheDocument();
    expect(within(saved).getByText("Read only (reported)")).toBeInTheDocument();
    expect(within(screen.getByRole("article", { name: "Inspection request" })).getByText(/The inspection failed/)).toBeInTheDocument();
  });
});


describe("continuity isolation host observations", () => {
  const host = { scope: "currentProcess", platform: "macos", virtualization: "supported",
    entitlement: "present", provisioning: "nativeGuestOwnerUnavailable", execution: "unavailable" } as const;
  it("shows affirmative host facts with unavailable continuity and no qualification action", async () => {
    const api = native();
    api.getRuntimeInspectionHistory.mockResolvedValue(page([record("host", { report: { ...observation, continuityIsolation: host } })]));
    render(<RuntimeInspection api={api} browser={false} />);
    const section = await screen.findByRole("region", { name: "Continuity isolation prerequisites" });
    expect(within(section).getByText("Supported (observed)")).toBeInTheDocument();
    expect(within(section).getByText("Present for this app process (observed)")).toBeInTheDocument();
    expect(within(section).getByText("Continuity sending remains unavailable")).toBeInTheDocument();
    expect(within(section).getByText("An isolated runtime is not available.")).toBeInTheDocument();
    expect(within(section).getByText(/Native tool chat has separate limits/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Enable|Enroll|Launch|Download|Provision/ })).not.toBeInTheDocument();
    expect(api.inspectCodexRuntime).not.toHaveBeenCalled();
    expect(api.connectProvider).not.toHaveBeenCalled();
  });
  it("keeps absent historical host facts unknown without probing", async () => {
    const api = native(); api.getRuntimeInspectionHistory.mockResolvedValue(page([record()]));
    render(<RuntimeInspection api={api} browser={false} />);
    await screen.findByText("Continuity isolation was not observed in this saved report.");
    expect(screen.queryByRole("region", { name: "Continuity isolation prerequisites" })).not.toBeInTheDocument();
    expect(api.inspectCodexRuntime).not.toHaveBeenCalled();
  });
  it.each([null, { ...host, execution: "eligible" }, { ...host, provisioning: "provisioned" },
    { ...host, entitlement: true }, { ...host, virtualization: ["supported"] }, { ...host, scope: "provider" }, { ...host, token: "untrusted" },
    { ...host, platform: "unsupported" }])("refuses malformed or falsely accepting host reports %j", async changed => {
    const api = native();
    api.getRuntimeInspectionHistory.mockResolvedValue(page([record("invalid-host", {
      report: { ...observation, continuityIsolation: changed } as unknown as CodexRuntimeInspection,
    })]));
    render(<RuntimeInspection api={api} browser={false} />);
    await screen.findByText(/Saved inspection history could not be verified/);
    expect(screen.queryByRole("article")).not.toBeInTheDocument();
    expect(api.inspectCodexRuntime).not.toHaveBeenCalled();
  });
});
