// Native starts this packaged service in the verified working copy. Project code
// executes only after explicit task/debug requests; the language host is read-only.
const readline=require('node:readline'),fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto');
const root=fs.realpathSync(process.argv[2]),mode=process.argv[3];
const language=mode==='language'?require('./language.cjs').createLanguage(root):null;
let rust=null,rustStarting=null;const rustService=async()=>{if(rust)return rust;if(!rustStarting)rustStarting=require('./rust.cjs').createRust(root).then(value=>rust=value).finally(()=>rustStarting=null);return rustStarting;};
let sequence=0,events=[],debuggerInstance=null,task=null;
const writeFrame=value=>process.stdout.write(JSON.stringify(value)+'\n');
const taskEvidence=require('./task-evidence.cjs').createTaskEvidence(writeFrame);
const publishTaskEvent=event=>{
  emit(event);if(event.kind!=='task'||!event.observation)return;
  const o=event.observation;
  if(o.phase==='running')taskEvidence.publish({kind:'spawnObserved',startedAtMs:o.startedAtMs});
  else if(o.phase==='exited'&&(Number.isInteger(o.exitCode)||typeof o.signal==='string'))taskEvidence.publish({kind:'leaderExited',startedAtMs:o.startedAtMs,endedAtMs:o.endedAtMs,durationMs:o.durationMs,exitCode:o.signal?null:o.exitCode,signal:o.signal??null},o.endedAtMs);
  else if(o.phase==='failed')taskEvidence.publish({kind:'spawnFailed',detail:String(event.message??'Task spawn failed').slice(0,4096)});
  else taskEvidence.publish({kind:'observationUnknown',detail:'Task host could not observe a complete leader result'});
};
const emit=event=>{events.push({...event,sequence:++sequence});while(events.length>512)events.shift();};
const rel=value=>{if(typeof value!=='string'||!value||path.isAbsolute(value)||value.split(/[\\/]/).some(part=>part==='..'||part==='.git'))throw Error('Use a relative project path');const full=fs.realpathSync(path.join(root,value));if(!full.startsWith(root+path.sep))throw Error('Path leaves this working copy');return full;};
const taskDefinitions=()=>{
  const values=[];const pkgPath=path.join(root,'package.json');
  if(fs.existsSync(pkgPath)){const pkg=JSON.parse(fs.readFileSync(pkgPath,'utf8'));for(const [name,command]of Object.entries(pkg.scripts??{})){if(typeof command!=='string')continue;const manager=fs.existsSync(path.join(root,'pnpm-lock.yaml'))?'pnpm':fs.existsSync(path.join(root,'yarn.lock'))?'yarn':'npm';values.push({id:`package:${name}`,label:name,command:manager,args:['run',name],preview:command});}}
  const custom=path.join(root,'.vscode/tasks.json');if(fs.existsSync(custom)){const ts=require('./typescript/lib/typescript.js');const config=ts.parseConfigFileTextToJson(custom,fs.readFileSync(custom,'utf8'));if(config.error)throw Error(ts.flattenDiagnosticMessageText(config.error.messageText,'\n'));for(const item of config.config.tasks??[]){if(item.type!=='process'||typeof item.command!=='string'||!Array.isArray(item.args??[])||(item.args??[]).some(arg=>typeof arg!=='string'))continue;values.push({id:`task:${item.label}`,label:item.label,command:item.command,args:item.args??[],preview:[item.command,...(item.args??[])].join(' ')});}}
  return values.slice(0,100).map(value=>({...value,version:crypto.createHash('sha256').update(JSON.stringify(value)).digest('hex')}));
};
async function handle(request){
  if(request.method==='events'){const after=request.afterSequence??0;return {events:events.filter(event=>event.sequence>after),sequence,reset:events[0]?.sequence>after+1};}
  if(language){if(request.method==='tasks')return taskDefinitions();if(request.language==='rust')return (await rustService())(request);return language(request);}
  if(request.method==='taskStart')throw Error('Task launch requires the native durable task-start API');
  if(request.method==='_nativeTaskEvidenceRetry')return taskEvidence.retryOriginal(request.taskRunId);
  if(request.method==='_nativeTaskPrepare'){
    if(task||taskEvidence.pending())throw Error('A task is active or its evidence is pending');if(!taskEvidence.capacityAvailable())throw Error('Task service identity bound reached; restart after retained completion');
    const selected=taskDefinitions().find(value=>value.id===request.taskId);if(!selected||selected.version!==request.version)throw Error('Task configuration changed. Review it before running.');return selected;
  }
  if(request.method==='_nativeTaskStart'){
    if(task||taskEvidence.pending())throw Error('A task is active or its evidence is pending');
    taskEvidence.begin(request.taskRunId);
    const selected=taskDefinitions().find(value=>value.id===request.taskId);
    if(!selected||selected.version!==request.version){taskEvidence.publish({kind:'launchNotStarted',detail:'Task configuration changed before spawn'});throw Error('Task configuration changed. Review it before running.');}
    try{const launched=require('./task-observation.cjs').launchTask(selected,root,publishTaskEvent,child=>{if(task===child)task=null;},undefined,request.taskRunId);task=launched.child;return {started:true,taskRunId:launched.taskRunId};}catch(error){taskEvidence.publish({kind:'spawnFailed',detail:String(error.message??error).slice(0,4096)});throw error;}
  }
  if(request.method==='taskStop'){task?.kill('SIGTERM');return {stopping:!!task};}
  if(request.method==='debugStart'){if(debuggerInstance)throw Error('Stop the current debug session first');rel(request.program);const entries=request.breakpoints??[{path:request.program,lines:request.lines??[]}];if(!Array.isArray(entries)||entries.length>64)throw Error('Too many breakpoint files');for(const entry of entries){rel(entry.path);if(!Array.isArray(entry.lines)||entry.lines.length>200||entry.lines.some(line=>!Number.isInteger(line)||line<1))throw Error('Invalid breakpoint line');}debuggerInstance=await require('./debug.cjs').createDebugger(root,emit);try{return {sessionId:await debuggerInstance.launch(request.program,entries)};}catch(error){await debuggerInstance.stop();debuggerInstance=null;throw error;}}
  if(request.method==='debugCommand'){if(!debuggerInstance)throw Error('No debugger is running');return debuggerInstance.command(request.sessionId,request.command,request.arguments??{});}
  if(request.method==='debugStop'){await debuggerInstance?.stop();debuggerInstance=null;return {stopped:true};}
  throw Error('Unsupported development service operation');
}
const input=readline.createInterface({input:process.stdin,crlfDelay:Infinity});
input.on('line',line=>{if(Buffer.byteLength(line)>4*1024*1024){process.exitCode=2;input.close();return;}let request;try{request=JSON.parse(line);}catch{return;}if(request.control==='taskAckV1'){taskEvidence.ack(request);return;}Promise.resolve().then(()=>handle(request.payload)).then(result=>process.stdout.write(JSON.stringify({id:request.id,result})+'\n'),error=>process.stdout.write(JSON.stringify({id:request.id,error:String(error.message??error)})+'\n'));});
input.on('close',async()=>{taskEvidence.close();task?.kill('SIGTERM');await debuggerInstance?.stop();await rust?.close();process.exit();});
