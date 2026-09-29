import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { describe, it, expect } from "vitest";
import type {
  SkillInspection,
  SkillPreview,
  SkillReceipt,
  SkillRegistryPage,
  SkillSaveView,
} from "@codeswitchos/shared";
import { SkillsHub } from "./SkillsHub";
import {
  apiFixture,
  directoryApiFixture,
  directorySelection,
  directorySidecar,
  approved,
  content,
  deferred,
  flags,
  id,
  inspection,
  page,
  preview,
  projectId,
  projectRevision,
  receipt,
  reference,
  selectedFile,
  summary,
} from "./skills-hub-test-fixtures";
const props = { projectId, projectRevision, projectName: "First" };
async function refresh() {
  fireEvent.click(screen.getByRole("button", { name: "Refresh saved skills" }));
  await waitFor(() =>
    expect(
      screen.getByRole("button", { name: "Refresh saved skills" }),
    ).toBeEnabled(),
  );
}
async function pick() {
  fireEvent.click(screen.getByLabelText("Choose portable skill bundle"));
  fireEvent.change(screen.getByLabelText("Choose portable skill bundle"), {
    target: { files: [selectedFile()] },
  });
  // A directory preview may already be present; wait for this portable read.
  await screen.findByRole("heading", { name: "Quarantined preview — skill.json" });
}
async function beginImport() {
  await refresh();
  await pick();
  fireEvent.click(
    screen.getByRole("button", { name: "Import this complete bundle" }),
  );
}
async function choose() {
  await refresh();
  fireEvent.click(screen.getByRole("button", { name: "fixture/complete 1" }));
  // These retained registry tests exercise the pre-existing Worker scope.
  fireEvent.change(screen.getByLabelText("Target role"), { target:{value:"worker"} });
}
describe("Skills Hub persisted registry journey", () => {
  it("performs no native calls on navigation and previews only an explicitly chosen bundle", async () => {
    const api = apiFixture();
    render(<SkillsHub api={api} {...props} />);
    expect(api.getSkills).not.toHaveBeenCalled();
    expect(api.previewSkillBundle).not.toHaveBeenCalled();
    await pick();
    expect(api.previewSkillBundle).toHaveBeenCalledWith({
      scope: { expectedProjectId: projectId, expectedProjectRevision: 7 },
      content,
    });
    expect(api.importSkillBundle).not.toHaveBeenCalled();
    expect(
      screen.getByRole("button", { name: "Import this complete bundle" }),
    ).toBeDisabled();
  });
  it("requires explicit import of the exact retained preview and fresh registry", async () => {
    const api = apiFixture();
    render(<SkillsHub api={api} {...props} />);
    await beginImport();
    await screen.findByText(/Saved import for First/);
    expect(api.importSkillBundle).toHaveBeenCalledOnce();
    expect(api.importSkillBundle.mock.calls[0][0]).toMatchObject({
      scope: { expectedProjectId: projectId, expectedProjectRevision: 7 },
      expectedRegistryRevision: 0,
      previewId: id(2),
      reference,
    });
    expect(api.changeSkillScope).not.toHaveBeenCalled();
    expect(api.inspectSkill).not.toHaveBeenCalled();
  });
  it("retains original failed command across navigation and recovers originating receipt", async () => {
    const api = apiFixture();
    api.importSkillBundle.mockRejectedValue("lost reply");
    const view = render(<SkillsHub api={api} {...props} />);
    await beginImport();
    await screen.findByRole("alert");
    const original = api.importSkillBundle.mock.calls[0][0];
    view.rerender(
      <SkillsHub
        api={api}
        projectId={id(9)}
        projectRevision={8}
        projectName="Second"
      />,
    );
    expect(screen.getByText(/First ·/)).toHaveTextContent(projectId);
    expect(
      screen.getByRole("button", { name: "Retry exact original command" }),
    ).toBeDisabled();
    api.getSkillReceipt.mockResolvedValue(
      receipt({ kind: "import", request: original }),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "Check original receipt" }),
    );
    await screen.findByText(/Saved import for First/);
    expect(api.getSkillReceipt).toHaveBeenCalledWith({
      projectId,
      commandId: original.commandId,
      mutation: { kind: "import", request: original },
    });
    expect(api.importSkillBundle).toHaveBeenCalledOnce();
  });
  it("retries only the exact original payload and preserves it through absence", async () => {
    const api = apiFixture();
    api.importSkillBundle.mockRejectedValueOnce("unavailable");
    render(<SkillsHub api={api} {...props} />);
    await beginImport();
    await screen.findByRole("alert");
    fireEvent.click(
      screen.getByRole("button", { name: "Check original receipt" }),
    );
    await screen.findByRole("button", { name: "Retire absent command" });
    fireEvent.click(
      screen.getByRole("button", { name: "Retry exact original command" }),
    );
    await screen.findByText(/Saved import for First/);
    expect(api.importSkillBundle.mock.calls[1][0]).toEqual(
      api.importSkillBundle.mock.calls[0][0],
    );
  });
  it("never checks absence while a mutation is still running, including after remount", async () => {
    const api = apiFixture(),
      pending = deferred<SkillReceipt>();
    api.importSkillBundle.mockReturnValue(pending.promise);
    const old = render(<SkillsHub api={api} {...props} />);
    await beginImport();
    const original = api.importSkillBundle.mock.calls[0][0];
    old.unmount();
    render(<SkillsHub api={api} {...props} />);
    expect(
      screen.getByRole("button", { name: "Check original receipt" }),
    ).toBeDisabled();
    expect(
      screen.getByLabelText("Choose portable skill bundle"),
    ).toBeDisabled();
    await act(async () =>
      pending.resolve(receipt({ kind: "import", request: original })),
    );
    await screen.findByText(/Saved import for First/);
    expect(api.getSkillReceipt).not.toHaveBeenCalled();
  });
  it("retiring authenticated absence records no success and requires fresh review", async () => {
    const api = apiFixture();
    api.importSkillBundle.mockRejectedValue("failed");
    render(<SkillsHub api={api} {...props} />);
    await beginImport();
    await screen.findByRole("alert");
    fireEvent.click(
      screen.getByRole("button", { name: "Check original receipt" }),
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "Retire absent command" }),
    );
    expect(screen.getByText(/Retired absent command/)).toBeInTheDocument();
    expect(screen.queryByText(/Saved import for/)).not.toBeInTheDocument();
    expect(
      screen.queryByRole("region", { name: "Bundle preview" }),
    ).not.toBeInTheDocument();
  });
  it("drops a file read after project changes before any native preview", async () => {
    const api = apiFixture(),
      pending = deferred<ArrayBuffer>();
    const file = {
      name: "skill.json",
      size: 5,
      arrayBuffer: () => pending.promise,
    } as File;
    const view = render(<SkillsHub api={api} {...props} />);
    fireEvent.click(screen.getByLabelText("Choose portable skill bundle"));
    fireEvent.change(screen.getByLabelText("Choose portable skill bundle"), {
      target: { files: [file] },
    });
    view.rerender(
      <SkillsHub
        api={api}
        projectId={id(9)}
        projectRevision={8}
        projectName="Second"
      />,
    );
    await act(async () =>
      pending.resolve(new TextEncoder().encode("hello").buffer),
    );
    expect(api.previewSkillBundle).not.toHaveBeenCalled();
  });
  it("rejects chooser selection after project or selection revision changes before file read", async () => {
    const api = apiFixture(),
      file = selectedFile();
    const view = render(<SkillsHub api={api} {...props} />);
    fireEvent.click(screen.getByLabelText("Choose portable skill bundle"));
    view.rerender(
      <SkillsHub
        api={api}
        projectId={id(9)}
        projectRevision={8}
        projectName="Second"
      />,
    );
    fireEvent.change(screen.getByLabelText("Choose portable skill bundle"), {
      target: { files: [file] },
    });
    await screen.findByRole("alert");
    expect(file.arrayBuffer).not.toHaveBeenCalled();
    expect(api.previewSkillBundle).not.toHaveBeenCalled();
    expect(api.importSkillBundle).not.toHaveBeenCalled();
  });
  it("rejects late previews after API replacement and preserves API-scoped pending state", async () => {
    const api = apiFixture(),
      p = deferred<SkillPreview>();
    api.previewSkillBundle.mockReturnValue(p.promise);
    const view = render(<SkillsHub api={api} {...props} />);
    fireEvent.click(screen.getByLabelText("Choose portable skill bundle"));
    fireEvent.change(screen.getByLabelText("Choose portable skill bundle"), {
      target: { files: [selectedFile()] },
    });
    await waitFor(() => expect(api.previewSkillBundle).toHaveBeenCalledOnce());
    view.rerender(<SkillsHub api={apiFixture()} {...props} />);
    await act(async () => p.resolve(preview()));
    expect(
      screen.queryByRole("region", { name: "Bundle preview" }),
    ).not.toBeInTheDocument();
  });
  it("keeps prior authenticated list through malformed or failed refresh with controls stale", async () => {
    const api = apiFixture();
    api.getSkills.mockResolvedValue(page(true));
    render(<SkillsHub api={api} {...props} />);
    await choose();
    api.getSkills.mockResolvedValue({ ...page(true), items: [] });
    await refresh();
    await screen.findByRole("alert");
    expect(
      screen.getByRole("button", { name: "fixture/complete 1" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Approve exact desired version" }),
    ).toBeDisabled();
  });
  it("requires static inspection before exact desired approval and never claims effective readiness", async () => {
    const api = apiFixture();
    api.getSkills.mockResolvedValue(page(true));
    render(<SkillsHub api={api} {...props} />);
    await choose();
    expect(
      screen.getByRole("button", { name: "Approve exact desired version" }),
    ).toBeDisabled();
    fireEvent.click(
      screen.getByRole("button", { name: "Inspect declared dependencies" }),
    );
    await screen.findByText("Native compatibility unverified");
    fireEvent.click(
      screen.getByRole("button", { name: "Approve exact desired version" }),
    );
    await screen.findByText(/Saved desired scope for First/);
    expect(api.changeSkillScope.mock.calls[0][0]).toMatchObject({
      reference,
      target: { provider: "codex", role: "worker" },
      inspectionDigest: inspection().inspectionDigest,
      desiredEnabled: true,
      expectedRegistryRevision: 1,
    });
    expect(api.saveSkillBundle).not.toHaveBeenCalled();
  });
  it("disables the exact saved approval without requiring new compatibility inspection", async () => {
    const api = apiFixture();
    api.getSkills.mockResolvedValue({
      ...page(true),
      registryRevision: 2,
      approvals: [approved()],
    });
    render(<SkillsHub api={api} {...props} />);
    await choose();
    fireEvent.click(
      screen.getByRole("button", { name: "Disable desired version" }),
    );
    await screen.findByText(/Saved desired scope for First/);
    expect(api.changeSkillScope.mock.calls[0][0]).toMatchObject({
      desiredEnabled: false,
      reference,
      inspectionDigest: approved().inspectionDigest,
    });
    expect(api.inspectSkill).not.toHaveBeenCalled();
  });
  it("rolls desired selection back only by explicitly approving the chosen older hash", async () => {
    const api = apiFixture();
    const newer = { ...reference, version: "2", bundleHash: "b".repeat(64) };
    api.getSkills.mockResolvedValue({
      ...page(true),
      registryRevision: 3,
      total: 2,
      items: [
        summary,
        {
          ...summary,
          reference: newer,
          sidecar: { ...summary.sidecar, version: "2" },
          importSource: {
            ...summary.importSource,
            commandId: `skill-registry:${projectId}:${id(100)}`,
            eventId: id(101),
            revision: 2,
            eventSequence: 12,
          },
        },
      ],
      approvals: [{ ...approved(), reference: newer }],
    });
    render(<SkillsHub api={api} {...props} />);
    await choose();
    expect(
      screen.getByText(/another exact version is approved/),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Disable desired version" }),
    ).toBeDisabled();
    fireEvent.click(
      screen.getByRole("button", { name: "Inspect declared dependencies" }),
    );
    await screen.findByText("Native compatibility unverified");
    fireEvent.click(
      screen.getByRole("button", { name: "Approve exact desired version" }),
    );
    await screen.findByText(/Saved desired scope for First/);
    expect(api.changeSkillScope.mock.calls[0][0].reference).toEqual(reference);
  });
  it("ignores a late inspection after target changes", async () => {
    const api = apiFixture(),
      p = deferred<SkillInspection>();
    api.getSkills.mockResolvedValue(page(true));
    api.inspectSkill.mockReturnValue(p.promise);
    render(<SkillsHub api={api} {...props} />);
    await choose();
    fireEvent.click(
      screen.getByRole("button", { name: "Inspect declared dependencies" }),
    );
    fireEvent.change(screen.getByLabelText("Target provider"), {
      target: { value: "claude" },
    });
    await act(async () => p.resolve(inspection()));
    expect(
      screen.queryByText("Native compatibility unverified"),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Approve exact desired version" }),
    ).toBeDisabled();
  });
  it("retains the original export across project navigation and displays the chosen basename", async () => {
    const api = apiFixture(),
      pending = deferred<SkillSaveView>();
    api.getSkills.mockResolvedValue(page(true));
    api.saveSkillBundle.mockReturnValue(pending.promise);
    const view = render(<SkillsHub api={api} {...props} />);
    await choose();
    fireEvent.click(
      screen.getByRole("button", { name: "Save complete portable bundle" }),
    );
    const original = api.saveSkillBundle.mock.calls[0][0];
    view.rerender(
      <SkillsHub
        api={api}
        projectId={id(9)}
        projectRevision={8}
        projectName="Second"
      />,
    );
    await act(async () =>
      pending.resolve({
        status: "saved",
        projectId,
        projectRevision,
        registryRevision: 1,
        reference,
        fileName: "my-renamed-skill.json",
        contentHash: "f".repeat(64),
        fileCount: 1,
        rawBytes: 5,
        writtenBytes: 400,
        ...flags,
      }),
    );
    expect(screen.getByText(/Saved my-renamed-skill.json/)).toHaveTextContent(
      "for First",
    );
    expect(original.scope.expectedProjectId).toBe(projectId);
  });

  it("loads every pinned page before desired replacement and preserves exact revision", async () => {
    const api = apiFixture();
    const items = Array.from({ length: 17 }, (_, i) => ({
      ...summary,
      reference: {
        ...reference,
        version: String(i + 1),
        bundleHash: (i + 1).toString(16).padStart(64, "0"),
      },
      sidecar: { ...summary.sidecar, version: String(i + 1) },
      importSource: {
        commandId: `skill-registry:${projectId}:${id(100 + i)}`,
        eventId: id(200 + i),
        eventSequence: 20 + i,
        revision: i + 1,
      },
    }));
    api.getSkills
      .mockResolvedValueOnce({
        ...page(true),
        registryRevision: 17,
        total: 17,
        items: items.slice(0, 16),
        nextAfter: 16,
      })
      .mockResolvedValueOnce({
        ...page(true),
        registryRevision: 17,
        total: 17,
        items: items.slice(16),
        nextAfter: null,
      });
    render(<SkillsHub api={api} {...props} />);
    await choose();
    fireEvent.click(
      screen.getByRole("button", { name: "Inspect declared dependencies" }),
    );
    await screen.findByText("Native compatibility unverified");
    expect(
      screen.getByRole("button", { name: "Approve exact desired version" }),
    ).toBeDisabled();
    fireEvent.click(
      screen.getByRole("button", { name: "Load next saved versions" }),
    );
    await screen.findByRole("button", { name: "fixture/complete 17" });
    expect(api.getSkills.mock.calls[1][0]).toMatchObject({
      expectedRegistryRevision: 17,
      after: 16,
    });
    fireEvent.click(
      screen.getByRole("button", { name: "Inspect declared dependencies" }),
    );
    await screen.findByText("Native compatibility unverified");
    expect(
      screen.getByRole("button", { name: "Approve exact desired version" }),
    ).toBeEnabled();
  });
  it("drops late list replies after project change and keeps browser preview inert", async () => {
    const api = apiFixture(),
      pending = deferred<SkillRegistryPage>();
    api.getSkills.mockReturnValue(pending.promise);
    const view = render(<SkillsHub api={api} {...props} />);
    fireEvent.click(
      screen.getByRole("button", { name: "Refresh saved skills" }),
    );
    view.rerender(
      <SkillsHub api={{ ...api, transport: "browser-preview" }} {...props} />,
    );
    await act(async () => pending.resolve(page(true)));
    expect(
      screen.queryByRole("button", { name: "fixture/complete 1" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Refresh saved skills" }),
    ).toBeDisabled();
  });
});

describe("Skills Hub selected directory journey", () => {
  async function prepareDirectory() {
    fireEvent.click(screen.getByRole("button", { name: "Choose skill directory" }));
    await screen.findByLabelText("Directory bundle declarations (JSON)");
    fireEvent.change(screen.getByLabelText("Directory bundle declarations (JSON)"), { target: { value: JSON.stringify(directorySidecar()) } });
    fireEvent.click(screen.getByRole("checkbox", { name: /I reviewed all captured files/ }));
    fireEvent.click(screen.getByRole("button", { name: "Prepare directory bundle preview" }));
    await screen.findByRole("region", { name: "Bundle preview" });
  }
  it("imports the exact directory-derived preview through the existing explicit mutation owner", async () => {
    const api = directoryApiFixture(); render(<SkillsHub api={api} {...props} />);
    expect(api.chooseSkillDirectory).not.toHaveBeenCalled(); await refresh(); await prepareDirectory();
    expect(api.previewSkillBundle).not.toHaveBeenCalled(); expect(api.importSkillBundle).not.toHaveBeenCalled();
    expect(screen.getByRole("region", { name: "Bundle preview" })).toHaveTextContent("Selected directory (derived portable bundle)");
    expect(screen.getByRole("region", { name: "Bundle preview" })).toHaveTextContent("6 files");
    const prepared = await api.previewSkillDirectory.mock.results[0].value;
    fireEvent.click(screen.getByRole("button", { name: "Import this complete bundle" }));
    await screen.findByText(/Saved import for First/);
    expect(api.importSkillBundle).toHaveBeenCalledWith({ commandId: expect.any(String), scope: { expectedProjectId: projectId, expectedProjectRevision: 7 }, expectedRegistryRevision: 0, previewId: prepared.previewId, inputHash: prepared.inputHash, reference: prepared.reference });
    expect(api.changeSkillScope).not.toHaveBeenCalled(); expect(api.inspectSkill).not.toHaveBeenCalled(); expect(api.saveSkillBundle).not.toHaveBeenCalled();
  });
  it("keeps the portable preview when directory selection is cancelled", async () => {
    const api = directoryApiFixture(); render(<SkillsHub api={api} {...props} />); await pick();
    const portable = screen.getByRole("region", { name: "Bundle preview" }).textContent;
    api.chooseSkillDirectory.mockResolvedValue(null); fireEvent.click(screen.getByRole("button", { name: "Choose skill directory" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Choose skill directory" })).toBeEnabled());
    expect(screen.getByRole("region", { name: "Bundle preview" }).textContent).toBe(portable); expect(api.previewSkillDirectory).not.toHaveBeenCalled();
  });
  it("removes only its derived import preview when reviewed declarations change", async () => {
    const api = directoryApiFixture(); render(<SkillsHub api={api} {...props} />); await refresh(); await prepareDirectory();
    fireEvent.change(screen.getByLabelText("Directory bundle declarations (JSON)"), { target: { value: JSON.stringify({ ...directorySidecar(), version: "2" }) } });
    expect(screen.queryByRole("region", { name: "Bundle preview" })).not.toBeInTheDocument(); expect(screen.getByRole("checkbox", { name: /I reviewed all captured files/ })).not.toBeChecked();
    expect(api.importSkillBundle).not.toHaveBeenCalled();
  });
  it("preserves a newer portable preview when an old directory draft changes", async () => {
    const api = directoryApiFixture(); render(<SkillsHub api={api} {...props} />); await prepareDirectory();
    await pick(); const portable = screen.getByRole("region", { name: "Bundle preview" }).textContent;
    fireEvent.change(screen.getByLabelText("Class for .hidden"), { target: { value: "asset" } });
    expect(screen.getByRole("region", { name: "Bundle preview" }).textContent).toBe(portable);
  });
  it("blocks directory replacement throughout an original pending import and preserves receipt recovery", async () => {
    const api = directoryApiFixture(), pending = deferred<SkillReceipt>(); api.importSkillBundle.mockReturnValue(pending.promise);
    const old = render(<SkillsHub api={api} {...props} />); await refresh(); await prepareDirectory(); fireEvent.click(screen.getByRole("button", { name: "Import this complete bundle" }));
    const original = api.importSkillBundle.mock.calls[0][0]; old.unmount();
    render(<SkillsHub api={api} {...props} />); expect(screen.getByRole("button", { name: "Choose skill directory" })).toBeDisabled();
    await act(async () => pending.reject("lost import reply"));
    expect(screen.getByRole("button", { name: "Choose skill directory" })).toBeDisabled();
    api.getSkillReceipt.mockResolvedValue(receipt({ kind: "import", request: original })); fireEvent.click(screen.getByRole("button", { name: "Check original receipt" }));
    await screen.findByText(/Saved import for First/); expect(api.importSkillBundle).toHaveBeenCalledOnce(); expect(api.chooseSkillDirectory).toHaveBeenCalledOnce();
    expect(screen.getByRole("button", { name: "Choose skill directory" })).toBeEnabled();
  });
  it("fences a chooser result after project selection changes and preserves portable availability", async () => {
    const api = directoryApiFixture(), pending = deferred<ReturnType<typeof directorySelection> | null>(); api.chooseSkillDirectory.mockReturnValue(pending.promise);
    const view = render(<SkillsHub api={api} {...props} />); fireEvent.click(screen.getByRole("button", { name: "Choose skill directory" }));
    view.rerender(<SkillsHub api={api} projectId={id(99)} projectRevision={8} projectName="Other" />);
    expect(screen.getByLabelText("Choose portable skill bundle")).toBeDisabled();
    await act(async () => pending.resolve(directorySelection()));
    expect(screen.queryByLabelText("Directory bundle declarations (JSON)")).not.toBeInTheDocument(); expect(screen.queryByRole("region", { name: "Bundle preview" })).not.toBeInTheDocument();
    expect(screen.getByLabelText("Choose portable skill bundle")).toBeEnabled();
  });
});
