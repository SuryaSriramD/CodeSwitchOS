/** Native-resolved identity. A path supplied by the renderer never grants access. */
export interface WorkingCopyBinding {
  projectId: string;
  workingCopyId: string;
  rootGeneration: string;
}
export interface DocumentRef {
  binding: WorkingCopyBinding;
  relativePath: string;
  documentVersion: string;
}
