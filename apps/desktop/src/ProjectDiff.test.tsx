import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { ProjectDiffEntry, ProjectDiffView, ProjectFileDiffView, ProjectDiffRequest, ProjectFileDiffRequest } from "@codeswitchos/shared";
import { ProjectDiff } from "./ProjectDiff";
const project = "project-a", inspection = "a".repeat(64);
const entry = (partial: Partial<ProjectDiffEntry> = {}): ProjectDiffEntry => ({ id: "b".repeat(64), path: " file with spaces.txt", oldPath: null, layer: "working", change: "modified", content: "text", oldBytes: 4, newBytes: 4, ...partial });
const view = (entries = [entry()], overrides: Partial<ProjectDiffView> = {}): ProjectDiffView => ({ projectId: project, projectRevision: 3, observedAt: "2026-09-16T10:00:00Z", inspection: { inspectionDigest: inspection, head: "head", indexDigest: "c".repeat(64), entries, totalChanges: entries.length, truncated: false, visitedPaths: 8, limits: { maxPaths: 10000, maxChanges: 200, maxFileBytes: 262144, maxTotalBytes: 67108864, maxPatchBytes: 65536, maxLines: 4000 } }, ...overrides });
const file = (selected = entry(), patch = "-old\n+new\n"): ProjectFileDiffView => ({ projectId: project, projectRevision: 3, file: { inspectionDigest: inspection, entry: selected, patch, patchTruncated: false } });
const api = () => ({ transport: "native" as const, getProjectDiff: vi.fn<(r: ProjectDiffRequest) => Promise<ProjectDiffView>>().mockResolvedValue(view()), getProjectFileDiff: vi.fn<(r: ProjectFileDiffRequest) => Promise<ProjectFileDiffView>>().mockResolvedValue(file()) });
function pending<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }
const refresh = async () => userEvent.click(screen.getByRole("button", { name: "Refresh changed files" }));
const open = async () => userEvent.click(screen.getByRole("button", { name: /View working patch/ }));

describe("original project diff", () => {
  it("does not probe on mount or invoke native APIs in browser preview", () => {
    const native = api(); const mounted = render(<ProjectDiff api={native} projectId={project} projectRevision={3} />);
    expect(native.getProjectDiff).not.toHaveBeenCalled(); mounted.rerender(<ProjectDiff api={{ ...native, transport: "browser-preview" }} projectId={project} projectRevision={3} />);
    expect(screen.getByRole("button", { name: "Refresh changed files" })).toBeDisabled(); expect(screen.getByRole("status")).toHaveTextContent(/unavailable in browser preview/); expect(native.getProjectDiff).not.toHaveBeenCalled();
  });
  it("binds explicit list and file reads to selected project, revision, digest and entry ID", async () => {
    const native = api(); render(<ProjectDiff api={native} projectId={project} projectRevision={3} />); await refresh(); await screen.findByText(/file with spaces\.txt/);
    expect(native.getProjectDiff).toHaveBeenCalledExactlyOnceWith({ expectedProjectId: project, expectedProjectRevision: 3 }); expect(native.getProjectFileDiff).not.toHaveBeenCalled(); await open();
    expect(await screen.findByRole("article")).toHaveTextContent("+new"); expect(native.getProjectFileDiff).toHaveBeenCalledExactlyOnceWith({ expectedProjectId: project, expectedProjectRevision: 3, inspectionDigest: inspection, entryId: "b".repeat(64) });
    expect(screen.queryByRole("button", { name: /^(?:apply|stage|commit|run|approve)(?:\s|$)/i })).not.toBeInTheDocument();
  });
  it("labels binary, oversized, symlink and conflict entries without content controls", async () => {
    const native = api(); native.getProjectDiff.mockResolvedValue(view(["binary", "tooLarge", "unsafePath", "conflicted"].map((content, i) => entry({ id: String(i).repeat(64), path: `file-${i}`, content: content as ProjectDiffEntry["content"] }))));
    render(<ProjectDiff api={native} projectId={project} projectRevision={3} />); await refresh(); await screen.findByText("Binary — no text patch"); expect(screen.getByText(/Oversized/)).toBeVisible(); expect(screen.getByText(/Symlink or special path/)).toBeVisible(); expect(screen.getByText(/Index conflict/)).toBeVisible(); expect(screen.queryByRole("button", { name: /View.*patch/ })).not.toBeInTheDocument();
  });
  it("rejects wrong project, revision, duplicate entry IDs and malformed digests", async () => {
    for (const invalid of [view(undefined, { projectId: "other" }), view(undefined, { projectRevision: 2 }), view([entry(), entry()]), { ...view(), inspection: { ...view().inspection, inspectionDigest: "wrong" } }]) {
      const native = api(); native.getProjectDiff.mockResolvedValue(invalid); const mounted = render(<ProjectDiff api={native} projectId={project} projectRevision={3} />); await refresh(); expect(await screen.findByRole("alert")).toHaveTextContent(/does not match/); expect(screen.queryByText(/file with spaces\.txt/)).not.toBeInTheDocument(); mounted.unmount();
    }
  });
  it("discards a delayed list after API, project or revision replacement", async () => {
    const native = api(), delayed = pending<ProjectDiffView>(); native.getProjectDiff.mockReturnValue(delayed.promise);
    const mounted = render(<ProjectDiff api={native} projectId={project} projectRevision={3} />); await refresh();
    const replacement = api(); mounted.rerender(<ProjectDiff api={replacement} projectId={project} projectRevision={3} />);
    await act(async () => delayed.resolve(view([entry({ path: "stale" })]))); expect(screen.queryByText("stale")).not.toBeInTheDocument(); await refresh(); await screen.findByText(/file with spaces\.txt/);
    mounted.rerender(<ProjectDiff api={replacement} projectId="other" projectRevision={4} />); expect(screen.queryByText(/file with spaces\.txt/)).not.toBeInTheDocument();
  });
  it("invalidates pending patches on refresh and accepts only the current selected entry", async () => {
    const native = api(), delayed = pending<ProjectFileDiffView>(); native.getProjectFileDiff.mockReturnValue(delayed.promise); render(<ProjectDiff api={native} projectId={project} projectRevision={3} />); await refresh(); await screen.findByText(/file with spaces\.txt/); await open(); await refresh();
    await act(async () => delayed.resolve(file(undefined, "stale patch"))); expect(screen.queryByText("stale patch")).not.toBeInTheDocument();
    native.getProjectFileDiff.mockResolvedValue(file(entry({ path: "wrong.txt" }))); await open(); expect(await screen.findByRole("alert")).toHaveTextContent(/does not match/); expect(screen.queryByRole("article")).not.toBeInTheDocument();
  });
  it("clears stale entries after a repository drift rejection and requires explicit refresh", async () => {
    const native = api(); native.getProjectFileDiff.mockRejectedValue("Project contents changed. Refresh the list."); render(<ProjectDiff api={native} projectId={project} projectRevision={3} />); await refresh(); await screen.findByText(/file with spaces\.txt/); await open(); expect(await screen.findByRole("alert")).toHaveTextContent(/contents changed/); expect(screen.queryByRole("button", { name: /View.*patch/ })).not.toBeInTheDocument(); expect(native.getProjectDiff).toHaveBeenCalledOnce();
  });
  it("marks partial change lists and truncated patches without complete-snapshot claims", async () => {
    const native = api(), partial = view(); partial.inspection.totalChanges = 220; partial.inspection.truncated = true; native.getProjectDiff.mockResolvedValue(partial); native.getProjectFileDiff.mockResolvedValue({ ...file(), file: { ...file().file, patch: null, patchTruncated: true } });
    render(<ProjectDiff api={native} projectId={project} projectRevision={3} />); await refresh(); expect(await screen.findByText(/This is partial coverage/)).toBeVisible(); await open(); expect(await screen.findByText(/not a complete diff/)).toBeVisible(); expect(screen.getByText(/External edits can occur/)).toBeVisible();
  });
  it("enforces fixed UTF-8 render bounds and validates old paths, enums and claimed limits", async () => {
    const widened = view(); widened.inspection.limits.maxPatchBytes = 999999;
    for (const invalid of [widened, view([entry({ oldPath: "../outside", change: "renamed" })]), view([entry({ layer: "unexpected" as ProjectDiffEntry["layer"] })])]) {
      const native = api(); native.getProjectDiff.mockResolvedValue(invalid); const mounted = render(<ProjectDiff api={native} projectId={project} projectRevision={3} />); await refresh(); expect(await screen.findByRole("alert")).toHaveTextContent(/does not match/); mounted.unmount();
    }
    const native = api(); native.getProjectFileDiff.mockResolvedValue(file(undefined, "界".repeat(22000)));
    render(<ProjectDiff api={native} projectId={project} projectRevision={3} />); await refresh(); await screen.findByText(/file with spaces\.txt/); await open(); expect(await screen.findByRole("alert")).toHaveTextContent(/does not match/); expect(screen.queryByRole("article")).not.toBeInTheDocument();
  });
  it("ignores a completed file read after unmount", async () => {
    const native = api(), delayed = pending<ProjectFileDiffView>(); native.getProjectFileDiff.mockReturnValue(delayed.promise); const mounted = render(<ProjectDiff api={native} projectId={project} projectRevision={3} />); await refresh(); await screen.findByText(/file with spaces\.txt/); await open(); mounted.unmount(); await act(async () => delayed.resolve(file())); await waitFor(() => expect(native.getProjectFileDiff).toHaveBeenCalledOnce());
  });
  it("filters by change layer and current or former path without reading files", async () => {
    const native = api();
    native.getProjectDiff.mockResolvedValue(view([
      entry({ path: "src/api.ts", layer: "staged" }),
      entry({ id: "d".repeat(64), path: "src/login.tsx", oldPath: "src/signin.tsx", change: "renamed" }),
    ]));
    render(<ProjectDiff api={native} projectId={project} projectRevision={3} />);
    await refresh();
    await screen.findByRole("button", { name: "View staged patch for src/api.ts" });
    await userEvent.click(screen.getByRole("button", { name: /^Staged/ }));
    expect(screen.queryByRole("button", { name: /patch for src\/login/ })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: /^All/ }));
    await userEvent.type(screen.getByRole("searchbox", { name: "Filter changed files" }), "SIGNIN");
    expect(screen.getByRole("button", { name: "View working patch for src/login.tsx" })).toBeVisible();
    expect(screen.queryByRole("button", { name: /patch for src\/api/ })).not.toBeInTheDocument();
    await userEvent.type(screen.getByRole("searchbox", { name: "Filter changed files" }), "missing");
    expect(screen.getByText("No matching files")).toBeVisible();
    await userEvent.click(screen.getByRole("button", { name: "Clear filters" }));
    expect(screen.getAllByRole("button", { name: /View.*patch/ })).toHaveLength(2);
    expect(native.getProjectDiff).toHaveBeenCalledOnce();
    expect(native.getProjectFileDiff).not.toHaveBeenCalled();
  });
  it("inspects an unsupported entry without content access and retires a pending text patch", async () => {
    const native = api(), delayed = pending<ProjectFileDiffView>();
    native.getProjectDiff.mockResolvedValue(view([entry(), entry({ id: "d".repeat(64), path: "assets/logo.png", content: "binary" })]));
    native.getProjectFileDiff.mockReturnValue(delayed.promise);
    render(<ProjectDiff api={native} projectId={project} projectRevision={3} />);
    await refresh(); await screen.findByText(/file with spaces\.txt/); await open();
    await userEvent.click(screen.getByRole("button", { name: "Inspect working file assets/logo.png" }));
    expect(screen.getByRole("heading", { name: "Binary — no text patch" })).toBeVisible();
    await act(async () => delayed.resolve(file(undefined, "stale text patch")));
    expect(screen.queryByText("stale text patch")).not.toBeInTheDocument();
    expect(screen.queryByRole("article")).not.toBeInTheDocument();
    expect(native.getProjectFileDiff).toHaveBeenCalledOnce();
  });
  it("keeps staged and working versions of the same path separate and shows only the latest selected patch", async () => {
    const native = api(), stagedFile = entry({ path: "src/app.ts", layer: "staged" });
    const workingFile = entry({ id: "d".repeat(64), path: "src/app.ts" }), delayed = pending<ProjectFileDiffView>();
    native.getProjectDiff.mockResolvedValue(view([stagedFile, workingFile]));
    native.getProjectFileDiff.mockImplementation(request => request.entryId === stagedFile.id ? delayed.promise
      : Promise.resolve(file(workingFile, "--- a/src/app.ts\n+++ b/src/app.ts\n@@ -1 +1 @@\n-old\n+++new\n")));
    render(<ProjectDiff api={native} projectId={project} projectRevision={3} />);
    await refresh();
    await userEvent.click(await screen.findByRole("button", { name: "View staged patch for src/app.ts" }));
    await userEvent.click(screen.getByRole("button", { name: "View working patch for src/app.ts" }));
    expect(await screen.findByRole("article")).toHaveTextContent("+++new");
    expect(screen.getByLabelText("1 added lines and 1 removed lines")).toBeVisible();
    await act(async () => delayed.resolve(file(stagedFile, "old staged patch")));
    expect(screen.queryByText("old staged patch")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "View working patch for src/app.ts" })).toHaveAttribute("aria-pressed", "true");
    expect(native.getProjectFileDiff).toHaveBeenCalledTimes(2);
  });

});
