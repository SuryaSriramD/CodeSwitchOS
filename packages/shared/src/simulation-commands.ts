import type { AppSnapshot, ProposeDemoPlanInput } from "./index";
export type SimulationOperation = ({ type: "proposeDemoPlan" } & ProposeDemoPlanInput)
  | { type: "confirmPlan" | "advanceSimulation" | "stopTeam" | "restartSupervisor" };
export interface SimulationRequest { commandId: string; expectedRevision: number; operation: SimulationOperation }
export interface SimulationCommandView {
  requestId: string; requestDigest: string; returned: boolean; joined: boolean; stopped: boolean; recoveryRequired: boolean;
  snapshot: AppSnapshot | null; error: string | null; publication: string | null;
}
/** Local simulation metadata only; these controls never release a native agent. */
export interface SimulationCommandsApi {
  submit(request: SimulationRequest): Promise<SimulationCommandView>;
  status(commandId: string): Promise<SimulationCommandView>;
  list(): Promise<SimulationCommandView[]>;
  stop(commandId: string): Promise<void>;
  acknowledge(commandId: string, publication: string): Promise<void>;
}
