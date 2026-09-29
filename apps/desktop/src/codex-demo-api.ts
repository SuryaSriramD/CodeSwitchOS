import { invoke } from "@tauri-apps/api/core";

export type CodexDemoPhase = "preparing" | "running" | "completed" | "failed" | "stopping" | "stopped" | "interrupted";
export interface CodexDemoRun {
  id: string;
  phase: CodexDemoPhase;
  directory: string;
  events: { sequence: number; kind: "message" | "command" | "file" | "status" | "error"; text: string }[];
  usage: { inputTokens: number; outputTokens: number; cachedInputTokens: number } | null;
  diff: string | null;
  error: string | null;
  check: { success: boolean; output: string } | null;
}
export interface CodexDemoStatus {
  runtimeAvailable: boolean;
  signedIn: boolean;
  runtimeVersion: string | null;
  error: string | null;
  run: CodexDemoRun | null;
}
export interface CodexDemoApi {
  status(): Promise<CodexDemoStatus>;
  start(commandId: string): Promise<CodexDemoStatus>;
  stop(runId: string): Promise<CodexDemoStatus>;
}

export function createCodexDemoApi(native: boolean): CodexDemoApi {
  if (!native) {
    const unavailable = async (): Promise<CodexDemoStatus> => ({ runtimeAvailable: false, signedIn: false,
      runtimeVersion: null, error: "Open the CodeSwitchOS desktop app to run the live Codex demo.", run: null });
    return { status: unavailable, start: unavailable, stop: unavailable };
  }
  return {
    status: () => invoke<CodexDemoStatus>("get_codex_demo_status"),
    start: commandId => invoke<CodexDemoStatus>("start_codex_demo", { request: { commandId } }),
    stop: runId => invoke<CodexDemoStatus>("stop_codex_demo", { request: { runId } }),
  };
}
