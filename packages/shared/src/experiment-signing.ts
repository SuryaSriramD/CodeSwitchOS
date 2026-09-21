/** Presentation facts from this app's own signed metadata; never native authority. */
export type ExperimentSigningReason =
  | "unsupportedPlatform"
  | "metadataReadUnavailable"
  | "applicationIdentifierMissing"
  | "applicationIdentifierMalformed"
  | "accessGroupsMissing"
  | "accessGroupsMalformed"
  | "exactPrivateAccessGroupMissing";

export interface ExperimentSigningPreflight {
  state: "knownUnavailable" | "metadataCompatibleUnverified";
  reasons: ExperimentSigningReason[];
  readOnly: true;
  keychainAcceptanceObserved: false;
  executionAvailable: false;
}
