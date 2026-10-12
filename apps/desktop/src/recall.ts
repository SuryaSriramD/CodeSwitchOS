import type { HistoryPin, LearningNativePin } from "@codeswitchos/shared";
export type RecallSource = { kind: "importedHistorySection"; pin: HistoryPin } | { kind: "nativeObservation"; pin: LearningNativePin };
export interface RecallItem { source: RecallSource; pinned: boolean; excluded: boolean; }
export interface RecallSelection { maxBytes: number; items: RecallItem[]; }
// The native preparation also authenticates every source. Renderer equality is
// only an original-request fence, never evidence or execution authority.
export function sameRecall(a: RecallSelection | null | undefined, b: RecallSelection | null | undefined) {
  return JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
}
export interface RecallManifest {
  version: 1; projectId: string; contextBytes: number; contextDigest: string;
  baseInputBytes: number; baseInputDigest: string; inputLimit: number;
  lifecycleGeneration: number; lifecycleRevision: number; selection: RecallSelection;
  items: { source: RecallSource; sourceDigest: string; contentDigest: string; contentBytes: number; pinned: boolean;
    disposition: { kind: "included" | "excluded" | "sizeBudget" } | { kind: "duplicate"; of: number };
    provenance: unknown; omissions: string[]; blob: { hash: string; size: number } | null }[];
  executionAvailable: false;
}
