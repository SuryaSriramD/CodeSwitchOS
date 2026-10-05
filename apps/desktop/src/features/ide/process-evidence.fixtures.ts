import type { NativeProcessHistory, NativeProcessReceipt, TaskStartInput, TerminalEvidence } from "@codeswitchos/shared";
export function processReceipt(projectId = 'one', runId = 'run-one', revision = 1): NativeProcessReceipt {
  return {projectId,processRunId:runId,commandId:`event-${revision}`,eventId:revision===1?null:`event-${revision}`,revision,projectSequence:revision,requestDigest:'digest',duplicate:false,executionAvailable:false};
}
export function terminalEvidence(requestId: string, projectId = 'one', processRunId = `run-${requestId}`): TerminalEvidence {
  return {requestId,processRunId,receipt:processReceipt(projectId,processRunId),persistence:'retained',pendingObservations:0,detail:null,executionAvailable:false};
}
export function taskHistory(input: TaskStartInput, command = 'npm', args: string[] = [], phase: NativeProcessHistory['phase'] = 'launchIssued'): NativeProcessHistory {
  const revision=phase==='leaderExited'?4:phase==='spawnObserved'?3:2;
  const data=phase==='leaderExited'?{kind:'leaderExited' as const,startedAtMs:1000,endedAtMs:2000,durationMs:1000,exitCode:7,signal:null}:phase==='spawnObserved'?{kind:'spawnObserved' as const,startedAtMs:1000}:{kind:'launchIssued' as const};
  return {
    intent:{format:1,descriptor:{requestId:input.requestId,projectId:input.expectedProjectId,originalProjectRevision:input.expectedProjectRevision,binding:{...input.binding},kind:'namedTask',canonicalCwd:`/${input.expectedProjectId}`,program:command,args:[...args],definition:{taskId:input.taskId,version:input.version},nativeServiceSessionId:input.sessionId},processRunId:'run-one',projectLifecycleGeneration:0,coreInstance:'core',coreGeneration:1,preparedAtMs:900,originalDescriptorDigest:'original',retainedDescriptorDigest:'retained',descriptorRedacted:false,redactionVersion:1},
    receipt:processReceipt(input.expectedProjectId,'run-one',revision),observations:[{eventId:`event-${revision}`,sequence:revision-1,source:'packagedTaskHost',observedAtMs:2000,recordedAtMs:2001,data,detailRedacted:false,outputCoverage:'omitted',descendantSettlement:'unverified'}],
    liveCoreMatches:true,observationPending:phase!=='leaderExited',phase,executionAvailable:false,
  };
}
