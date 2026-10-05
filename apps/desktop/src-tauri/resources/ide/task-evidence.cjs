// Private metadata transport. Task output is never passed to this producer.
const {randomUUID}=require('node:crypto');
const UUID=/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
exports.validRunId=value=>typeof value==='string'&&UUID.test(value)&&value!=='00000000-0000-0000-0000-000000000000';
exports.createTaskEvidence=function(send,{setTimer=setTimeout,clearTimer=clearTimeout}={}){
  let runId=null,sequence=0,queue=[],timer=null,attempts=0,exhausted=false,closed=false;const seen=new Set();
  const delays=[500,1000,2000,4000];
  const cancel=()=>{if(timer!==null)clearTimer(timer);timer=null;};
  const transmit=()=>{
    cancel();if(closed||!queue.length)return;
    if(attempts>delays.length){exhausted=true;return;}
    send(queue[0]);if(closed)return;const delay=delays[attempts++];
    if(delay!==undefined){timer=setTimer(transmit,delay);timer?.unref?.();}else exhausted=true;
  };
  return {
    begin(id){if(closed)throw Error('Task metadata transport is closed');if(!exports.validRunId(id))throw Error('Native task run identity is required');if(queue.length)throw Error('Task evidence is pending; inspect before another launch');if(seen.has(id))throw Error('Native task run cannot execute again');if(seen.size>=128)throw Error('Task service identity bound reached; restart after retained completion');seen.add(id);cancel();runId=id;sequence=0;attempts=0;exhausted=false;},
    publish(data,observedAtMs=Date.now()){
      // A late child callback after control EOF cannot revive delivery. The
      // native owner records control-stream uncertainty; no exit is invented.
      if(closed)return false;
      if(!runId||queue.length>=5||sequence>=5)throw Error('Task evidence bound reached; no additional launch is available');
      const frame=Object.freeze({control:'taskObservationV1',runId,eventId:randomUUID(),sequence:++sequence,observedAtMs,data:Object.freeze(JSON.parse(JSON.stringify(data)))});
      if(Buffer.byteLength(JSON.stringify(frame))>16384)throw Error('Task metadata exceeds its bound');
      queue.push(frame);if(queue.length===1){attempts=0;transmit();}return true;
    },
    ack(frame){if(closed)return false;const first=queue[0];if(!first||frame.runId!==runId||frame.eventId!==first.eventId||frame.sequence!==first.sequence)return false;cancel();queue.shift();attempts=0;exhausted=false;if(queue.length)transmit();return true;},
    // Only the native owner may explicitly recover this original run. Re-send
    // one immutable metadata frame after automatic retries have exhausted; do
    // not begin a run, reset its retry budget, advance the queue or create IDs.
    retryOriginal(id){
      if(!exports.validRunId(id)||id!==runId)throw Error('Task metadata recovery requires its original run identity');
      if(closed)throw Error('Task metadata transport is closed');
      const retransmitted=queue.length>0&&exhausted;
      if(retransmitted)send(queue[0]);
      return {runId,pending:queue.length,exhausted,retransmitted};
    },
    pending(){return queue.length>0;},
    capacityAvailable(){return !closed&&seen.size<128;},
    status(){return {runId,pending:queue.length,exhausted};},
    // Closing control is absorbing. Keep pending immutable frames as unknown;
    // neither a queued ACK nor a timer already captured by the loop may drain it.
    close(){closed=true;cancel();},
  };
};
