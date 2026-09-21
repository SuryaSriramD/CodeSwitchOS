import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { CoordinatorApi, ExperimentSigningPreflight } from "@codeswitchos/shared";
import { SigningSetup, validateSigningInspection } from "./SigningSetup";
import { Connections } from "./Connections";
import { createDemoApi } from "./demo";

const compatible = (): ExperimentSigningPreflight => ({ state: "metadataCompatibleUnverified", reasons: [], readOnly: true, keychainAcceptanceObserved: false, executionAvailable: false });
const unavailable = (): ExperimentSigningPreflight => ({ ...compatible(), state: "knownUnavailable", reasons: ["exactPrivateAccessGroupMissing"] });
const apiFixture = () => ({ transport: "native" as const, inspectExperimentSigning: vi.fn<CoordinatorApi["inspectExperimentSigning"]>().mockResolvedValue(compatible()) });
const button = () => screen.getByRole("button", { name: "Inspect signing setup" });
function deferred<T>() { let resolve!: (value: T) => void; let reject!: (reason: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }

describe("explicit signing setup inspection", () => {
  it("reads only on request and never labels compatible metadata as ready", async () => {
    const api = apiFixture(); render(<SigningSetup api={api} browser={false} />);
    expect(api.inspectExperimentSigning).not.toHaveBeenCalled();
    expect(screen.getByText("No signing inspection has been requested.")).toBeInTheDocument();
    await userEvent.click(button());
    expect(api.inspectExperimentSigning).toHaveBeenCalledExactlyOnceWith();
    expect(screen.getByRole("heading", { name: "Metadata compatible; Keychain access unverified" })).toBeInTheDocument();
    expect(screen.queryByText(/^ready$/i)).not.toBeInTheDocument();
    expect(screen.getByText(/Inspection grants no qualification or execution authority/)).toBeInTheDocument();
  });

  it("renders fixed explanations for unavailable signing metadata", async () => {
    const api = apiFixture(); api.inspectExperimentSigning.mockResolvedValue({ ...unavailable(), reasons: ["applicationIdentifierMissing", "accessGroupsMissing"] });
    render(<SigningSetup api={api} browser={false} />); await userEvent.click(button());
    expect(screen.getByRole("heading", { name: "Signing requirements unavailable" })).toBeInTheDocument();
    expect(screen.getByText("The app's signed application identifier is missing.")).toBeInTheDocument();
    expect(screen.getByText("The app's signed Keychain access groups are missing.")).toBeInTheDocument();
  });

  it("retains the last verified result and its time after errors and remount without reinspection", async () => {
    const api = apiFixture(); const view = render(<SigningSetup api={api} browser={false} />);
    await userEvent.click(button()); const before = document.querySelector("time")!.dateTime;
    api.inspectExperimentSigning.mockRejectedValue(new Error("raw entitlement /private/secret"));
    await userEvent.click(button());
    expect(screen.getByRole("alert")).toHaveTextContent("could not be verified");
    expect(screen.getByRole("heading", { name: "Metadata compatible; Keychain access unverified" })).toBeInTheDocument();
    expect(document.querySelector("time")!.dateTime).toBe(before);
    expect(screen.queryByText(/private\/secret/)).not.toBeInTheDocument();
    view.unmount(); render(<SigningSetup api={api} browser={false} />);
    expect(screen.getByRole("heading", { name: "Metadata compatible; Keychain access unverified" })).toBeInTheDocument();
    expect(document.querySelector("time")!.dateTime).toBe(before);
    expect(api.inspectExperimentSigning).toHaveBeenCalledTimes(2);
  });

  it("preserves unavailable facts after a malformed favorable response", async () => {
    const api = apiFixture(); api.inspectExperimentSigning.mockResolvedValue(unavailable());
    render(<SigningSetup api={api} browser={false} />); await userEvent.click(button());
    api.inspectExperimentSigning.mockResolvedValue({ ...compatible(), executionAvailable: true } as unknown as ExperimentSigningPreflight);
    await userEvent.click(button());
    expect(screen.getByRole("alert")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Signing requirements unavailable" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Metadata compatible; Keychain access unverified" })).not.toBeInTheDocument();
  });

  it("does not start a second read while a request is pending", async () => {
    const api = apiFixture(); const wait = deferred<ExperimentSigningPreflight>(); api.inspectExperimentSigning.mockReturnValue(wait.promise);
    render(<SigningSetup api={api} browser={false} />); const start = button(); fireEvent.click(start); fireEvent.click(start);
    expect(api.inspectExperimentSigning).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "Inspecting signing setup…" })).toBeDisabled();
    await act(async () => wait.resolve(compatible())); expect(button()).toBeEnabled();
  });

  it("rejects late results from an old API without replacing the new API result", async () => {
    const old = apiFixture(); const next = apiFixture(); next.inspectExperimentSigning.mockResolvedValue(unavailable());
    const wait = deferred<ExperimentSigningPreflight>(); old.inspectExperimentSigning.mockReturnValue(wait.promise);
    const view = render(<SigningSetup api={old} browser={false} />); await userEvent.click(button());
    view.rerender(<SigningSetup api={next} browser={false} />); await userEvent.click(button());
    await act(async () => wait.resolve(compatible()));
    expect(screen.getByRole("heading", { name: "Signing requirements unavailable" })).toBeInTheDocument();
    view.rerender(<SigningSetup api={old} browser={false} />);
    expect(screen.getByText("No signing inspection has been requested.")).toBeInTheDocument();
  });

  it.each(["browser prop", "API transport"])("fences a pending native response after a %s mode change", async mode => {
    const api: { transport: CoordinatorApi["transport"]; inspectExperimentSigning: ReturnType<typeof apiFixture>["inspectExperimentSigning"] } = apiFixture();
    const wait = deferred<ExperimentSigningPreflight>(); api.inspectExperimentSigning.mockReturnValue(wait.promise);
    const view = render(<SigningSetup api={api} browser={false} />); await userEvent.click(button());
    if (mode === "API transport") api.transport = "browser-preview";
    view.rerender(<SigningSetup api={api} browser={mode === "browser prop"} />);
    await act(async () => wait.resolve(compatible())); expect(button()).toBeDisabled();
    api.transport = "native"; view.rerender(<SigningSetup api={api} browser={false} />);
    expect(screen.getByText("No signing inspection has been requested.")).toBeInTheDocument();
    expect(api.inspectExperimentSigning).toHaveBeenCalledTimes(1);
  });

  it.each(["success", "failure"])("ignores a late %s after leaving Connections and keeps the prior cached result", async outcome => {
    const api = apiFixture(); api.inspectExperimentSigning.mockResolvedValue(unavailable());
    const view = render(<SigningSetup api={api} browser={false} />); await userEvent.click(button());
    const wait = deferred<ExperimentSigningPreflight>(); api.inspectExperimentSigning.mockReturnValue(wait.promise);
    await userEvent.click(button()); view.unmount();
    await act(async () => outcome === "success" ? wait.resolve(compatible()) : wait.reject("raw late error"));
    render(<SigningSetup api={api} browser={false} />);
    expect(screen.getByRole("heading", { name: "Signing requirements unavailable" })).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(api.inspectExperimentSigning).toHaveBeenCalledTimes(2);
  });

  it("does not call the API in browser preview", () => {
    const api = apiFixture(); render(<SigningSetup api={api} browser />);
    fireEvent.click(button()); expect(button()).toBeDisabled(); expect(api.inspectExperimentSigning).not.toHaveBeenCalled();
  });

  it("places inspection beside experiment metadata with no automatic signing request", async () => {
    const api = createDemoApi(); Object.defineProperty(api, "transport", { value: "native" });
    const inspect = vi.spyOn(api, "inspectExperimentSigning").mockResolvedValue(compatible());
    const reservation = vi.spyOn(api, "getQualificationExperiments"); const journal = vi.spyOn(api, "getExperimentWorkspace");
    render(<Connections api={api} readiness={[]} error={null} onRefresh={vi.fn()} browser={false} />);
    const panel = screen.getByRole("region", { name: "Signing setup inspection" });
    expect(inspect).not.toHaveBeenCalled(); expect(reservation).not.toHaveBeenCalled(); expect(journal).not.toHaveBeenCalled();
    await userEvent.click(within(panel).getByRole("button", { name: "Inspect signing setup" }));
    expect(inspect).toHaveBeenCalledTimes(1); expect(reservation).not.toHaveBeenCalled(); expect(journal).not.toHaveBeenCalled();
  });
});

describe("bounded signing response validation", () => {
  it.each([
    null, [], {}, { ...compatible(), state: "ready" }, { ...compatible(), readOnly: false },
    { ...compatible(), keychainAcceptanceObserved: true }, { ...compatible(), executionAvailable: true },
    { ...compatible(), reasons: ["metadataReadUnavailable"] }, { ...unavailable(), reasons: [] },
    { ...unavailable(), reasons: ["unknownReason"] }, { ...unavailable(), reasons: ["accessGroupsMissing", "accessGroupsMissing"] },
    { ...unavailable(), reasons: Array(8).fill("accessGroupsMissing") }, { ...unavailable(), reasons: "accessGroupsMissing" },
    { ...compatible(), applicationIdentifier: "untrusted raw entitlement" },
  ])("rejects inconsistent or unbounded payload %#", value => {
    expect(() => validateSigningInspection(value)).toThrow("could not be verified");
  });
  it("copies only verified presentation facts and detaches mutable arrays", () => {
    const input = unavailable(); const result = validateSigningInspection(input);
    input.reasons.length = 0; expect(result.reasons).toEqual(["exactPrivateAccessGroupMissing"]);
    expect(result).toEqual(unavailable());
  });
});
