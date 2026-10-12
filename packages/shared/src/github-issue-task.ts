import type { Provider } from "./index";
import type { WorkingCopyBinding } from "./working-copy";
/** Local preparation only. Provider and publication admission are separate. */
export interface GithubIssueTaskSelection {
  session: string;
  task: { project: string; projectRevision: number; issueAction: string; provider: Provider; title: string; instructions: string };
}
export interface GithubIssueTaskResult {
  original: string; project: string; revision: 1 | 2; phase: "copyIntent" | "prepared";
  issueAction: string; issueNumber: number; owner: string; repository: string;
  provider: Provider; title: string; instructions: string; copyId: string;
  baseline: string; sourceCommit: string; preparedCopy: WorkingCopyBinding | null;
  baselineCommit: string | null;
}
export interface GithubIssueTaskView {
  original: string; project: string; session: string; issueAction: string;
  started: boolean; stopped: boolean; returned: boolean; joined: boolean;
  result: GithubIssueTaskResult | null; error: string | null;
}
export interface GithubIssueTaskApi {
  prepare(request: GithubIssueTaskSelection): Promise<GithubIssueTaskView>;
  submit(original: string): Promise<GithubIssueTaskView>;
  status(original: string): Promise<GithubIssueTaskView>;
  list(): Promise<GithubIssueTaskView[]>;
  stop(original: string): Promise<void>;
}

export interface GithubIssueTaskPage { tasks: GithubIssueTaskResult[]; after: string | null; upperBound: string | null; hasMore: boolean }
