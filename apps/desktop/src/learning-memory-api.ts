import type { LearningMemoryApi } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export function createLearningMemoryApi(invoke: Invoke | null): LearningMemoryApi {
 const call = <T>(command: string, args?: Record<string, unknown>): Promise<T> => invoke ? invoke<T>(command, args) : Promise.reject(Error("Memory controls require the native desktop app."));
 return {
  submitLearningMemoryMetadata: request => call("submit_learning_memory_metadata", { request }),
  getLearningMemoryMetadataStatus: requestId => call("learning_memory_metadata_status", { requestId }),
  listLearningMemoryMetadata: () => call("learning_memory_metadata_tasks"),
  stopLearningMemoryMetadata: requestId => call("stop_learning_memory_metadata", { requestId }),
  acknowledgeLearningMemoryMetadata: (requestId, publication) => call("acknowledge_learning_memory_metadata", { requestId, publication }),
 };
}
