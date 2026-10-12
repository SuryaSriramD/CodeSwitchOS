import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type {
  ConnectionObservation,
  ConnectionRegistry,
  ProviderConnection,
} from "@codeswitchos/shared";
import { Connections } from "./Connections";
import { createDemoApi } from "./demo";

const observation: ConnectionObservation = {
  provider: "claude",
  installed: true,
  version: "2.fixture",
  authentication: "authenticated",
  authMode: "subscription",
  accountFingerprint: "account-a-fingerprint",
  accountLabel: "Developer A",
  observedAt: "2026-09-15T10:00:00Z",
  billingSource: "unknown",
  credentialPrecedenceVerified: false,
  executionEligible: false,
  detail: "Explicit native status check. Billing is unqualified.",
};
const connection: ProviderConnection = {
  id: "connection-claude",
  provider: "claude",
  accountFingerprint: "account-a-fingerprint",
  accountLabel: "Developer A",
  authMode: "subscription",
  version: "2.fixture",
  connectedAt: "2026-09-15T10:00:00Z",
  lastObservedAt: "2026-09-15T10:00:00Z",
  status: "connected",
  generation: 1,
  executionEligible: false,
  detail: "App metadata only.",
};

async function renderConnections(
  registry: ConnectionRegistry = { revision: 41, connections: [] },
  observed = observation,
) {
  const api = createDemoApi();
  Object.defineProperty(api, "transport", { value: "native" });
  api.getConnections = vi.fn().mockResolvedValue(registry);
  api.getRuntimeInspectionHistory = vi.fn().mockResolvedValue({ items: [], nextBeforeSequence: null });
  api.inspectConnection = vi.fn().mockResolvedValue(observed);
  api.connectProvider = vi
    .fn()
    .mockResolvedValue({
      revision: registry.revision + 1,
      connections: [connection],
    });
  api.disconnectProvider = vi
    .fn()
    .mockResolvedValue({
      revision: registry.revision + 2,
      connections: [{ ...connection, status: "disconnected", generation: 2 }],
    });
  const user = userEvent.setup();
  render(
    <Connections
      api={api}
      readiness={[]}
      error={null}
      onRefresh={vi.fn()}
      browser={false}
    />,
  );
  const card = screen.getByRole("article", { name: "Claude Code connection" });
  await waitFor(() =>
    expect(
      within(card).getByRole("button", { name: "Check native account" }),
    ).toBeEnabled(),
  );
  return { api, user, card };
}

describe("native account binding workflow", () => {
  it("loads metadata without inspecting accounts and binds only the explicitly previewed account", async () => {
    const { api, user, card } = await renderConnections();
    expect(api.getConnections).toHaveBeenCalledTimes(1);
    expect(api.inspectConnection).not.toHaveBeenCalled();
    expect(api.connectProvider).not.toHaveBeenCalled();
    await user.click(
      within(card).getByRole("button", { name: "Check native account" }),
    );
    const preview = await within(card).findByRole("region", {
      name: "Claude Code account preview",
    });
    expect(within(preview).getByText("Developer A")).toBeInTheDocument();
    expect(
      within(preview).getByText("account-a-fingerprint"),
    ).toBeInTheDocument();
    expect(
      within(preview).getByText("Subscription (reported)"),
    ).toBeInTheDocument();
    expect(within(preview).getByText("Unverified")).toBeInTheDocument();
    expect(api.connectProvider).not.toHaveBeenCalled();
    await user.click(
      within(preview).getByRole("button", { name: "Connect this account" }),
    );
    await screen.findByRole("status");
    expect(api.connectProvider).toHaveBeenCalledExactlyOnceWith(
      {
        provider: "claude",
        expectedFingerprint: "account-a-fingerprint",
        expectedRuntimeVersion: "2.fixture",
      },
      41,
    );
    expect(within(card).getByText("connected")).toBeInTheDocument();
    expect(within(card).getByText("Execution unavailable")).toBeInTheDocument();
    expect(api.inspectConnection).toHaveBeenCalledTimes(1);

    await user.click(
      within(card).getByRole("button", { name: "Disconnect app binding" }),
    );
    await waitFor(() =>
      expect(within(card).getByText("disconnected")).toBeInTheDocument(),
    );
    expect(api.disconnectProvider).toHaveBeenCalledExactlyOnceWith(
      "claude",
      42,
    );
    expect(api.inspectConnection).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("status")).toHaveTextContent(
      "The official runtime has not been logged out",
    );
    expect(within(card).getByText("Previous app binding")).toBeInTheDocument();
  });

  it("requires explicit replacement confirmation and clears a stale account preview after rejection", async () => {
    const { api, user, card } = await renderConnections(
      { revision: 8, connections: [connection] },
      {
        ...observation,
        accountFingerprint: "account-b-fingerprint",
        accountLabel: "Developer B",
      },
    );
    api.connectProvider = vi
      .fn()
      .mockRejectedValue(
        new Error("The native account changed since preview. Check again."),
      );
    await user.click(
      within(card).getByRole("button", { name: "Check native account" }),
    );
    const preview = await within(card).findByRole("region", {
      name: "Claude Code account preview",
    });
    expect(
      within(preview).getByText("Replacement requires confirmation"),
    ).toBeInTheDocument();
    expect(within(preview).getByText("Developer A")).toBeInTheDocument();
    expect(within(preview).getByText("Developer B")).toBeInTheDocument();
    expect(api.connectProvider).not.toHaveBeenCalled();
    await user.click(
      within(preview).getByRole("button", { name: "Replace current account" }),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "native account changed since preview",
    );
    await waitFor(() =>
      expect(
        within(card).queryByRole("region", {
          name: "Claude Code account preview",
        }),
      ).not.toBeInTheDocument(),
    );
    expect(api.connectProvider).toHaveBeenCalledExactlyOnceWith(
      {
        provider: "claude",
        expectedFingerprint: "account-b-fingerprint",
        expectedRuntimeVersion: "2.fixture",
      },
      8,
    );
    expect(api.getConnections).toHaveBeenCalledTimes(2);
    expect(api.inspectConnection).toHaveBeenCalledTimes(1);
    expect(within(card).getByText("Developer A")).toBeInTheDocument();
    expect(within(card).getByText("Execution unavailable")).toBeInTheDocument();
  });

  it.each([
    [
      { ...observation, authMode: "apiOrCloud" as const },
      /API or cloud credentials cannot/,
    ],
    [{ ...observation, accountFingerprint: null }, /stable account identity/],
    [
      { ...observation, authentication: "unauthenticated" as const },
      /has not reported an authenticated account/,
    ],
    [
      { ...observation, authMode: "unknown" as const },
      /has not identified subscription authentication/,
    ],
    [
      { ...observation, version: null },
      /versioned official runtime is required/,
    ],
  ])(
    "blocks account binding when the observation is insufficient (%#)",
    async (observed, reason) => {
      const { api, user, card } = await renderConnections(undefined, observed);
      await user.click(
        within(card).getByRole("button", { name: "Check native account" }),
      );
      const preview = await within(card).findByRole("region", {
        name: "Claude Code account preview",
      });
      expect(within(preview).getByText(reason)).toBeInTheDocument();
      expect(
        within(preview).queryByRole("button", { name: "Connect this account" }),
      ).not.toBeInTheDocument();
      expect(api.connectProvider).not.toHaveBeenCalled();
    },
  );

  it("shows native inspection failure without introducing a sample account", async () => {
    const { api, user, card } = await renderConnections();
    api.inspectConnection = vi
      .fn()
      .mockRejectedValue(new Error("Native account status timed out"));
    await user.click(
      within(card).getByRole("button", { name: "Check native account" }),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Native account status timed out",
    );
    expect(
      within(card).queryByRole("region", {
        name: "Claude Code account preview",
      }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText(/Example Claude account/),
    ).not.toBeInTheDocument();
    expect(api.connectProvider).not.toHaveBeenCalled();
  });

  it("labels browser account operations as fixtures and preserves their memory-only boundary", async () => {
    const api = createDemoApi();
    const user = userEvent.setup();
    render(
      <Connections
        api={api}
        readiness={[]}
        error={null}
        onRefresh={vi.fn()}
        browser
      />,
    );
    const card = screen.getByRole("article", {
      name: "Claude Code connection",
    });
    await waitFor(() =>
      expect(
        within(card).getByRole("button", { name: "Check sample account" }),
      ).toBeEnabled(),
    );
    expect(
      screen.queryByRole("button", { name: "Check native account" }),
    ).not.toBeInTheDocument();
    await user.click(
      within(card).getByRole("button", { name: "Check sample account" }),
    );
    await within(card).findByText("Example Claude account (fixture)");
    await user.click(
      within(card).getByRole("button", { name: "Connect this account" }),
    );
    await screen.findByRole("status");
    expect((await api.getConnections()).connections[0].executionEligible).toBe(
      false,
    );
    expect((await api.getSnapshot()).revision).toBe(0);
    expect((await createDemoApi().getConnections()).connections).toEqual([]);
  });
});

it("keeps preserved history explicitly historical when current provider bindings are unavailable", async () => {
  const api = createDemoApi();
  api.getConnections = vi.fn().mockRejectedValue(new Error("Current provider activation requires recovery"));
  api.getConnectionHistory = vi.fn().mockResolvedValue({
    historical: true,
    entries: [{ original: "original-record", registry: { revision: 9, connections: [connection] } }],
    throughRevision: 9, nextRevision: null,
    omissions: ["Historical records do not establish current status."],
  });
  api.inspectConnection = vi.fn();
  api.connectProvider = vi.fn();
  render(<Connections api={api} readiness={[]} error={null} onRefresh={vi.fn()} browser={false} />);
  await screen.findByText("Current provider activation requires recovery");
  const card = screen.getByRole("article", { name: "Claude Code connection" });
  expect(within(card).getByText("Unavailable")).toBeInTheDocument();
  expect(within(card).getByRole("button", {name:"Check native account"})).toBeDisabled();
  await userEvent.click(screen.getByRole("button", {name:"Read preserved binding history"}));
  const history = screen.getByRole("region", {name:"Historical provider bindings"});
  expect(await within(history).findByText("Historical revision 9")).toBeInTheDocument();
  expect(within(history).getByText(/Recorded connected/)).toBeInTheDocument();
  expect(within(card).queryByText("connected")).not.toBeInTheDocument();
  expect(api.inspectConnection).not.toHaveBeenCalled();
  expect(api.connectProvider).not.toHaveBeenCalled();
});

it("retains one history page and ignores a reply from a replaced native source", async () => {
  const first = createDemoApi();
  const second = createDemoApi();
  first.getConnections = second.getConnections = vi.fn().mockRejectedValue(new Error("Current unavailable"));
  let finish!: (page: import("@codeswitchos/shared").ConnectionHistoryPage) => void;
  first.getConnectionHistory = vi.fn().mockReturnValue(new Promise(resolve => { finish = resolve; }));
  second.getConnectionHistory = vi.fn()
    .mockResolvedValueOnce({historical:true, entries:[{original:"new-one",registry:{revision:1,connections:[]}}],throughRevision:9,nextRevision:1,omissions:[]})
    .mockResolvedValueOnce({historical:true, entries:[{original:"new-nine",registry:{revision:9,connections:[]}}],throughRevision:9,nextRevision:null,omissions:[]});
  const view = render(<Connections api={first} readiness={[]} error={null} onRefresh={vi.fn()} browser={false} />);
  await userEvent.click(screen.getByRole("button", {name:"Read preserved binding history"}));
  view.rerender(<Connections api={second} readiness={[]} error={null} onRefresh={vi.fn()} browser={false} />);
  await userEvent.click(screen.getByRole("button", {name:"Read preserved binding history"}));
  expect(await screen.findByText("Historical revision 1")).toBeInTheDocument();
  finish({historical:true,entries:[{original:"old-source",registry:{revision:77,connections:[connection]}}],throughRevision:77,nextRevision:null,omissions:[]});
  await userEvent.click(screen.getByRole("button", {name:"Read next history page"}));
  expect(await screen.findByText("Historical revision 9")).toBeInTheDocument();
  expect(screen.queryByText("Historical revision 1")).not.toBeInTheDocument();
  expect(screen.queryByText("Historical revision 77")).not.toBeInTheDocument();
  expect(second.getConnectionHistory).toHaveBeenNthCalledWith(2,{afterRevision:1,throughRevision:9});
});
