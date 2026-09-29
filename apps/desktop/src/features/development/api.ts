import { invoke } from "@tauri-apps/api/core";

export interface DevelopmentScope { expectedProjectId: string; expectedProjectRevision: number; }
export type TaskStatus = "queued" | "reserved" | "stopRequested" | "completed" | "failed" | "stopped" | "recoveryRequired";
export interface TaskInput {
  id: string; title: string; instructions: string; parentTaskId: string | null;
  dependsOn: string[]; provider: "codex" | "claude"; workingCopyId: string;
}
export interface DevelopmentTask extends TaskInput {
  workingCopyPath: string; status: TaskStatus; progress: string;
  attemptId: string | null; contextCursor: number;
}
export interface ContextEntry {
  sequence: number; taskId: string | null;
  provenance: { kind: "user" } | { kind: "scheduler" } | { kind: "task"; taskId: string; attemptId: string };
  text: string; recordedAt: string;
}
export interface DevelopmentGraph {
  scope: DevelopmentScope; revision: number; tasks: DevelopmentTask[];
  lastSequence: number; context: ContextEntry[]; executionAvailable: boolean;
}
export type DevelopmentOperation =
  | { kind: "addTasks"; tasks: TaskInput[] }
  | { kind: "requestStop"; taskId: string }
  | { kind: "appendContext"; taskId: string | null; text: string };
export interface DevelopmentCommand {
  commandId: string; scope: DevelopmentScope; expectedRevision: number; operation: DevelopmentOperation;
}
export interface DevelopmentApi {
  graph(projectId: string): Promise<DevelopmentGraph>;
  update(request: DevelopmentCommand): Promise<DevelopmentGraph>;
}
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
const statuses = new Set<TaskStatus>(["queued", "reserved", "stopRequested", "completed", "failed", "stopped", "recoveryRequired"]);
const integer = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value);

/** Reject crossed project replies before they can populate or authorize this panel. */
export function validateGraph(value: unknown, projectId: string): DevelopmentGraph {
  if (!record(value) || !record(value.scope) || value.scope.expectedProjectId !== projectId || !integer(value.scope.expectedProjectRevision)
    || !integer(value.revision) || !integer(value.lastSequence) || typeof value.executionAvailable !== "boolean"
    || !Array.isArray(value.tasks) || value.tasks.length > 256 || !Array.isArray(value.context) || value.context.length > 512) {
    throw new Error("Project task response is invalid. Refresh this project before continuing.");
  }
  const ids = new Set<string>();
  for (const task of value.tasks) {
    if (!record(task) || typeof task.id !== "string" || !task.id || ids.has(task.id)
      || typeof task.title !== "string" || typeof task.instructions !== "string" || typeof task.workingCopyId !== "string"
      || typeof task.workingCopyPath !== "string" || typeof task.progress !== "string"
      || !statuses.has(task.status as TaskStatus) || !["codex", "claude"].includes(task.provider as string)
      || (task.parentTaskId !== null && typeof task.parentTaskId !== "string")
      || (task.attemptId !== null && typeof task.attemptId !== "string") || !integer(task.contextCursor)
      || !Array.isArray(task.dependsOn) || !task.dependsOn.every(id => typeof id === "string")) {
      throw new Error("Project task response contains an invalid task.");
    }
    ids.add(task.id);
  }
  let previous = 0;
  for (const entry of value.context) {
    if (!record(entry) || !integer(entry.sequence) || entry.sequence <= previous || entry.sequence > value.lastSequence
      || typeof entry.text !== "string" || typeof entry.recordedAt !== "string"
      || (entry.taskId !== null && !ids.has(entry.taskId as string)) || !record(entry.provenance)
      || !["user", "scheduler", "task"].includes(entry.provenance.kind as string)
      || (entry.provenance.kind === "task" && (!ids.has(entry.provenance.taskId as string)
        || entry.provenance.taskId !== entry.taskId || typeof entry.provenance.attemptId !== "string"))) {
      throw new Error("Project task response contains invalid shared context.");
    }
    previous = entry.sequence;
  }
  return value as unknown as DevelopmentGraph;
}

export function createDevelopmentApi(native: boolean, call: Invoke = invoke): DevelopmentApi {
  async function request(command: string, data: unknown, projectId: string) {
    if (!native) throw new Error("Open the desktop app to save project tasks and shared context.");
    return validateGraph(await call<unknown>(command, { request: data }), projectId);
  }
  return {
    graph: projectId => request("get_development_graph", { projectId }, projectId),
    update: data => request("update_development_graph", data, data.scope.expectedProjectId),
  };
}
