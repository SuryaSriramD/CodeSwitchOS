import type { ContextPackage } from "./index";
import type { InboxRecipient, RecipientInboxEntry, RecipientInboxPage, TeamInboxIngestionView } from "./team-inbox";

/** A read-only candidate preview. This request has no run, action or dispatch authority. */
export interface TeamContextPreviewRequest {
  recipient: InboxRecipient;
  expectedTeamRevision: number;
  after: string | null;
  limit: number;
  maxBytes: number;
  excludedEventIds: string[];
}

export interface TeamContextPreview {
  recipient: InboxRecipient;
  teamRevision: number;
  capturedAt: string;
  ingestion: TeamInboxIngestionView;
  /** Bounded, recipient-sanitized candidates; manifest entries identify actual preview inclusion. */
  page: RecipientInboxPage;
  package: ContextPackage;
  missingBindings: string[];
  previewOnly: true;
  executionAvailable: false;
}

/** Retrieves only one authenticated routed update under the selected recipient's detail scope. */
export interface TeamEvidenceReadRequest {
  recipient: InboxRecipient;
  expectedTeamRevision: number;
  sequence: number;
  updateId: string;
}

export interface TeamEvidenceRead {
  recipient: InboxRecipient;
  teamRevision: number;
  capturedAt: string;
  entry: RecipientInboxEntry;
  detailAccess: "full" | "normalized";
  previewOnly: true;
  executionAvailable: false;
}
