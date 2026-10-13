export interface ProviderCurrentInspectionView {
  requestId: string;
  returned: boolean;
  joined: boolean;
  stopped: boolean;
  revision: number | null;
  error: string | null;
  publication: string | null;
}
/** Read-only original metadata work; never activation, login or permission. */
export interface ProviderCurrentApi {
  submit(requestId: string): Promise<ProviderCurrentInspectionView>;
  status(requestId: string): Promise<ProviderCurrentInspectionView>;
  list(): Promise<ProviderCurrentInspectionView[]>;
  stop(requestId: string): Promise<void>;
  acknowledge(requestId: string, publication: string): Promise<void>;
}
