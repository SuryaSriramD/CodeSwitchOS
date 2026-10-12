import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { ScmStatus } from "@codeswitchos/shared";
import { createDemoApi } from "./demo";
import { GithubPublication } from "./GithubPublication";
const original = "11111111-1111-4111-8111-111111111111", project = "22222222-2222-4222-8222-222222222222", issue = "33333333-3333-4333-8333-333333333333";
function fixture() {
  const api = createDemoApi(); Object.defineProperty(api, "transport", { value: "native" });
  const status: ScmStatus = { projectId: project, projectRevision: 1, repositoryId: "native-original", rootPath: "/fixture/project", branch: "main", head: "a".repeat(40), stateToken: "b".repeat(64), entries: [], branches: [], remotes: [], upstream: null, ahead: 0, behind: 0, writable: true, writeBlockedReason: null, observedAt: "2026-10-12T12:00:00Z", workingCopies: [
    { id: "native-original", name: "Original project", path: "/fixture/project", kind: "original", writable: true, blockedReason: null },
    { id: "native-agent", workingCopyId: "agent:bound-copy", name: "Issue implementation", path: "/fixture/agent", kind: "agent", writable: true, blockedReason: null },
    { id: "native-worktree", name: "Unbound worktree", path: "/fixture/other", kind: "worktree", writable: true, blockedReason: null },
  ] };
  api.getSourceControlStatus = vi.fn().mockResolvedValue(status);
  api.githubPublication = { prepare: vi.fn().mockResolvedValue({ original, project, started: false, stopped: false, returned: false, joined: false }), capture: vi.fn().mockRejectedValue(new Error("No synthetic native publication authority")), list: vi.fn().mockResolvedValue([]), status: vi.fn(), stop: vi.fn() };
  return { api, user: userEvent.setup() };
}
describe("native working-copy publication selection", () => {
  it("uses a returned native working-copy binding and never asks for an internal ID", async () => {
    const { api, user } = fixture(); render(<GithubPublication api={api} browser={false} project={{ id: project, revision: 1 }} issueAction={issue} />);
    expect(screen.queryByRole("textbox", { name: "Working copy ID" })).toBeNull();
    expect(screen.getByRole("button", { name: "Save local publication preview" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "Load working copies" }));
    await screen.findByRole("option", { name: "Issue implementation (agent)" });
    expect(screen.getByRole("option", { name: "Unbound worktree (worktree)" })).toBeDisabled();
    await user.selectOptions(screen.getByRole("combobox", { name: "Working copy" }), "native-agent");
    await user.type(screen.getByRole("textbox", { name: "Base commit SHA" }), "a".repeat(40));
    await user.type(screen.getByRole("textbox", { name: "Draft pull request title" }), "Address issue");
    await user.click(screen.getByRole("button", { name: "Save local publication preview" }));
    await waitFor(() => expect(api.githubPublication!.prepare).toHaveBeenCalledWith({ project, projectRevision: 1, issueAction: issue, workingCopyId: "agent:bound-copy", baseCommit: "a".repeat(40), baseBranch: "main", title: "Address issue", body: "" }));
    expect(api.getSourceControlStatus).toHaveBeenCalledWith({ expectedProjectId: project, expectedProjectRevision: 1, repositoryId: "original" });
  });
  it("discards a working-copy selection when project revision changes", async () => {
    const { api, user } = fixture(), mounted = render(<GithubPublication api={api} browser={false} project={{ id: project, revision: 1 }} issueAction={issue} />);
    await user.click(screen.getByRole("button", { name: "Load working copies" })); await screen.findByRole("option", { name: "Issue implementation (agent)" });
    await user.selectOptions(screen.getByRole("combobox", { name: "Working copy" }), "native-agent");
    mounted.rerender(<GithubPublication api={api} browser={false} project={{ id: project, revision: 2 }} issueAction={issue} />);
    expect(screen.queryByRole("option", { name: "Issue implementation (agent)" })).toBeNull();
    expect(screen.getByRole("button", { name: "Save local publication preview" })).toBeDisabled(); expect(api.githubPublication!.prepare).not.toHaveBeenCalled();
  });
});
