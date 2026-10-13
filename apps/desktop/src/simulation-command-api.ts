import type { SimulationCommandsApi } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export function createSimulationCommandsApi(invoke: Invoke): SimulationCommandsApi {
  return {
    submit: request => invoke("submit_simulation_command", { request }),
    status: commandId => invoke("simulation_command_status", { commandId }),
    list: () => invoke("simulation_command_tasks"),
    stop: commandId => invoke("stop_simulation_command", { commandId }),
    acknowledge: (commandId, publication) => invoke("acknowledge_simulation_command", { commandId, publication }),
  };
}
