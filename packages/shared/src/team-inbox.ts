import type { EvidenceKind } from "./index";

export type InboxRole = "supervisor" | "worker";
export interface InboxRecipient {
  projectId: string;
  conversationId: string;
  teamId: string;
  approvedPlanRevision: number;
  approvedPlanHash: string;
  role: InboxRole;
  agentId: string;
  generation: number;
  assignmentId: string | null;
  parentAgentId: string | null;
  parentGeneration: number | null;
}
export type InboxAuthor = { type: "user" } | { type: "core" } | {
  type: "worker";
  agentId: string;
  assignmentId: string;
  generation: number;
  parentAgentId: string;
  parentGeneration: number;
};
export interface InboxSourceReference {
  projectionKey: string;
  commandId: string;
  revision: number;
  eventId: string;
  eventSequence: number;
  eventKind: string;
  recordedAt: string;
  eventDigest: string;
  projectionDigest: string;
}
export type InboxSourceDetailScope = "userApprovedPlan" | "authorAndParent" | "requiredDependency" | "integrationCheck";
export interface TeamInboxUpdate {
  updateId: string;
  projectId: string;
  conversationId: string;
  teamId: string;
  approvedPlanRevision: number;
  approvedPlanHash: string;
  author: InboxAuthor;
  source: InboxSourceReference;
  sourceDetailScope: InboxSourceDetailScope;
  evidenceKind: EvidenceKind;
  title: string;
  detail: string;
  detailTruncated: boolean;
  simulation: boolean;
  instruction: false;
}
export interface RecipientInboxEntry { sequence: number; recipient: InboxRecipient; update: TeamInboxUpdate; }
export interface RecipientInboxQuery { recipient: InboxRecipient; after: string | null; limit: number; }
export interface RecipientInboxPage {
  recipient: InboxRecipient;
  revision: number;
  queuedThrough: number;
  includedThrough: number;
  providerAcceptedThrough: number;
  acknowledgedThrough: number;
  pendingCount: number;
  currentAuthority: boolean;
  entries: RecipientInboxEntry[];
  nextCursor: string | null;
  executionAvailable: false;
}
export interface TeamInboxRecipients { teamId: string; teamRevision: number; recipients: InboxRecipient[]; }
export interface ReconcileTeamInboxRequest { teamId: string; maxEvents: number; }
export interface TeamInboxIngestionIssue { eventId: string; eventSequence: number; code: string; }
export interface TeamInboxIngestionView {
  revision: number;
  teamId: string;
  projectId: string;
  sourceCursor: number;
  inspectedEvents: number;
  routedUpdates: number;
  rejectedEvents: number;
  lastIssue: TeamInboxIngestionIssue | null;
  hasMore: boolean;
  executionAvailable: false;
}
