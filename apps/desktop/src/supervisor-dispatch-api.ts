import type { SupervisorDispatchApi } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;

export function createSupervisorDispatchApi(invoke: Invoke | null): SupervisorDispatchApi {
  const call = <T>(command: string, args?: Record<string, unknown>): Promise<T> => invoke
    ? invoke<T>(command, args)
    : Promise.reject(new Error("Supervisor requests require the native desktop app and an eligible runtime. Browser preview cannot prepare or confirm a turn."));
  return {
    prepareSupervisorTurn: request => call("prepare_supervisor_turn", { request }),
    getSupervisorRequests: () => call("get_supervisor_requests"),
    getSupervisorTurns: () => call("get_supervisor_turns"),
    confirmSupervisorTurn: request => call("confirm_supervisor_turn", { request }),
    stopSupervisorRequest: commandId => call("stop_supervisor_request", { commandId }),
    getSupervisorReviewSelection: request => call("get_supervisor_review_selection", { request }),
  };
}
