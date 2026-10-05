const {test}=require('node:test'),assert=require('node:assert/strict'),{randomUUID}=require('node:crypto');
const {createTaskEvidence}=require('./task-evidence.cjs');
function fixture(){const sent=[],timers=[];const channel=createTaskEvidence(value=>sent.push(JSON.parse(JSON.stringify(value))),{setTimer:fn=>{timers.push(fn);return timers.length;},clearTimer:()=>{}});return {channel,sent,timers};}
test('lost ACK retransmits exact immutable metadata, never creates a second run',()=>{const {channel,sent,timers}=fixture();const id=randomUUID();channel.begin(id);channel.publish({kind:'spawnObserved',startedAtMs:10},11);timers.shift()();assert.deepEqual(sent[0],sent[1]);assert.throws(()=>channel.begin(randomUUID()),/pending/);assert.equal(channel.ack({...sent[0],eventId:randomUUID()}),false);assert.equal(channel.ack(sent[0]),true);assert.equal(channel.pending(),false);assert.throws(()=>channel.begin(id),/again/);});
test('next observation waits for exact previous ACK and queue exhaustion stays pending',()=>{const {channel,sent,timers}=fixture();channel.begin(randomUUID());channel.publish({kind:'spawnObserved',startedAtMs:10},11);channel.publish({kind:'leaderExited',startedAtMs:10,endedAtMs:20,durationMs:10,exitCode:3,signal:null},20);assert.equal(sent.length,1);channel.ack(sent[0]);assert.equal(sent.at(-1).sequence,2);while(timers.length)timers.shift()();assert(channel.pending());assert(channel.status().exhausted);assert(sent.filter(frame=>frame.sequence===2).length<=5);assert.throws(()=>channel.begin(randomUUID()),/pending/);});
test('metadata identities, count and byte bounds fail before another launch',()=>{const {channel}=fixture();assert.throws(()=>channel.begin('fake'),/identity/);channel.begin(randomUUID());for(let i=0;i<5;i++)channel.publish({kind:'observationUnknown',detail:'fixture'},10);assert.throws(()=>channel.publish({kind:'observationUnknown',detail:'sixth'},10),/bound/);const other=fixture();other.channel.begin(randomUUID());assert.throws(()=>other.channel.publish({detail:'x'.repeat(17000)}),/bound/);});
test('task output resembling private frames remains encoded output data',()=>{const raw='{"control":"taskObservationV1","runId":"forged"}\n{"control":"taskAckV1"}\n';const wire=JSON.stringify({id:2,result:{events:[{kind:'output',channel:'stdout',text:raw}]}})+'\n';assert.equal(wire.trimEnd().split('\n').length,1);const reply=JSON.parse(wire);assert.equal(reply.control,undefined);assert.equal(reply.result.events[0].text,raw);});

function boundedFixture(){
  const sent=[],timers=new Map();let nextTimer=0;
  const channel=createTaskEvidence(value=>sent.push(JSON.parse(JSON.stringify(value))),{
    setTimer:fn=>{const id=++nextTimer;timers.set(id,fn);return id;},
    clearTimer:id=>timers.delete(id),
  });
  const exhaust=()=>{while(timers.size){const [id,fn]=timers.entries().next().value;timers.delete(id);fn();}};
  return {channel,sent,timers,exhaust};
}
test('original metadata retry preserves active and exhausted automatic retry budgets',()=>{
  const {channel,sent,timers,exhaust}=boundedFixture();const id=randomUUID();
  channel.begin(id);channel.publish({kind:'spawnObserved',startedAtMs:10},11);
  const original=sent[0];
  for(const wrong of [randomUUID(),'invalid',null])assert.throws(()=>channel.retryOriginal(wrong),/original run identity/);
  for(let i=0;i<4;i++)assert.deepEqual(channel.retryOriginal(id),{runId:id,pending:1,exhausted:false,retransmitted:false});
  assert.equal(sent.length,1);assert.equal(timers.size,1);
  exhaust();assert.equal(sent.length,5);assert.equal(timers.size,0);
  for(let i=0;i<3;i++){
    const before=sent.length;
    assert.deepEqual(channel.retryOriginal(id),{runId:id,pending:1,exhausted:true,retransmitted:true});
    assert.equal(sent.length,before+1);assert.deepEqual(sent.at(-1),original);
    assert.equal(timers.size,0);exhaust();assert.equal(sent.length,before+1);
  }
  assert.equal(channel.pending(),true);assert.throws(()=>channel.begin(randomUUID()),/pending/);
});
test('metadata recovery advances only through exact ACKs without restarting the task',()=>{
  const {EventEmitter}=require('node:events');
  const {launchTask}=require('./task-observation.cjs');
  const {channel,sent,timers,exhaust}=boundedFixture();const id=randomUUID();
  const child=new EventEmitter();child.stdout=new EventEmitter();child.stderr=new EventEmitter();
  let taskStarts=0,completions=0;
  channel.begin(id);
  const launched=launchTask({id:'task:fixture',version:'a'.repeat(64),label:'Fixture',command:'synthetic-no-process',args:[]},'/synthetic',event=>{
    if(event.kind!=='task')return;const o=event.observation;
    if(o.phase==='running')channel.publish({kind:'spawnObserved',startedAtMs:o.startedAtMs},o.startedAtMs);
    if(o.phase==='exited')channel.publish({kind:'leaderExited',startedAtMs:o.startedAtMs,endedAtMs:o.endedAtMs,durationMs:o.durationMs,exitCode:o.exitCode,signal:o.signal},o.endedAtMs);
  },()=>{completions++;},()=>{taskStarts++;return child;},id);
  assert.equal(launched.taskRunId,id);child.emit('spawn');child.emit('exit',3,null);
  assert.equal(taskStarts,1);assert.equal(completions,1);assert.equal(channel.status().pending,2);
  exhaust();assert.equal(sent.length,5);const first=sent[0];
  assert.equal(channel.retryOriginal(id).retransmitted,true);assert.deepEqual(sent.at(-1),first);
  assert.equal(channel.ack({...first,eventId:randomUUID()}),false);assert.equal(channel.status().pending,2);
  assert.equal(channel.ack(first),true);const terminal=sent.at(-1);
  assert.equal(terminal.runId,id);assert.equal(terminal.sequence,2);assert.equal(terminal.data.kind,'leaderExited');assert.equal(terminal.data.exitCode,3);
  assert.equal(channel.retryOriginal(id).retransmitted,false);assert.equal(sent.filter(frame=>frame.sequence===2).length,1);
  exhaust();assert.equal(sent.filter(frame=>frame.sequence===2).length,5);
  assert.equal(channel.retryOriginal(id).retransmitted,true);assert.deepEqual(sent.at(-1),terminal);
  assert.equal(channel.ack(first),false);assert.equal(channel.ack(terminal),true);
  const delivered=sent.length;
  assert.deepEqual(channel.retryOriginal(id),{runId:id,pending:0,exhausted:false,retransmitted:false});
  assert.equal(sent.length,delivered);assert.equal(timers.size,0);
  assert.throws(()=>channel.begin(id),/again/);assert.equal(taskStarts,1);assert.equal(completions,1);
  channel.begin(randomUUID());assert.throws(()=>channel.retryOriginal(id),/original run identity/);assert.equal(sent.length,delivered);
});
test('metadata recovery cannot expand the queue or revive a closed transport',()=>{
  const {channel,sent,timers,exhaust}=boundedFixture();const id=randomUUID();channel.begin(id);
  for(let i=0;i<5;i++)channel.publish({kind:'observationUnknown',detail:`fixture-${i}`},10+i);
  exhaust();const head=sent[0];assert.equal(sent.length,5);
  channel.retryOriginal(id);assert.deepEqual(sent.at(-1),head);assert.equal(channel.status().pending,5);
  assert.throws(()=>channel.publish({kind:'observationUnknown',detail:'sixth'},16),/bound/);
  assert.throws(()=>channel.begin(id),/pending/);
  channel.close();const before=sent.length;
  assert.throws(()=>channel.retryOriginal(id),/closed/);assert.equal(sent.length,before);assert.equal(timers.size,0);
});

test('closed task control retains queued uncertainty and ignores late ACKs and captured timers',()=>{
  const {channel,sent,timers}=boundedFixture();const id=randomUUID();channel.begin(id);
  channel.publish({kind:'spawnObserved',startedAtMs:10},11);
  channel.publish({kind:'leaderExited',startedAtMs:10,endedAtMs:20,durationMs:10,exitCode:3,signal:null},20);
  const first=sent[0],captured=[...timers.values()][0];assert.equal(channel.status().pending,2);
  channel.close();const before=sent.length;assert.equal(timers.size,0);
  captured();assert.equal(sent.length,before);assert.equal(timers.size,0);
  assert.equal(channel.ack(first),false);assert.equal(channel.status().pending,2);
  assert.equal(channel.publish({kind:'observationUnknown',detail:'late callback'},21),false);
  assert.equal(channel.status().pending,2);assert.equal(sent.length,before);assert.equal(timers.size,0);
  assert.throws(()=>channel.begin(randomUUID()),/closed/);assert.throws(()=>channel.retryOriginal(id),/closed/);
  assert.equal(channel.capacityAvailable(),false);channel.close();captured();assert.equal(sent.length,before);
});
test('genuine helper exit after control EOF cannot emit metadata or restart delivery',()=>{
  const {EventEmitter}=require('node:events');const {launchTask}=require('./task-observation.cjs');
  const {channel,sent,timers}=boundedFixture();const id=randomUUID();
  const child=new EventEmitter();child.stdout=new EventEmitter();child.stderr=new EventEmitter();
  let taskStarts=0,completions=0;const exits=[];channel.begin(id);
  launchTask({id:'task:fixture',version:'a'.repeat(64),label:'Fixture',command:'synthetic-no-process',args:[]},'/synthetic',event=>{
    if(event.kind!=='task')return;const o=event.observation;
    if(o.phase==='running')channel.publish({kind:'spawnObserved',startedAtMs:o.startedAtMs},o.startedAtMs);
    if(o.phase==='exited')exits.push(channel.publish({kind:'leaderExited',startedAtMs:o.startedAtMs,endedAtMs:o.endedAtMs,durationMs:o.durationMs,exitCode:o.exitCode,signal:o.signal},o.endedAtMs));
  },()=>{completions++;},()=>{taskStarts++;return child;},id);
  child.emit('spawn');const original=sent[0];channel.close();
  assert.doesNotThrow(()=>child.emit('exit',7,null));child.emit('close');
  assert.deepEqual(exits,[false]);assert.equal(taskStarts,1);assert.equal(completions,1);
  assert.deepEqual(sent,[original]);assert.equal(channel.status().pending,1);assert.equal(timers.size,0);
  assert.equal(channel.ack(original),false);assert.equal(channel.status().pending,1);
});
test('closure during metadata send cannot install an automatic retry afterward',()=>{
  const sent=[],timers=[];let channel;
  channel=createTaskEvidence(frame=>{sent.push(frame);channel.close();},{setTimer:fn=>{timers.push(fn);return timers.length;},clearTimer:()=>{}});
  const id=randomUUID();channel.begin(id);channel.publish({kind:'spawnObserved',startedAtMs:10},11);
  assert.equal(sent.length,1);assert.equal(timers.length,0);assert.equal(channel.pending(),true);
  assert.equal(channel.ack(sent[0]),false);assert.throws(()=>channel.retryOriginal(id),/closed/);
});
