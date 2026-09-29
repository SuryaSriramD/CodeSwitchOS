// Microsoft js-debug DAP transport, including child-target startDebugging handshakes.
const net=require('node:net'), path=require('node:path'), {spawn}=require('node:child_process');
exports.createDebugger=async function(root,notify){
  const adapter=spawn(process.execPath,[path.join(__dirname,'js-debug/src/dapDebugServer.js'),'0','127.0.0.1'],{cwd:root,stdio:['ignore','pipe','pipe'],env:{...process.env,NODE_OPTIONS:'',ELECTRON_RUN_AS_NODE:''}});
  const port=await new Promise((resolve,reject)=>{let text='';const timeout=setTimeout(()=>reject(Error('Debug adapter startup timed out')),10000);adapter.once('error',reject);adapter.once('exit',()=>reject(Error('Debug adapter exited during startup')));adapter.stdout.on('data',chunk=>{text+=chunk;const match=text.match(/Debug server listening at 127\.0\.0\.1:(\d+)/);if(match){clearTimeout(timeout);resolve(Number(match[1]));}});});
  adapter.stderr.on('data',data=>notify({kind:'output',channel:'debug',text:String(data)}));
  const clients=new Map();let nextClient=0;const breakpoints=new Map();
  async function connect(config){
    const id=String(++nextClient),socket=net.connect({port,host:'127.0.0.1'});await new Promise((resolve,reject)=>{socket.once('connect',resolve);socket.once('error',reject);});
    let buffer=Buffer.alloc(0),sequence=0,entryResumed=false;const pending=new Map();
    const write=body=>{const bytes=Buffer.from(JSON.stringify(body));socket.write(`Content-Length: ${bytes.length}\r\n\r\n`);socket.write(bytes);};
    const request=(command,args={})=>new Promise((resolve,reject)=>{const seq=++sequence;const timer=setTimeout(()=>{pending.delete(seq);reject(Error(`Debugger ${command} timed out`));},15000);pending.set(seq,{resolve,reject,timer});write({seq,type:'request',command,arguments:args});});
    const client={id,request,socket};clients.set(id,client);
    socket.on('close',()=>{clients.delete(id);for(const p of pending.values()){clearTimeout(p.timer);p.reject(Error('Debug connection closed'));}notify({kind:'debug',sessionId:id,event:'connectionClosed'});});socket.on('error',()=>{});
    socket.on('data',chunk=>{buffer=Buffer.concat([buffer,chunk]);if(buffer.length>8*1024*1024){socket.destroy();return;}while(true){const header=buffer.indexOf('\r\n\r\n');if(header<0)return;const length=Number(buffer.subarray(0,header).toString().match(/Content-Length: (\d+)/i)?.[1]);if(!Number.isSafeInteger(length)||length>4*1024*1024){socket.destroy();return;}if(buffer.length<header+4+length)return;const body=JSON.parse(buffer.subarray(header+4,header+4+length));buffer=buffer.subarray(header+4+length);
      if(body.type==='response'){const p=pending.get(body.request_seq);if(p){clearTimeout(p.timer);pending.delete(body.request_seq);body.success?p.resolve(body.body??{}):p.reject(Error(body.message??'Debugger rejected request'));}}
      else if(body.type==='event'){if(body.event==='stopped'&&body.body?.reason==='entry'&&!entryResumed){entryResumed=true;(async()=>{for(const [file,lines]of breakpoints)await request('setBreakpoints',{source:{path:path.join(root,file)},breakpoints:lines.map(line=>({line}))});await request('continue',{threadId:body.body.threadId});})().catch(error=>notify({kind:'output',channel:'debug',text:String(error)}));continue;}if(['stopped','continued','terminated','breakpoint','thread'].includes(body.event))notify({kind:'debug',sessionId:id,event:body.event,body:body.body});if(body.event==='output'&&body.body?.category!=='telemetry')notify({kind:'output',channel:'debug',text:body.body?.output??''});}
      else if(body.type==='request'){if(body.command==='startDebugging'){connect({...body.arguments.configuration,request:body.arguments.request}).then(()=>write({seq:++sequence,type:'response',request_seq:body.seq,command:body.command,success:true})).catch(error=>write({seq:++sequence,type:'response',request_seq:body.seq,command:body.command,success:false,message:String(error)}));}else write({seq:++sequence,type:'response',request_seq:body.seq,command:body.command,success:false,message:'Unsupported reverse request'});}
    }});
    await request('initialize',{clientID:'codeswitchos',clientName:'CodeSwitchOS',adapterID:'pwa-node',linesStartAt1:true,columnsStartAt1:true,pathFormat:'path',supportsStartDebuggingRequest:true,supportsRunInTerminalRequest:false,supportsVariableType:true});
    for(const [file,lines]of breakpoints)await request('setBreakpoints',{source:{path:path.join(root,file)},breakpoints:lines.map(line=>({line}))});
    await request('configurationDone');
    await request(config.request??'launch',config);
    return client;
  }
  return {
    async launch(program,entries=[]){for(const entry of entries)breakpoints.set(entry.path,entry.lines);return (await connect({type:'pwa-node',request:'launch',name:path.basename(program),program:path.join(root,program),cwd:root,runtimeExecutable:process.execPath,console:'internalConsole',stopOnEntry:true,sourceMaps:true,__workspaceFolder:root,pauseForSourceMap:true,resolveSourceMapLocations:null,enableContentValidation:false,outFiles:[path.join(root,'**/*.js'),'!**/node_modules/**']})).id;},
    async command(sessionId,command,args){if(!['threads','stackTrace','scopes','variables','continue','next','stepIn','stepOut','pause','evaluate','disconnect','setBreakpoints'].includes(command))throw Error('Unsupported debugger command');if(command==='setBreakpoints'){const file=args.path;if(typeof file!=='string'||path.isAbsolute(file)||file.split('/').includes('..'))throw Error('Invalid breakpoint path');breakpoints.set(file,args.lines);const results=[];for(const client of clients.values())results.push(await client.request(command,{source:{path:path.join(root,file)},breakpoints:args.lines.map(line=>({line}))}));return results;}const client=clients.get(sessionId);if(!client)throw Error('Debug target is no longer connected');return client.request(command,args);},
    async stop(){await Promise.allSettled([...clients.values()].map(async client=>{try{await Promise.race([client.request('disconnect',{terminateDebuggee:true}),new Promise(resolve=>setTimeout(resolve,1500))]);}catch{}client.socket.destroy();}));adapter.kill();},
  };
};
