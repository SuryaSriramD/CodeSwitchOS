// Structured task process observations. These are session-local events, not a durable journal.
const {spawn}=require('node:child_process');
const {randomUUID}=require('node:crypto');
exports.launchTask=function(selected,cwd,emit,complete,spawnChild=spawn,taskRunId=randomUUID()){
  const identity={taskRunId,taskId:selected.id,taskVersion:selected.version,label:selected.label,command:selected.command,args:[...selected.args],cwd,commandCoverage:'structuredTask',outputCoverage:'partial'};
  const child=spawnChild(selected.command,selected.args,{cwd,env:{...process.env,FORCE_COLOR:'0'},stdio:['ignore','pipe','pipe']});
  let startedAtMs=null,started=null,spawnError=null,finished=false;
  const observation=(phase,exitCode=null,signal=null)=>({...identity,phase,startedAtMs,endedAtMs:phase==='running'?null:Date.now(),durationMs:started===null||phase==='running'?null:Number((process.hrtime.bigint()-started)/1000000n),exitCode,signal});
  child.once('spawn',()=>{startedAtMs=Date.now();started=process.hrtime.bigint();emit({kind:'task',phase:'running',label:selected.label,taskRunId:identity.taskRunId,observation:observation('running')});});
  for(const [stream,channel]of[[child.stdout,'stdout'],[child.stderr,'stderr']])stream.on('data',chunk=>emit({kind:'output',channel,taskRunId:identity.taskRunId,text:String(chunk).slice(0,65536)}));
  const finish=result=>{
    if(finished)return;finished=true;
    emit({kind:'task',phase:result.phase,taskRunId:identity.taskRunId,exitCode:result.exitCode,signal:result.signal,...(spawnError?{message:spawnError}:{}),observation:result});
    complete(child);
  };
  child.once('error',error=>{spawnError=String(error);if(started===null)finish(observation('failed'));});
  // An inherited output pipe may remain open after process exit. Preserve the
  // observed result immediately; it does not prove output drainage or descendant settlement.
  child.once('exit',(code,signal)=>finish(observation('exited',signal?null:code,signal)));
  child.once('close',()=>finish(observation(spawnError?'failed':'unknown')));
  return {child,taskRunId:identity.taskRunId};
};
