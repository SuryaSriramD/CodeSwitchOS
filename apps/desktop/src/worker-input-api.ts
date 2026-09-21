import type { WorkerInputApi } from "@codeswitchos/shared";

type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export function createWorkerInputApi(invoke: Invoke | null): WorkerInputApi {
  const unavailable = () => Promise.reject(new Error("Answering original native input requests requires the desktop app."));
  return {
    getWorkerInputRequests: () => invoke ? invoke("get_worker_input_requests") : unavailable(),
    answerWorkerInput: request => invoke ? invoke("answer_worker_input", { request }) : unavailable(),
  };
}
