#!/usr/bin/env node
// Opt-in browser integration smoke; never opens the installed app or a user profile.
// PLAYWRIGHT_MODULE_PATH=/path/to/playwright PLAYWRIGHT_EXECUTABLE_PATH=/path/to/browser
// PLAYWRIGHT_BROWSER=chromium|webkit node scripts/editor-browser-smoke.cjs
// Requires installed repository dependencies and Python3 for read-only VSIX extraction.
// No provider/account actions. Only the two pinned local archives are served by the
// temporary IPC fixture. Native admission and installed Wry acceptance are separate.
const fs = require('node:fs/promises');
const { createHash } = require('node:crypto');
const path = require('node:path');
const { execFileSync } = require('node:child_process');
const { pathToFileURL } = require('node:url');
const { FixtureDeadline, bounded, writeEvidence, checkpointBeforeCleanup } = require('./editor-browser-deadline.cjs');
const { runOwnedFixture } = require('./editor-browser-owner.cjs');
const playwrightModule = process.env.PLAYWRIGHT_MODULE_PATH || 'playwright';
const errorText = error => error instanceof Error ? error.stack || error.message : String(error);
const root = path.resolve(__dirname, '..');
const desktop = path.join(root, 'apps/desktop');
const engine = process.env.PLAYWRIGHT_BROWSER || 'chromium';
if (!['chromium', 'webkit'].includes(engine)) throw Error('Choose chromium or webkit.');
const extract = String.raw`
from pathlib import Path
from zipfile import ZipFile
import hashlib,json,mimetypes,sys
base=Path(sys.argv[1]);target=Path(sys.argv[2]);target.mkdir(exist_ok=True)
packages=[]
for name,profile,expected in [('prettier-vscode-12.4.0.vsix','prettier-web-12.4.0','fb730ea4306d09cdc0a3aaa9e9baae28058cc97a4fbfce8b056b377a0639a9fe'),('vscode-yaml-1.24.0-298.vsix','yaml-web-1.24.0','0668758312a7fa6beda259ca5a6849d90c5d519df6415edbe246c135e06d7168')]:
 archive=base/name;digest=hashlib.sha256(archive.read_bytes()).hexdigest()
 if digest!=expected:raise ValueError('Pinned archive digest changed: '+name)
 folder=target/digest;folder.mkdir(exist_ok=True)
 with ZipFile(archive) as archive:
  files=[]
  for entry in archive.infolist():
   if entry.is_dir() or not entry.filename.startswith('extension/'):continue
   rel=entry.filename[len('extension/'):]
   if not rel or any(part in ('','..','.') for part in rel.split('/')):raise ValueError('Unsafe archive path')
   data=archive.read(entry);out=folder/rel;out.parent.mkdir(parents=True,exist_ok=True);out.write_bytes(data)
   mime='text/javascript' if rel.endswith(('.js','.cjs','.mjs')) else mimetypes.guess_type(rel)[0] or 'application/octet-stream'
   files.append(dict(path=rel,size=len(data),sha256=hashlib.sha256(data).hexdigest(),mimeType=mime))
 manifest=json.loads((folder/'package.json').read_text());entry=manifest['browser'].removeprefix('./');entry=entry if (folder/entry).exists() else entry+'.js'
 if not(folder/entry).exists():raise ValueError('Missing browser entry')
 packages.append(dict(id=manifest['publisher']+'.'+manifest['name'],version=manifest['version'],hash=digest,manifest=manifest,assets={},profile=profile,activationGeneration='browser-smoke-v1',browserEntry=entry,files=files))
(target/'descriptors.json').write_text(json.dumps(packages))
`;
async function runFixture(artifactDir, notify, onAbort) {
 const packageDir = path.join(artifactDir, 'packages');
 console.log(`Evidence: ${artifactDir}`);
 const report={schema:2,started:new Date().toISOString(),engine,runtime:{node:process.version,platform:process.platform,architecture:process.arch},console:[],pageErrors:[],requests:[],cancelledWorkerRequests:[],workers:[],phases:[],qualification:'Headless browser fixture with actual pinned archives and read-only fixture IPC. This does not qualify installed Tauri/Wry, native asset admission, Keychain, or provider accounts.'};
 const bootstrapStarted=process.hrtime.bigint();
 const bootstrap=(stage)=>{deadline.check();notify({type:'stage',stage});const entry={stage,elapsedMs:Number((process.hrtime.bigint()-bootstrapStarted)/1_000_000n)};(report.bootstrap??=[]).push(entry);console.log('BOOTSTRAP',JSON.stringify(entry));};
 let pendingRequests=new Map();
 let browser,server,captureSource,checkUnchanged,sourceBefore;
 let failureEvidence;
 const failureCheckpoint=()=>failureEvidence??=(async()=>{
  const expected=['initial','bind_json','json_diagnostics','register_packages','prettier_format','yaml_activate','yaml_diagnostics','schema_refresh','stop_restart'];
  const snapshot={schema:2,started:report.started,engine,passed:false,status:'failed',incomplete:true,
   activeStage:deadline.stage,elapsedMs:deadline.elapsed(),acceptanceBudgetMs:180000,
   deadlineExceeded:Boolean(report.deadlineExceeded),reason:String(report.harnessError??'Fixture failure').slice(0,8192),failedChecks:report.failedChecks,
   source:report.source?{...report.source,git:undefined}:undefined,
   reachedPhases:report.phases.map(({phase,ok})=>({phase,...(typeof ok==='boolean'?{ok}:{})})),
   attemptedPhases:[...(report.startedScenarios??[])],
   incompletePhases:(report.startedScenarios??[]).filter(name=>!report.phases.some(value=>value.phase===name)),
   notRun:expected.filter(name=>!(report.startedScenarios??[]).includes(name)),
   bootstrap:(report.bootstrap??[]).slice(-32),pendingRequests:Array.from(pendingRequests.values()).slice(0,64),
   cleanup:'pending',sourceAfter:'unavailable until actually captured',
   omissions:['Phase payloads, console and detailed diagnostics require the final report; this checkpoint is not scenario acceptance']};
  await writeEvidence(path.join(artifactDir,'failure-checkpoint.json'),snapshot);
 })();
 const deadline=new FixtureDeadline({milliseconds:180000,onExpire:async error=>{
  report.deadlineExceeded=true;report.harnessError??=errorText(error);notify({type:'failed'});
  await failureCheckpoint();
 }});
 notify({type:'begin'});
 const removeAbort=onAbort(()=>deadline.expire());
 const step=(stage,operation)=>{deadline.check();notify({type:'stage',stage});return deadline.run(stage,operation);};
 const scenario=name=>{deadline.check();(report.startedScenarios??=[]).push(name);notify({type:'stage',stage:`scenario_${name}`});};
 try {
 const evidence=await step('evidence_import',()=>import(pathToFileURL(path.join(__dirname,'release-evidence.mjs')).href));
 captureSource=evidence.sourceSnapshot;checkUnchanged=evidence.unchanged;
 bootstrap('source_capture_started');
 sourceBefore=await step('source_capture',()=>captureSource(root));bootstrap('source_capture_completed');
 report.source={before:'source-before.json',beforeRecorded:false,sha256:sourceBefore.sha256,identitySha256:sourceBefore.identitySha256,git:sourceBefore.git,unchanged:false};
 await step('source_before_write',()=>writeEvidence(path.join(artifactDir,'source-before.json'),sourceBefore));report.source.beforeRecorded=true;
 deadline.check();const playwright=require(playwrightModule);deadline.check();
 report.runtime.playwright={module:playwrightModule,version:JSON.parse(await step('playwright_metadata',()=>fs.readFile(require.resolve(playwrightModule+'/package.json'),'utf8'))).version};
 report.browserExecutable=process.env.PLAYWRIGHT_EXECUTABLE_PATH||playwright[engine].executablePath();
 report.fixtures=await step('fixture_hashes',()=>Promise.all(['prettier-vscode-12.4.0.vsix','vscode-yaml-1.24.0-298.vsix'].map(async name=>{const relativePath='extension-fixtures/upstream/'+name;const bytes=await fs.readFile(path.join(root,relativePath));return{path:relativePath,bytes:bytes.length,sha256:createHash('sha256').update(bytes).digest('hex')};})));
 bootstrap('fixture_extraction_started');
 execFileSync(process.env.PYTHON_PATH || 'python3', ['-c', extract, path.join(root, 'extension-fixtures/upstream'), packageDir]);
 bootstrap('fixture_extraction_completed');
 const { createServer } = await step('vite_import',()=>import(pathToFileURL(path.join(desktop, 'node_modules/vite/dist/node/index.js')).href));
 server = await deadline.acquire('vite_server',()=>createServer({root:desktop,configFile:path.join(desktop,'vite.config.ts'),cacheDir:path.join(artifactDir,'vite-cache'),server:{host:'127.0.0.1',port:0,strictPort:false,hmr:false}}));
 await step('vite_listen',()=>server.listen());bootstrap('vite_listening');
 const base = `http://127.0.0.1:${server.httpServer.address().port}`;
 // Launch the exact recorded executable; Chromium's implicit headless-shell choice can differ from executablePath().
 browser=await deadline.acquire('browser',()=>playwright[engine].launch({headless:true,executablePath:report.browserExecutable,...(engine==='chromium'?{args:['--disable-gpu']}: {})}));
 report.runtime.browserVersion=browser.version();bootstrap('browser_launched');
 const page=deadline.wrap(await step('browser_page',()=>browser.newPage()),['route','goto','waitForFunction','evaluate','waitForTimeout','screenshot']);
 page.on('request',request=>{const url=new URL(request.url());if(pendingRequests.size>=256){report.pendingRequestOmissions=(report.pendingRequestOmissions??0)+1;return;}pendingRequests.set(request,{path:url.pathname,local:url.origin===base,resourceType:request.resourceType(),startedMs:Number((process.hrtime.bigint()-bootstrapStarted)/1_000_000n)});});
 page.on('requestfinished',request=>pendingRequests.delete(request));
 page.on('requestfailed',request=>pendingRequests.delete(request));
 page.on('console',m=>{const e={type:m.type(),text:m.text(),location:m.location()};report.console.push(e);if(['error','warning'].includes(e.type))console.log('CONSOLE',JSON.stringify(e));});
 page.on('pageerror',e=>{report.pageErrors.push(e.stack);console.log('PAGEERROR',e.stack);});
 page.on('requestfailed',r=>{const e={url:r.url(),error:r.failure(),phase:report.phases.at(-1)?.phase};
  // Stopping an early extension host intentionally cancels its pending module
  // fetches (including Vite's worker env shim) in WebKit. Retain that evidence
  // separately; never exempt HTTP
  // failures, other resources, or unsuccessful scenario/shutdown assertions.
  if(e.error?.errorText==='cancelled'&&(new URL(e.url).pathname.includes('/@codingame/monaco-vscode-api/')||new URL(e.url).pathname.endsWith('/vite/dist/client/env.mjs')))report.cancelledWorkerRequests.push(e);
  else {report.requests.push(e);console.log('REQUESTFAIL',JSON.stringify(e));}
 });
 page.on('response',r=>{if(r.status()>=400){const e={url:r.url(),status:r.status()};report.requests.push(e);console.log('HTTPFAIL',JSON.stringify(e));}});
 page.on('worker',w=>{report.workers.push(w.url());console.log('WORKER',w.url());});
 // Match the native exact-path response handler: the generated bytes and CSP
 // are unchanged. Bypass Vite's development HTML/client/style injection only.
 const boundary=await step('boundary_read',()=>fs.readFile(path.join(desktop,'public/editor-extension-host.html')));
 const boundaryCsp=(await step('boundary_csp_read',()=>fs.readFile(path.join(desktop,'public/editor-extension-host.csp'),'utf8'))).trim();
 report.workerBoundarySha256=createHash('sha256').update(boundary).digest('hex');
 await page.route('**/editor-extension-host.html?*',route=>route.fulfill({status:200,contentType:'text/html',headers:{'Content-Security-Policy':boundaryCsp},body:boundary}));
 const packages=JSON.parse(await step('fixture_descriptors',()=>fs.readFile(path.join(packageDir,'descriptors.json'),'utf8')));report.packages=packages.map(({id,version,hash,browserEntry,files})=>({id,version,hash,browserEntry,files:files.length}));
 await page.route(base+'/__fixture/packages',route=>route.fulfill({status:200,contentType:'application/json',body:JSON.stringify(packages)}));
 await page.route(base+'/__fixture/asset/**',async route=>{try{const requested=decodeURIComponent(new URL(route.request().url()).pathname.slice('/__fixture/asset/'.length));const slash=requested.indexOf('/'), hash=requested.slice(0,slash), path=requested.slice(slash+1);const pkg=packages.find(p=>p.hash===hash), file=pkg?.files.find(f=>f.path===path);if(!file)throw Error('Unknown fixture asset');const body=await fs.readFile(packageDir+'/'+hash+'/'+path);await route.fulfill({status:200,contentType:file.mimeType,body});}catch(e){await route.fulfill({status:404,body:String(e)})}});
 bootstrap('module_preparation_started');
 const source=await step('editor_services_fetch',async()=>{const response=await fetch(base+'/src/features/ide/editor-services.ts',{signal:deadline.signal});return response.text();});
 const editor=await step('monaco_editor_fetch',async()=>{const response=await fetch(base+'/src/features/ide/MonacoEditor.tsx',{signal:deadline.signal});return response.text();});
 const api=source.match(/from "([^\"]*\/\@codingame_monaco-vscode-api\.js[^\"]*)"/)[1];
 const monaco=editor.match(/import \* as monaco from "([^\"]*)"/)[1];
 const models=editor.match(/createModelReference[^\n]*from "([^\"]*)"/)[1];
 // The pinned Vite optimizer may still be writing its first cold bundle after
 // transforms return import URLs. That preparation is part of the existing
 // overall 180-second deadline, not browser navigation. Await the actual
 // optimizer promises; never substitute a warm cache or extend any deadline.
 bootstrap('dependency_optimization_started');
 const optimizer=server.environments.client.depsOptimizer;
 await step('optimizer_scan',()=>optimizer?.scanProcessing);
 const processing=Object.values(optimizer?.metadata.discovered??{}).map(dependency=>dependency.processing);
 report.optimizer={scanCompleted:true,discoveredCount:processing.length,processingPromiseCount:processing.filter(Boolean).length};
 await step('optimizer_processing',()=>Promise.all(processing));
 if(report.deadlineExceeded)throw Error('Editor fixture deadline exceeded during dependency optimization');
 bootstrap('dependency_optimization_completed');
 bootstrap('module_preparation_completed');
 const conf=JSON.parse(await step('csp_read',()=>fs.readFile(path.join(desktop,'src-tauri/tauri.conf.json'),'utf8')));
 report.csp=conf.app.security.csp;
 await page.route(base+'/__smoke',route=>route.fulfill({status:200,contentType:'text/html',headers:{'Content-Security-Policy':report.csp},body:'<!doctype html><html><body><div id="editor" style="height:600px;width:1000px"></div><script type="module" src="/__smoke.mjs"></script></body></html>'}));
 await page.route(base+'/__smoke.mjs',route=>route.fulfill({status:200,contentType:'text/javascript',body:`import * as services from '/src/features/ide/editor-services.ts';import * as api from '${api}';import * as monaco from '${monaco}';import {createModelReference} from '${models}';window.smoke={services,api,monaco,createModelReference};window.smokeReady=true;`}));
 try {
  bootstrap('navigation_started');
  await page.goto(base+'/__smoke',{waitUntil:'domcontentloaded',timeout:60000});
  bootstrap('navigation_completed');
  await page.waitForFunction(()=>window.smokeReady,null,{timeout:60000});bootstrap('module_ready');
  scenario('initial');const initial=await page.evaluate(async()=>{try{await window.smoke.services.initializeEditorServices();return{ok:true}}catch(e){return{ok:false,error:String(e),stack:e.stack}}});report.phases.push({phase:'initial',...initial});console.log('INITIAL',JSON.stringify(initial));
  bootstrap('json_binding_started');
  scenario('bind_json');const bind=await page.evaluate(async()=>{try{
   const {services,api,monaco,createModelReference}=window.smoke;
   const {editorFileProvider}=await import('/src/features/ide/editor-filesystem.ts');window.smoke.fsCalls=[];const original=editorFileProvider.readFile;editorFileProvider.readFile=async function(uri){try{const bytes=await original.call(this,uri);window.smoke.fsCalls.push({uri:uri.toString(),bytes:bytes.length});return bytes;}catch(error){window.smoke.fsCalls.push({uri:uri.toString(),error:String(error)});throw error;}};
   const content='{"value": }';
   const listeners=new Set(); window.smoke.fileListeners=listeners;
   const workspace={scopeKey:'browser-smoke',projectId:'browser-project',projectRevision:1,workingCopy:{id:'smoke'},documents:[{path:'sample.json',content}],onFilesChanged:callback=>{listeners.add(callback);return()=>listeners.delete(callback)},subscribe:()=>()=>{},openFile:async()=>{},api:{listDirectory:async({path})=>({entries:path?[]:[{name:'sample.json',path:'sample.json',kind:'file',size:content.length}]}),readFile:async({path})=>{if(path!=='sample.json')throw Error('File not found: '+path);return{projectId:'browser-project',path,content}}}};
   await services.bindEditorServices(workspace);window.smoke.workspace=workspace;
   const uri=monaco.Uri.parse('codeswitchos://project/browser-smoke/sample.json');
   const reference=await createModelReference(uri);window.smoke.reference=reference;
   const model=reference.object.textEditorModel;monaco.editor.setModelLanguage(model,'json');window.smoke.model=model;
   window.smoke.editor=monaco.editor.create(document.getElementById('editor'),{model,automaticLayout:true});
   const extensions=await api.getService(api.IExtensionService);await Promise.race([extensions.activateByEvent('onLanguage:json'),new Promise((_,reject)=>setTimeout(()=>reject(Error('JSON activation timeout')),20000))]);
   return{ok:true,content:model.getValue(),language:model.getLanguageId(),extensions:extensions.extensions.map(x=>x.identifier.value)};
  }catch(e){return{ok:false,error:String(e),stack:e.stack}}});report.phases.push({phase:'bind_json',...bind});console.log('BIND_JSON',JSON.stringify(bind));
  bootstrap('json_binding_completed');
  if(!bind.ok){
    // Read-only bounded diagnostics after the unchanged activation deadline.
    // These observations never convert a failed phase into a passing result.
    report.jsonActivationDiagnostic={
      workers:await step('worker_diagnostics',()=>Promise.all(page.workers().slice(0,8).map(async worker=>({url:worker.url(),state:await Promise.race([
        worker.evaluate(()=>({name:self.name,workerAvailable:typeof self.Worker,messageHandler:String(self.onmessage).slice(0,1024)})).catch(error=>({error:errorText(error)})),
        new Promise(resolve=>setTimeout(()=>resolve({unavailable:'Worker diagnostic deadline'}),2000)),
      ])})))),
      editor:await Promise.race([page.evaluate(async()=>({
        extensions:(await window.smoke.api.getService(window.smoke.api.IExtensionService)).getExtensionsStatus(),
        output:window.smoke.monaco.editor.getModels().filter(model=>/output|log/.test(model.uri.scheme)).slice(0,4).map(model=>({uri:model.uri.toString(),text:model.getValue().slice(-8192)})),
      })).catch(error=>({error:errorText(error)})),new Promise(resolve=>setTimeout(()=>resolve({unavailable:'Editor diagnostic deadline'}),2000))]),
    };
    console.log('JSON_ACTIVATION_DIAGNOSTIC',JSON.stringify(report.jsonActivationDiagnostic));
  }
  if(bind.ok){scenario('json_diagnostics');await page.waitForFunction(()=>window.smoke.monaco.editor.getModelMarkers({resource:window.smoke.model.uri}).length>0,null,{timeout:30000}).catch(e=>console.log('MARKERWAIT',String(e)));const markers=await page.evaluate(()=>window.smoke.monaco.editor.getModelMarkers({resource:window.smoke.model.uri}).map(x=>({message:x.message,line:x.startLineNumber})));report.phases.push({phase:'json_diagnostics',markers});console.log('DIAGNOSTICS',JSON.stringify(markers));}
  scenario('register_packages');const register=await page.evaluate(async()=>{try{
    const {services}=window.smoke;const packages=await(await fetch('/__fixture/packages')).json();
    window.__TAURI_INTERNALS__={invoke:async(command,{request}={})=>{if(command==='get_extension_runtime')return[];if(command!=='read_extension_asset')throw Error('Unsupported smoke command '+command);const pkg=packages.find(p=>p.id===request.id&&p.hash===request.hash&&p.activationGeneration===request.activationGeneration);if(!pkg?.files.some(f=>f.path===request.path))throw Error('Unknown fixture identity/path');const response=await fetch('/__fixture/asset/'+pkg.hash+'/'+request.path);if(!response.ok)throw Error('Asset unavailable');return response.arrayBuffer()}};
    const runtime=await import('/src/features/extensions/runtime.ts');window.smoke.runtime=runtime;window.smoke.registrations=[];
    await services.withStoppedExtensionHosts('Register actual released smoke packages',async()=>{for(const pkg of packages){window.smoke.registrations.push(await runtime.registerRuntimePackage(pkg,()=>true));}window.smoke.registrations.push(await runtime.registerYamlSchemaAdapter());});
    const extensions=await window.smoke.api.getService(window.smoke.api.IExtensionService);
    await Promise.race([extensions.activateByEvent('onStartupFinished'),new Promise((_,reject)=>setTimeout(()=>reject(Error('Startup activation timeout')),20000))]);
    return{ok:true,status:extensions.getExtensionsStatus()};
  }catch(e){return{ok:false,error:String(e),stack:e.stack}}});report.phases.push({phase:'register_packages',...register});console.log('REGISTER_PACKAGES',JSON.stringify(register));
  scenario('prettier_format');const format=await page.evaluate(async()=>{try{
    const {workspace,monaco,createModelReference,runtime}=window.smoke;
    const doc={path:'sample.ts',content:'const answer={value:1}'};workspace.documents.push(doc);
    workspace.api.listDirectory=async({path})=>({entries:path?[]:workspace.documents.map(file=>({name:file.path,path:file.path,kind:'file',size:file.content.length}))});
    workspace.api.readFile=async({path})=>{const doc=workspace.documents.find(file=>file.path===path);if(!doc)throw Error('File not found: '+path);return{projectId:workspace.projectId,path,content:doc.content}};
    const reference=await createModelReference(monaco.Uri.parse('codeswitchos://project/browser-smoke/sample.ts'));window.smoke.tsReference=reference;const model=reference.object.textEditorModel;monaco.editor.setModelLanguage(model,'typescript');window.smoke.editor.setModel(model);
    await new Promise(resolve=>setTimeout(resolve,1500));
    const before=model.getValue();await Promise.race([runtime.formatExtensionDocument(monaco,model),new Promise((_,reject)=>setTimeout(()=>reject(Error('Formatting timeout')),20000))]);
    return{ok:true,before,after:model.getValue(),changed:before!==model.getValue()};
  }catch(e){return{ok:false,error:String(e),stack:e.stack}}});report.phases.push({phase:'prettier_format',...format});console.log('PRETTIER_FORMAT',JSON.stringify(format));
  scenario('yaml_activate');const yaml=await page.evaluate(async()=>{try{
    const {workspace,monaco,createModelReference,services,api}=window.smoke;
    workspace.documents.push({path:'sample.yaml',content:'count: wrong\n'},{path:'schema.json',content:JSON.stringify({type:'object',properties:{count:{$ref:'./number.json'}},required:['count']})},{path:'number.json',content:JSON.stringify({type:'integer'})});
    await services.configureEditorExtensions(workspace,workspace.scopeKey,{formatter:'esbenp.prettier-vscode',semi:true,singleQuote:false,tabWidth:2,printWidth:80,schemas:[{path:'schema.json',pattern:'sample.yaml'}]});
    
    const reference=await createModelReference(monaco.Uri.parse('codeswitchos://project/browser-smoke/sample.yaml'));window.smoke.yamlReference=reference;const model=reference.object.textEditorModel;window.smoke.yamlModel=model;monaco.editor.setModelLanguage(model,'yaml');window.smoke.editor.setModel(model);
    const extensions=await api.getService(api.IExtensionService);await Promise.race([extensions.activateByEvent('onLanguage:yaml'),new Promise((_,reject)=>setTimeout(()=>reject(Error('YAML activation timeout')),20000))]);
    return{ok:true,status:extensions.getExtensionsStatus()};
  }catch(e){return{ok:false,error:String(e),stack:e.stack}}});report.phases.push({phase:'yaml_activate',...yaml});console.log('YAML_ACTIVATE',JSON.stringify(yaml));
  if(yaml.ok){scenario('yaml_diagnostics');await page.waitForFunction(()=>window.smoke.monaco.editor.getModelMarkers({resource:window.smoke.yamlModel.uri}).some(m=>m.message.includes('integer')),null,{timeout:30000}).catch(e=>console.log('YAML_MARKERWAIT',String(e)));const markers=await page.evaluate(()=>window.smoke.monaco.editor.getModelMarkers({resource:window.smoke.yamlModel.uri}).map(m=>({message:m.message,source:m.source,line:m.startLineNumber})));report.phases.push({phase:'yaml_diagnostics',markers});console.log('YAML_DIAGNOSTICS',JSON.stringify(markers));}
  scenario('schema_refresh');const schemaRefresh=await page.evaluate(async()=>{const {workspace,fileListeners}=window.smoke;workspace.documents.find(doc=>doc.path==='number.json').content=JSON.stringify({type:'string'});for(const listener of fileListeners)listener({scopeKey:workspace.scopeKey,rescan:false,paths:['number.json']});return{changed:true};});
  await page.waitForFunction(()=>window.smoke.monaco.editor.getModelMarkers({resource:window.smoke.yamlModel.uri}).length===0,null,{timeout:15000}).then(()=>schemaRefresh.cleared=true).catch(e=>schemaRefresh.error=String(e));report.phases.push({phase:'schema_refresh',...schemaRefresh});console.log('SCHEMA_REFRESH',JSON.stringify(schemaRefresh));
  report.fsCalls=await page.evaluate(()=>window.smoke.fsCalls);console.log('FS_CALLS',JSON.stringify(report.fsCalls));
  scenario('stop_restart');const stop=await page.evaluate(async()=>{try{await window.smoke.services.withStoppedExtensionHosts('CSP smoke stop',async()=>{});return{ok:true}}catch(e){return{ok:false,error:String(e),stack:e.stack}}});report.phases.push({phase:'stop_restart',...stop});console.log('STOP_RESTART',JSON.stringify(stop));
  await page.waitForTimeout(2000);await page.screenshot({path:path.join(artifactDir,'editor.png'),caret:'initial'});
 }catch(e){report.harnessError=errorText(e);console.log('HARNESSERROR',report.harnessError)}
 } catch(error) { report.harnessError=errorText(error);console.log('HARNESSERROR',report.harnessError); }
 finally {
  report.pendingRequests=Array.from(pendingRequests.values()).slice(0,64);
  try { deadline.finish(); } catch(error) { report.harnessError??=errorText(error);report.deadlineExceeded=true; }
  const failedBeforeCleanup=Boolean(report.harnessError||report.deadlineExceeded);
  if(failedBeforeCleanup)notify({type:'failed'});
  await checkpointBeforeCleanup(report,failureCheckpoint);
  notify({type:'finalizing'});
  report.cleanup=await deadline.cleanup(5000);
  report.cleanup.pendingOperations=deadline.pending.size;
  for(const resource of report.cleanup.resources){
   if(resource.status!=='closed'&&resource.status!=='acquisition-failed'){
    if(resource.name==='browser')report.browserCleanupError=resource.error??`Cleanup ${resource.status}`;
    else report.serverCleanupError=resource.error??`Cleanup ${resource.status}`;
   }
  }
  if(report.cleanup.pendingOperations)report.harnessError??='Original fixture operations remain pending';
  if(sourceBefore&&!failedBeforeCleanup&&!report.browserCleanupError&&!report.serverCleanupError&&!report.harnessError){
   const captured=await bounded(async()=>{const sourceAfter=await captureSource(root);await writeEvidence(path.join(artifactDir,'source-after.json'),sourceAfter);return sourceAfter;},110000);
   if(captured.status==='settled'){try{const sourceAfter=captured.value;report.source.after='source-after.json';report.source.afterSha256=sourceAfter.sha256;report.source.afterIdentitySha256=sourceAfter.identitySha256;checkUnchanged(sourceBefore,sourceAfter);report.source.unchanged=true;}catch(error){report.sourceError=errorText(error);}}
   else report.sourceError=`Final source capture ${captured.status}: ${captured.error??'unavailable'}`;
  }else report.sourceAfterOmission='Failed or unsettled attempt; outer qualification must verify source separately';
  removeAbort();
  report.finished=new Date().toISOString();
  const phase=name=>report.phases.find(item=>item.phase===name);
  report.passed=Boolean(report.source?.unchanged===true&&!report.sourceError&&!report.harnessError&&!report.deadlineExceeded&&!report.browserCleanupError&&!report.serverCleanupError&&!report.pageErrors.length&&!report.requests.length&&
    ['initial','bind_json','register_packages','yaml_activate','stop_restart'].every(name=>phase(name)?.ok===true)&&
    phase('json_diagnostics')?.markers?.some(item=>item.message==='Value expected')&&
    phase('prettier_format')?.after==='const answer = { value: 1 };\n'&&
    phase('yaml_diagnostics')?.markers?.some(item=>item.message.includes('integer'))&&phase('schema_refresh')?.cleared===true);
  report.status=report.passed?'passed':'failed';
  report.phaseErrors=report.phases.filter(item=>item.error).map(({phase,error,stack})=>({phase,error,...(stack?{stack}:{})}));
  report.incomplete=Boolean(report.cleanup.pendingOperations||report.cleanup.resources.some(resource=>!['closed','acquisition-failed'].includes(resource.status))||report.sourceError||report.sourceAfterOmission);
  const saved=await bounded(()=>writeEvidence(path.join(artifactDir,'report.json'),report),2000);
  if(saved.status!=='settled'){report.passed=false;report.incomplete=true;console.error('Final fixture evidence unavailable',saved.status);}
  notify({type:'finished',passed:report.passed,cleanupComplete:!report.incomplete});
  console.log(`${report.passed?'PASS':'FAIL'} ${engine}: ${path.join(artifactDir,'report.json')}`);
  if(!report.passed)process.exitCode=1;
 }
}
if(require.main===module)runOwnedFixture(__filename,engine,runFixture).catch(error=>{console.error(errorText(error));process.exitCode=70;});
