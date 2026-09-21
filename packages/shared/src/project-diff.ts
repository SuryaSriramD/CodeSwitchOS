/** Read-only original-project inspection. These records do not authorize integration. */
export interface ProjectDiffRequest { expectedProjectId: string; expectedProjectRevision: number }
export interface ProjectFileDiffRequest extends ProjectDiffRequest { inspectionDigest: string; entryId: string }
export interface ProjectDiffLimits { maxPaths: number; maxChanges: number; maxFileBytes: number; maxTotalBytes: number; maxPatchBytes: number; maxLines: number }
export interface ProjectDiffEntry {
  id: string; path: string; oldPath: string | null;
  layer: "staged" | "working";
  change: "added" | "modified" | "deleted" | "renamed" | "conflicted" | "unavailable";
  content: "text" | "binary" | "tooLarge" | "unsafePath" | "conflicted" | "unavailable";
  oldBytes: number | null; newBytes: number | null;
}
export interface ProjectDiffInspection {
  inspectionDigest: string; head: string | null; indexDigest: string;
  entries: ProjectDiffEntry[]; totalChanges: number; truncated: boolean; visitedPaths: number; limits: ProjectDiffLimits;
}
export interface ProjectDiffView { projectId: string; projectRevision: number; observedAt: string; inspection: ProjectDiffInspection }
export interface ProjectFileDiffView { projectId: string; projectRevision: number; file: { inspectionDigest: string; entry: ProjectDiffEntry; patch: string | null; patchTruncated: boolean } }
