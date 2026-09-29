// Native starts this packaged service in the verified working copy. Project code
// executes only after explicit task/debug requests; the language host is read-only.
const readline=require('node:readline'),fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),{spawn}=require('node:child_process');
const root=fs.realpathSync(process.argv[2]),mode=process.argv[3];
const language=mode==='language'?require('./language.cjs').createLanguage(root):null;
let rust=null,rustStarting=null;const rustService=async()=>{if(rust)return rust;if(!rustStarting)rustStarting=require('./rust.cjs').createRust(root).then(value=>rust=value).finally(()=>rustStarting=null);return rustStarting;};
let sequence=0,events=[],debuggerInstance=null,task=null;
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
  if(request.method==='taskStart'){
    if(task)throw Error('A task is already running');const selected=taskDefinitions().find(value=>value.id===request.taskId);if(!selected||selected.version!==request.version)throw Error('Task configuration changed. Review it before running.');
    task=spawn(selected.command,selected.args,{cwd:root,env:{...process.env,FORCE_COLOR:'0'},stdio:['ignore','pipe','pipe']});const child=task;emit({kind:'task',phase:'running',label:selected.label});for(const [stream,channel]of[[child.stdout,'stdout'],[child.stderr,'stderr']])stream.on('data',chunk=>emit({kind:'output',channel,text:String(chunk).slice(0,65536)}));child.once('error',error=>{emit({kind:'task',phase:'failed',message:String(error)});task=null;});child.once('exit',(code,signal)=>{emit({kind:'task',phase:'exited',exitCode:code,signal});task=null;});return {started:true};
  }
  if(request.method==='taskStop'){task?.kill('SIGTERM');return {stopping:!!task};}
  if(request.method==='debugStart'){if(debuggerInstance)throw Error('Stop the current debug session first');rel(request.program);const entries=request.breakpoints??[{path:request.program,lines:request.lines??[]}];if(!Array.isArray(entries)||entries.length>64)throw Error('Too many breakpoint files');for(const entry of entries){rel(entry.path);if(!Array.isArray(entry.lines)||entry.lines.length>200||entry.lines.some(line=>!Number.isInteger(line)||line<1))throw Error('Invalid breakpoint line');}debuggerInstance=await require('./debug.cjs').createDebugger(root,emit);try{return {sessionId:await debuggerInstance.launch(request.program,entries)};}catch(error){await debuggerInstance.stop();debuggerInstance=null;throw error;}}
  if(request.method==='debugCommand'){if(!debuggerInstance)throw Error('No debugger is running');return debuggerInstance.command(request.sessionId,request.command,request.arguments??{});}
  if(request.method==='debugStop'){await debuggerInstance?.stop();debuggerInstance=null;return {stopped:true};}
  throw Error('Unsupported development service operation');
}
const input=readline.createInterface({input:process.stdin,crlfDelay:Infinity});
input.on('line',line=>{if(Buffer.byteLength(line)>4*1024*1024){process.exitCode=2;input.close();return;}let request;try{request=JSON.parse(line);}catch{return;}Promise.resolve().then(()=>handle(request.payload)).then(result=>process.stdout.write(JSON.stringify({id:request.id,result})+'\n'),error=>process.stdout.write(JSON.stringify({id:request.id,error:String(error.message??error)})+'\n'));});
input.on('close',async()=>{task?.kill('SIGTERM');await debuggerInstance?.stop();await rust?.close();process.exit();});
