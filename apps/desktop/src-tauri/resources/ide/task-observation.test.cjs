const {test}=require('node:test'),assert=require('node:assert/strict'),{EventEmitter}=require('node:events');
const {launchTask}=require('./task-observation.cjs');
const selected={id:'package:test',version:'reviewed-hash',label:'test',command:'npm',args:['run','test'],preview:'node test.js'};
function fixture(){const events=[],child=new EventEmitter();child.stdout=new EventEmitter();child.stderr=new EventEmitter();let completed=0;const launched=launchTask(selected,'/exact/copy',event=>events.push(event),value=>{assert.equal(value,child);completed++;},(command,args,options)=>{assert.equal(command,'npm');assert.deepEqual(args,['run','test']);assert.equal(options.cwd,'/exact/copy');return child;});return {events,child,launched,completed:()=>completed};}
test('retains exact structured task identity and observed nonzero status independently of output',()=>{
 const {events,child,launched,completed}=fixture();child.emit('spawn');child.stdout.emit('data',Buffer.from('all checks passed'));
 child.emit('exit',7,null);assert.equal(events.length,3);assert.equal(completed(),1);child.emit('close',7,null);
 assert.equal(completed(),1);assert.equal(events.length,3);const result=events.at(-1).observation;
 assert.equal(result.taskRunId,launched.taskRunId);assert.equal(events[1].taskRunId,launched.taskRunId);
 assert.deepEqual({...result,startedAtMs:0,endedAtMs:0,durationMs:0},{taskRunId:launched.taskRunId,taskId:'package:test',taskVersion:'reviewed-hash',label:'test',command:'npm',args:['run','test'],cwd:'/exact/copy',commandCoverage:'structuredTask',outputCoverage:'partial',phase:'exited',startedAtMs:0,endedAtMs:0,durationMs:0,exitCode:7,signal:null});
 assert(result.startedAtMs>0);assert(result.endedAtMs>=result.startedAtMs);assert(result.durationMs>=0);
 child.emit('close',7,null);assert.equal(completed(),1);assert.equal(events.length,3);
});
test('signal termination keeps exitCode null and spawn failure never claims process start',()=>{
 const signalled=fixture();signalled.child.emit('spawn');signalled.child.emit('exit',null,'SIGTERM');signalled.child.emit('close',null,'SIGTERM');
 assert.equal(signalled.events.at(-1).observation.signal,'SIGTERM');assert.equal(signalled.events.at(-1).observation.exitCode,null);
 const failed=fixture();failed.child.emit('error',Error('ENOENT'));failed.child.emit('close',-2,null);
 assert.equal(failed.events.length,1);assert.equal(failed.events[0].phase,'failed');assert.equal(failed.events[0].observation.startedAtMs,null);assert.equal(failed.events[0].observation.durationMs,null);assert.equal(failed.events[0].observation.exitCode,null);
});
test('never manufactures an exit status from a close-only observation',()=>{
 const {child,events}=fixture();child.emit('spawn');child.emit('close',0,null);
 assert.equal(events.at(-1).phase,'unknown');assert.equal(events.at(-1).observation.exitCode,null);
});

test('process observation does not wait for inherited output pipes to close',()=>{
 const {child,events,completed}=fixture();child.emit('spawn');child.emit('exit',0,null);
 assert.equal(completed(),1);assert.equal(events.at(-1).observation.exitCode,0);
 child.stdout.emit('data',Buffer.from('late descendant output'));assert.equal(events.at(-1).kind,'output');assert.equal(events.at(-1).taskRunId,events[0].taskRunId);
 child.emit('close',0,null);assert.equal(completed(),1);assert.equal(events.filter(event=>event.kind==='task').length,2);
});
