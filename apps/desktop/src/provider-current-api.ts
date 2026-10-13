import type { ProviderCurrentApi } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export function createProviderCurrentApi(invoke: Invoke): ProviderCurrentApi {
  return {
    submit: requestId => invoke("submit_provider_connection_inspection", { requestId }),
    status: requestId => invoke("provider_connection_inspection_status", { requestId }),
    list: () => invoke("provider_connection_inspection_tasks"),
    stop: requestId => invoke("stop_provider_connection_inspection", { requestId }),
    acknowledge: (requestId, publication) => invoke("acknowledge_provider_connection_inspection", { requestId, publication }),
  };
}
