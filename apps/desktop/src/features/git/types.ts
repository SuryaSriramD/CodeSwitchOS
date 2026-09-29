export interface GitHistoryCommit {
  id: string;
  parents: string[];
  author: string;
  authoredAt: string;
  subject: string;
  refs: string[];
}

export interface GitHistoryCursor { refsToken: string; offset: number; }
export interface GitHistoryPage {
  commits: GitHistoryCommit[];
  refsToken: string;
  nextCursor: GitHistoryCursor | null;
}
