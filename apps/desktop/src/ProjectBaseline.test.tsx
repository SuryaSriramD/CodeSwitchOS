import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { ProjectBaselineView } from "@codeswitchos/shared";
import { ProjectBaseline } from "./ProjectBaseline";
import { createDemoApi } from "./demo";

const project = "project-a";
const empty = (projectId = project): ProjectBaselineView => ({
  projectId,
  selectionRevision: 0,
  selected: null,
});
function saved(revision = 1, projectId = project): ProjectBaselineView {
  return {
    projectId,
    selectionRevision: revision,
    selected: {
      captureId: `capture-${revision}`,
      snapshotId: `snapshot-digest-${revision}`,
      captureDigest: `capture-digest-${revision}`,
      fileCount: 1234,
      rawBytes: 4567,
      sourceHead: `head-${revision}`,
      selectedPaths: ["src/changed.ts", "removed.ts"],
    },
  };
}
function native(value = empty()) {
  const api = createDemoApi();
  Object.defineProperty(api, "transport", { value: "native" });
  api.getProjectBaseline = vi.fn().mockResolvedValue(value);
  api.captureProjectBaseline = vi.fn().mockResolvedValue(saved());
  return api;
}
async function opened(value = empty()) {
  const api = native(value);
  const user = userEvent.setup();
  const rendered = render(<ProjectBaseline api={api} projectId={project} />);
  await waitFor(() =>
    expect(
      screen.getByRole("button", { name: "Capture project snapshot" }),
    ).toBeEnabled(),
  );
  return { api, user, ...rendered };
}

describe("encrypted project baseline card", () => {
  it("restores an unresolved native request after navigation and retries only on explicit action", async () => {
    const original = {
      commandId: "native-retained-request",
      expectedProjectId: project,
      expectedSelectionRevision: 0,
      selectedPaths: [" original path.bin", "removed.ts"],
    };
    const value = {
      ...saved(1),
      captureStatus: { phase: "retryRequired" as const, request: original },
    };
    const api = native(value);
    api.captureProjectBaseline = vi
      .fn()
      .mockResolvedValue({
        ...saved(1),
        captureStatus: { phase: "idle", request: null },
      });
    const user = userEvent.setup();
    render(<ProjectBaseline api={api} projectId={project} />);
    const retry = await screen.findByRole("button", {
      name: "Retry original capture",
    });
    expect(
      screen.getByRole("textbox", { name: "Selected working paths" }),
    ).toHaveValue(" original path.bin\nremoved.ts");
    expect(
      screen.getByRole("button", { name: "Capture project snapshot" }),
    ).toBeDisabled();
    expect(api.captureProjectBaseline).not.toHaveBeenCalled();
    await user.clear(
      screen.getByRole("textbox", { name: "Selected working paths" }),
    );
    await user.type(
      screen.getByRole("textbox", { name: "Selected working paths" }),
      "future-change.ts",
    );
    await user.click(retry);
    await screen.findByText(
      "Project snapshot saved. Execution remains unavailable.",
    );
    expect(api.captureProjectBaseline).toHaveBeenCalledExactlyOnceWith(
      original,
    );
    expect(
      screen.getByRole("textbox", { name: "Selected working paths" }),
    ).toHaveValue("future-change.ts");
    expect(
      screen.getByRole("button", { name: "Capture project snapshot" }),
    ).toBeEnabled();
  });

  it("polls a running native capture sequentially then stops for an explicit retry", async () => {
    vi.useFakeTimers();
    try {
      const original = {
        commandId: "running-native-request",
        expectedProjectId: project,
        expectedSelectionRevision: 0,
        selectedPaths: ["waiting.txt"],
      };
      const api = native({
        ...empty(),
        captureStatus: { phase: "running", request: original },
      });
      let reply!: (value: ProjectBaselineView) => void;
      api.getProjectBaseline = vi
        .fn()
        .mockResolvedValueOnce({
          ...empty(),
          captureStatus: { phase: "running", request: original },
        })
        .mockImplementationOnce(
          () =>
            new Promise<ProjectBaselineView>((resolve) => {
              reply = resolve;
            }),
        );
      const { unmount } = render(
        <ProjectBaseline api={api} projectId={project} />,
      );
      await act(async () => {});
      expect(
        screen.getByText(/A snapshot capture is running/),
      ).toBeInTheDocument();
      expect(
        screen.getByRole("button", { name: "Capture project snapshot" }),
      ).toBeDisabled();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(500);
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(2500);
      });
      expect(api.getProjectBaseline).toHaveBeenCalledTimes(2);
      expect(api.captureProjectBaseline).not.toHaveBeenCalled();
      await act(async () => {
        reply({
          ...empty(),
          captureStatus: { phase: "retryRequired", request: original },
        });
      });
      expect(
        screen.getByRole("button", { name: "Retry original capture" }),
      ).toBeEnabled();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(2500);
      });
      expect(api.getProjectBaseline).toHaveBeenCalledTimes(2);
      unmount();
      expect(api.captureProjectBaseline).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("cancels running-status polling when the card unmounts", async () => {
    vi.useFakeTimers();
    try {
      const api = native({
        ...empty(),
        captureStatus: {
          phase: "running",
          request: {
            commandId: "pending",
            expectedProjectId: project,
            expectedSelectionRevision: 0,
            selectedPaths: [],
          },
        },
      });
      const { unmount } = render(
        <ProjectBaseline api={api} projectId={project} />,
      );
      await act(async () => {});
      unmount();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(2500);
      });
      expect(api.getProjectBaseline).toHaveBeenCalledTimes(1);
      expect(api.captureProjectBaseline).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("reconciles a previous project's exact retained request without adopting it as the current baseline", async () => {
    const original = {
      commandId: "previous-project-capture",
      expectedProjectId: "old-project",
      expectedSelectionRevision: 7,
      selectedPaths: ["old-file.bin"],
    };
    const api = native({
      ...saved(2),
      captureStatus: { phase: "retryRequired", request: original },
    });
    const user = userEvent.setup();
    render(<ProjectBaseline api={api} projectId={project} />);
    const reconcile = await screen.findByRole("button", {
      name: "Reconcile previous snapshot",
    });
    expect(
      screen.getByRole("textbox", { name: "Selected working paths" }),
    ).toHaveValue("");
    expect(
      screen.queryByRole("button", { name: "Retry original capture" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Capture project snapshot" }),
    ).toBeDisabled();
    api.captureProjectBaseline = vi
      .fn()
      .mockRejectedValue(
        "The current project changed; refresh baseline selection",
      );
    api.getProjectBaseline = vi
      .fn()
      .mockResolvedValue({
        ...saved(2),
        captureStatus: { phase: "idle", request: null },
      });
    await user.click(reconcile);
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Capture project snapshot" }),
      ).toBeEnabled(),
    );
    expect(api.captureProjectBaseline).toHaveBeenCalledExactlyOnceWith(
      original,
    );
    expect(screen.getByRole("alert")).toHaveTextContent(
      "The previous snapshot was not selected for this project",
    );
    expect(screen.getByText("head-2")).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Reconcile previous snapshot" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Retry original capture" }),
    ).not.toBeInTheDocument();
  });

  it("reopens a committed selection after leaving an in-flight capture without replaying the request", async () => {
    const { api, user, unmount } = await opened();
    let finish!: (value: ProjectBaselineView) => void;
    api.captureProjectBaseline = vi.fn(
      () =>
        new Promise<ProjectBaselineView>((resolve) => {
          finish = resolve;
        }),
    );
    await user.type(
      screen.getByRole("textbox", { name: "Selected working paths" }),
      "changed.txt",
    );
    await user.click(
      screen.getByRole("button", { name: "Capture project snapshot" }),
    );
    unmount();
    api.getProjectBaseline = vi.fn().mockResolvedValue(saved(2));
    render(<ProjectBaseline api={api} projectId={project} />);
    await screen.findByText("head-2");
    await act(async () => {
      finish(saved(1));
    });
    expect(screen.getByText("head-2")).toBeInTheDocument();
    expect(screen.queryByText("head-1")).not.toBeInTheDocument();
    expect(
      screen.queryByText(
        "Project snapshot saved. Execution remains unavailable.",
      ),
    ).not.toBeInTheDocument();
    expect(api.captureProjectBaseline).toHaveBeenCalledTimes(1);
    expect(api.getProjectBaseline).toHaveBeenCalledTimes(1);
  });

  it("rejects a stale read from an earlier visit even after returning to the same project", async () => {
    const api = native();
    let finishOld!: (value: ProjectBaselineView) => void;
    api.getProjectBaseline = vi
      .fn()
      .mockImplementationOnce(
        () =>
          new Promise<ProjectBaselineView>((resolve) => {
            finishOld = resolve;
          }),
      )
      .mockResolvedValueOnce(empty("project-b"))
      .mockResolvedValueOnce(saved(3));
    const { rerender } = render(
      <ProjectBaseline api={api} projectId={project} />,
    );
    rerender(<ProjectBaseline api={api} projectId="project-b" />);
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Capture project snapshot" }),
      ).toBeEnabled(),
    );
    rerender(<ProjectBaseline api={api} projectId={project} />);
    await screen.findByText("head-3");
    await act(async () => {
      finishOld(saved(1));
    });
    expect(screen.getByText("head-3")).toBeInTheDocument();
    expect(screen.queryByText("head-1")).not.toBeInTheDocument();
    expect(api.captureProjectBaseline).not.toHaveBeenCalled();
  });

  it("reopens only saved metadata and never captures automatically or displays raw content", async () => {
    const value = saved(4);
    Object.assign(value.selected!, {
      rawFiles: ["private-file-body"],
      blobRef: "private-blob-ref",
    });
    const { api } = await opened(value);
    expect(
      screen.getByRole("heading", { name: "Saved snapshot" }),
    ).toBeInTheDocument();
    expect(screen.getByText("1,234")).toBeInTheDocument();
    expect(screen.getByText("4,567")).toBeInTheDocument();
    expect(screen.getByText("head-4")).toBeInTheDocument();
    expect(screen.getByText("snapshot-digest-4")).toBeInTheDocument();
    expect(screen.getByText("capture-digest-4")).toBeInTheDocument();
    expect(screen.getByText("removed.ts")).toBeInTheDocument();
    expect(
      screen.getByRole("textbox", { name: "Selected working paths" }),
    ).toHaveValue("");
    expect(
      screen.queryByText(/private-file-body|private-blob-ref/),
    ).not.toBeInTheDocument();
    expect(
      screen.getByText(/archive must be authenticated before use/),
    ).toBeInTheDocument();
    expect(api.captureProjectBaseline).not.toHaveBeenCalled();
  });

  it("captures committed HEAD by default with the current selection revision and no paths", async () => {
    const { api, user } = await opened(saved(4));
    vi.mocked(api.captureProjectBaseline).mockResolvedValue(saved(5));
    await user.click(
      screen.getByRole("button", { name: "Capture project snapshot" }),
    );
    await screen.findByText(
      "Project snapshot saved. Execution remains unavailable.",
    );
    expect(api.captureProjectBaseline).toHaveBeenCalledExactlyOnceWith({
      commandId: expect.any(String),
      expectedProjectId: project,
      expectedSelectionRevision: 4,
      selectedPaths: [],
    });
  });

  it("includes only explicit relative path lines and preserves meaningful spaces", async () => {
    const { api, user } = await opened();
    const input =
      "src/changed.ts\r\n\r\n leading space.txt\r\ntrailing space \r\nremoved.ts\r\n";
    fireEvent.change(
      screen.getByRole("textbox", { name: "Selected working paths" }),
      { target: { value: input } },
    );
    await user.click(
      screen.getByRole("button", { name: "Capture project snapshot" }),
    );
    await screen.findByText(
      "Project snapshot saved. Execution remains unavailable.",
    );
    expect(
      vi.mocked(api.captureProjectBaseline).mock.calls[0][0].selectedPaths,
    ).toEqual([
      "src/changed.ts",
      " leading space.txt",
      "trailing space ",
      "removed.ts",
    ]);
    expect(
      screen.getByRole("textbox", { name: "Selected working paths" }),
    ).toHaveValue(input.replaceAll("\r\n", "\n"));
  });

  it("retains capture errors and edited paths, retries exact UUID and never regresses a newer selection", async () => {
    const { api, user } = await opened(saved(1));
    api.captureProjectBaseline = vi
      .fn()
      .mockRejectedValueOnce("Capture reply lost")
      .mockResolvedValueOnce(saved(2));
    api.getProjectBaseline = vi.fn().mockResolvedValue(saved(3));
    const textarea = screen.getByRole("textbox", {
      name: "Selected working paths",
    });
    await user.type(textarea, "src/original.ts");
    await user.click(
      screen.getByRole("button", { name: "Capture project snapshot" }),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Capture reply lost",
    );
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Retry original capture" }),
      ).toBeEnabled(),
    );
    expect(screen.getByText("head-3")).toBeInTheDocument();
    expect(textarea).toHaveValue("src/original.ts");
    await user.clear(textarea);
    await user.type(textarea, "src/new-selection.ts");
    await user.click(
      screen.getByRole("button", { name: "Refresh saved snapshot" }),
    );
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Retry original capture" }),
      ).toBeEnabled(),
    );
    expect(screen.getByRole("alert")).toHaveTextContent("Capture reply lost");
    await user.click(
      screen.getByRole("button", { name: "Retry original capture" }),
    );
    await screen.findByText(
      "This capture completed earlier. The newer saved snapshot selection is retained.",
    );
    const calls = vi.mocked(api.captureProjectBaseline).mock.calls;
    expect(calls).toHaveLength(2);
    expect(calls[1][0]).toBe(calls[0][0]);
    expect(calls[1][0].selectedPaths).toEqual(["src/original.ts"]);
    expect(calls[1][0].expectedSelectionRevision).toBe(1);
    expect(screen.getByText("head-3")).toBeInTheDocument();
    expect(screen.queryByText("head-2")).not.toBeInTheDocument();
    expect(textarea).toHaveValue("src/new-selection.ts");
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("ignores an old project's late capture without clearing the new project's input", async () => {
    const { api, user, rerender } = await opened();
    let finish!: (view: ProjectBaselineView) => void;
    api.captureProjectBaseline = vi.fn(
      () =>
        new Promise<ProjectBaselineView>((resolve) => {
          finish = resolve;
        }),
    );
    await user.click(
      screen.getByRole("button", { name: "Capture project snapshot" }),
    );
    api.getProjectBaseline = vi.fn().mockResolvedValue(empty("project-b"));
    rerender(<ProjectBaseline api={api} projectId="project-b" />);
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Capture project snapshot" }),
      ).toBeEnabled(),
    );
    await user.type(
      screen.getByRole("textbox", { name: "Selected working paths" }),
      "new-project.ts",
    );
    await act(async () => {
      finish(saved());
    });
    expect(screen.queryByText("head-1")).not.toBeInTheDocument();
    expect(
      screen.queryByText(
        "Project snapshot saved. Execution remains unavailable.",
      ),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("textbox", { name: "Selected working paths" }),
    ).toHaveValue("new-project.ts");
    expect(api.captureProjectBaseline).toHaveBeenCalledTimes(1);
  });

  it("rejects a mismatched current-project read and requires a valid selection before capture", async () => {
    const api = native(saved(1, "other-project"));
    render(<ProjectBaseline api={api} projectId={project} />);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "registered current project changed",
    );
    expect(
      screen.getByRole("button", { name: "Capture project snapshot" }),
    ).toBeDisabled();
    expect(api.captureProjectBaseline).not.toHaveBeenCalled();
  });

  it("preserves typed paths after read failure and refreshes metadata without capturing", async () => {
    const api = native();
    api.getProjectBaseline = vi
      .fn()
      .mockRejectedValueOnce("Store unavailable")
      .mockResolvedValueOnce(empty());
    const user = userEvent.setup();
    render(<ProjectBaseline api={api} projectId={project} />);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Store unavailable",
    );
    await user.type(
      screen.getByRole("textbox", { name: "Selected working paths" }),
      "keep.txt",
    );
    await user.click(
      screen.getByRole("button", { name: "Refresh saved snapshot" }),
    );
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Capture project snapshot" }),
      ).toBeEnabled(),
    );
    expect(
      screen.getByRole("textbox", { name: "Selected working paths" }),
    ).toHaveValue("keep.txt");
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(api.captureProjectBaseline).not.toHaveBeenCalled();
  });

  it("keeps browser preview and missing-project states unavailable without native reads", async () => {
    const api = createDemoApi();
    api.getProjectBaseline = vi.fn();
    const { rerender } = render(
      <ProjectBaseline api={api} projectId={project} />,
    );
    expect(
      screen.getByText(/Browser preview cannot capture repository files/),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Capture project snapshot" }),
    ).not.toBeInTheDocument();
    expect(api.getProjectBaseline).not.toHaveBeenCalled();
    await expect(
      api.captureProjectBaseline({
        commandId: "test",
        expectedProjectId: project,
        expectedSelectionRevision: 0,
        selectedPaths: [],
      }),
    ).rejects.toThrow("native desktop");
    Object.defineProperty(api, "transport", { value: "native" });
    rerender(<ProjectBaseline api={api} projectId={null} />);
    expect(
      screen.getByText(/Register a project in Workspace/),
    ).toBeInTheDocument();
    expect(api.getProjectBaseline).not.toHaveBeenCalled();
  });
});
