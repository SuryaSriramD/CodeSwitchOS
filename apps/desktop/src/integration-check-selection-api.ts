import type { IntegrationCheckSelectionApi } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export function createIntegrationCheckSelectionApi(invoke: Invoke | null): IntegrationCheckSelectionApi {
  const call = <T>(command: string, request: unknown): Promise<T> => invoke ? invoke<T>(command, { request })
    : Promise.reject(new Error("Required integration-check selection needs the native desktop app. No selection or check is simulated."));
  return {
    readIntegrationCheckSelectionContext: r => call("read_integration_check_selection_context", r),
    selectRequiredIntegrationChecks: r => call("select_required_integration_checks", r),
    getIntegrationCheckSelectionLookup: r => call("get_integration_check_selection_lookup", r),
    inspectIntegrationCheckSelection: r => call("inspect_integration_check_selection", r),
    getIntegrationCheckSelectionReadStatus: r => call("get_integration_check_selection_read_status", r),
  };
}
