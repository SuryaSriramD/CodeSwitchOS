#!/usr/bin/env node
// Isolated visual fixtures of the assembled application. No installed-app, provider,
// native filesystem, credential or repository operations are performed.
// PLAYWRIGHT_MODULE_PATH=/path/to/playwright node scripts/codex-ui-smoke.cjs
const fs = require('node:fs/promises');
const assert = require('node:assert/strict');
const path = require('node:path');
const os = require('node:os');
const { pathToFileURL } = require('node:url');
const playwright = require(process.env.PLAYWRIGHT_MODULE_PATH || 'playwright');
const root = '/Volumes/HD-B1/HD-Projects/CodeSwitchOS', desktop = path.join(root, 'apps/desktop');
const source = String.raw`
import React from 'react';
import {createRoot} from 'react-dom/client';
import {App} from '/src/App';
import {createDemoApi} from '/src/demo';
import {createDirectChatApi} from '/src/direct-chat-api';
import wire from '/src/__fixtures__/source-control-desktop-wire.json';
import '/src/styles.css';
import '/src/conversation-shell.css';
import '/src/workspace-ui.css';
import '/src/codex-shell.css';
import '/src/appearance.css';
const scenario=new URLSearchParams(location.search).get('scenario')||'empty';
const authScenario=scenario.startsWith('claude-login-');
const fixtureProvider=scenario==='model-claude'||authScenario?'claude':'codex';
let fixtureSignedIn=!authScenario;
let fixtureLogin={id:null,phase:'idle',message:'Sign in with your Claude subscription.',canOpenBrowser:false,canSubmitCode:false};
window.__fixtureAuthCalls=[];
window.__fixtureSetAuthPhase=phase=>{fixtureLogin={...fixtureLogin,phase,message:phase==='completed'?'You are signed in to Claude.':phase==='failed'?'Could not connect to Claude. Check your connection and try again.':'Finish signing in using your browser.',canOpenBrowser:phase==='waiting',canSubmitCode:phase==='waiting'};if(phase==='completed')fixtureSignedIn=true;};
const project={id:wire.status.projectId,name:'CodeSwitchOS',rootPath:'/Projects/CodeSwitchOS',createdAt:'2026-09-27T00:00:00Z'};
const second={...project,id:'20000000-0000-4000-8000-000000000002',name:'Website',rootPath:'/Projects/Website'};
const binding={projectId:project.id,workingCopyId:'original',rootGeneration:'fixture-root'};
const api=createDemoApi();Object.defineProperty(api,'transport',{value:'native'});
let snapshot={...await api.getSnapshot(),project:scenario==='empty'?null:project,revision:wire.status.projectRevision,storage:'encrypted',team:null};
api.getSnapshot=async()=>snapshot;
api.providerReadiness=async()=>[];
let catalogRevision=1;
api.getProjectCatalog=async()=>({revision:catalogRevision,projectRevision:snapshot.revision,selectedProjectId:snapshot.project?.id??null,projects:scenario==='empty'?[]:[project,second],limit:64,executionAvailable:false});
api.openLocalProject=async request=>{const next=request.operation.projectId===second.id?second:project;snapshot={...snapshot,project:next,revision:snapshot.revision+1};catalogRevision++;return {commandId:request.commandId,projectId:next.id,projectRevision:snapshot.revision,catalogRevision,duplicate:false,executionAvailable:false}};
api.getSourceControlStatus=async()=>({...wire.status,rootPath:project.rootPath,branch:'main',workingCopies:wire.status.workingCopies.map(copy=>({...copy,path:project.rootPath})),entries:[{path:'src/calculator.ts',oldPath:null,indexStatus:' ',worktreeStatus:'M',conflicted:false}]});
api.getSourceControlDiff=async()=>({...wire.diff,path:'src/calculator.ts',before:'export const add = (a, b) => a + b;\n',after:'export const add = (a, b) => a + b;\nexport const subtract = (a, b) => a - b;\n',patch:'diff --git a/src/calculator.ts b/src/calculator.ts\n--- a/src/calculator.ts\n+++ b/src/calculator.ts\n@@ -1 +1,2 @@\n export const add = (a, b) => a + b;\n+export const subtract = (a, b) => a - b;\n'});
const skillReference={namespace:'local',name:'project-conventions',version:'1.0.0',bundleHash:'a'.repeat(64)};
const skillSummary={reference:skillReference,sidecar:{namespace:skillReference.namespace,name:skillReference.name,version:skillReference.version,origin:'Local project instructions',license:'MIT',entrypoints:['SKILL.md'],dependencies:[],declaredPermissions:[],nativeOnly:null,overlayBase:null},fileCount:1,rawBytes:420,importSource:{commandId:'skill-registry:'+project.id+':20000000-0000-4000-8000-000000000003',eventId:'20000000-0000-4000-8000-000000000004',eventSequence:11,revision:1},quarantine:true,effectiveEnabled:false,executionAvailable:false};
api.getSkills=async request=>{window.__fixtureCalls.push('get_skills_fixture');return {projectId:request.scope.expectedProjectId,registryRevision:1,total:1,items:[skillSummary],approvals:[],nextAfter:null,effectiveEnabled:false,executionAvailable:false}};
for(const name of ['importSkillBundle','changeSkillScope','saveSkillBundle','chooseSkillDirectory','previewSkillDirectory'])api[name]=async()=>{window.__fixtureSkillWrites.push(name);throw Error('This visual fixture does not perform skill writes or choose real files.')};
const conversation={id:'fixture-chat',projectId:project.id,title:'Add a subtract function',provider:fixtureProvider,updatedAt:1,workingCopy:binding,workingCopyRoot:project.rootPath,settings:(authScenario||['model-picker','model-unavailable'].includes(scenario))?{model:null,effort:null}:{model:fixtureProvider==='claude'?'fixture-sonnet':'fixture-codex',effort:'medium'},turns:[{id:'fixture-turn',commandId:'fixture-command',prompt:'Add a subtract function and test it.',phase:scenario==='running'||scenario==='permission'?'running':scenario==='error'?'failed':'completed',events:[{sequence:1,kind:'message',text:scenario==='running'?'I’m checking the calculator and its tests.':'Added \u0060subtract(a, b)\u0060 and a matching test.\n\n- Preserved the existing add function.\n- Both checks pass.\n\n\u0060\u0060\u0060typescript\nexport const subtract = (a: number, b: number) => a - b;\n\u0060\u0060\u0060\n\nReview [src/calculator.ts](src/calculator.ts) before committing.'}],usage:{inputTokens:2341,outputTokens:416,cachedInputTokens:1800},error:scenario==='error'?'The provider connection was interrupted. Your draft is preserved.':null,requests:scenario==='permission'?[{id:'fixture-permission',kind:'command',text:'Run npm test in this project?',questions:[],state:'awaiting',response:null,commandId:null}]:[]}]};
const summary={id:conversation.id,title:conversation.title,updatedAt:1,provider:fixtureProvider};
const secondConversation={...conversation,id:'website-chat',projectId:second.id,title:'Polish the landing page',provider:'codex',workingCopy:{...binding,projectId:second.id},workingCopyRoot:second.rootPath,turns:[]};
const status=request=>({runtimeAvailable:true,signedIn:request.projectId===second.id||fixtureSignedIn,runtimeVersion:'isolated-fixture',error:request.projectId!==second.id&&!fixtureSignedIn?'Sign in to Claude Code to start coding.':null,provider:request.projectId===second.id?'codex':fixtureProvider,capabilities:{fileEditing:true,commands:true,inlineRequests:true,nativeResume:true,detail:null},conversations:request.projectId===second.id?[{...summary,id:secondConversation.id,title:secondConversation.title}]:[summary],conversation:request.conversationId?(request.projectId===second.id?secondConversation:conversation):null});
window.__fixtureStatusCalls=0;
// These catalogues are synthetic visual fixtures, not provider availability claims.
const fixtureModels={codex:[
 {id:'fixture-codex',label:'GPT-6 Astra',description:'A capable model for ambitious coding tasks.',efforts:['low','medium','high','xhigh','max','ultra'],defaultEffort:'low',isDefault:true},
 {id:'fixture-sol',label:'GPT-5.6 Sol',description:'For complex code and detailed reasoning.',efforts:['low','medium','high','xhigh','max','ultra'],defaultEffort:'medium',isDefault:false},
 {id:'fixture-terra',label:'GPT-5.6 Terra',description:'Balanced speed and coding capability.',efforts:['low','medium','high','xhigh','max'],defaultEffort:'medium',isDefault:false},
 {id:'fixture-luna',label:'GPT-5.6 Luna',description:'Fast answers for smaller tasks.',efforts:['low','medium','high'],defaultEffort:'medium',isDefault:false},
 {id:'fixture-legacy',label:'GPT-5.5',description:'A previous coding model.',efforts:['low','medium','high','xhigh'],defaultEffort:'xhigh',isDefault:false}
],claude:[
 {id:'fixture-sonnet',label:'Claude Sonnet',description:'Balanced coding and reasoning.',efforts:['low','medium','high'],defaultEffort:'medium',isDefault:true},
 {id:'fixture-opus',label:'Claude Opus',description:'Detailed reasoning for demanding tasks.',efforts:['low','medium','high','max'],defaultEffort:'high',isDefault:false}
]};
const sendFixture=async request=>{window.__fixtureSends.push(structuredClone(request));conversation.settings={...request.settings};conversation.turns.push({id:'fixture-submitted-turn-'+window.__fixtureSends.length,commandId:request.commandId,prompt:request.prompt,phase:'completed',requestedSettings:{...request.settings},effectiveModel:request.settings.model,effectiveEffort:request.settings.effort,events:[{sequence:1,kind:'message',text:'Isolated fixture accepted the exact model and effort selection.'}],requests:[],usage:null,error:null});return status({...request,conversationId:conversation.id})};
const chatApi={claudeLogin:createDirectChatApi(true).claudeLogin,status:async request=>{window.__fixtureStatusCalls++;return status(request)},send:sendFixture,stop:async request=>{conversation.turns[0].phase='stopped';return status(request)},reply:async request=>{conversation.turns[0].requests=[];return status(request)},skills:async()=>[],catalogue:async request=>({conversations:[{...summary,projectId:project.id,phase:conversation.turns[0].phase,needsAttention:scenario==='permission'||scenario==='error'},{id:'website-chat',projectId:second.id,title:'Polish the landing page',updatedAt:0,provider:'codex',phase:'completed',needsAttention:false}].filter(row=>(!request.projectIds||request.projectIds.includes(row.projectId))&&(!request.conversationId||row.id===request.conversationId)&&(!request.query||row.title.toLowerCase().includes(request.query.toLowerCase()))).slice(0,request.limit??100),nextCursor:null}),models:async request=>{window.__fixtureModelCalls.push(request);if(scenario==='model-unavailable')throw Error('Isolated model discovery failure');return {provider:request.provider,runtimeVersion:'isolated-fixture',models:fixtureModels[request.provider],unavailableReason:null}}};
let callback=0;const callbacks=new Map();
const content='export const add = (a: number, b: number) => a + b;\n\nexport const subtract = (a: number, b: number) => a - b;\n';
window.__fixtureCalls=[];window.__fixtureSends=[];window.__fixtureSkillWrites=[];window.__fixtureModelCalls=[];
window.__TAURI_INTERNALS__={metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}},transformCallback(fn){const id=++callback;callbacks.set(id,fn);return id},unregisterCallback(id){callbacks.delete(id)},invoke:async(command,{request}={})=>{
 window.__fixtureCalls.push(command);
 if(command==='plugin:event|listen')return ++callback;
 if(command.startsWith('plugin:event|')||command.startsWith('plugin:window|'))return null;
 if(command==='start_claude_login'){window.__fixtureAuthCalls.push({operation:'start',commandId:request.commandId});fixtureLogin={id:'fixture-login-'+window.__fixtureAuthCalls.filter(call=>call.operation==='start').length,phase:'waiting',message:'Finish signing in using your browser.',canOpenBrowser:true,canSubmitCode:true};if(scenario==='claude-login-failed')window.__fixtureSetAuthPhase('failed');return structuredClone(fixtureLogin);}
 if(command==='get_claude_login_status'){window.__fixtureAuthCalls.push({operation:'status'});return structuredClone(fixtureLogin);}
 if(command==='cancel_claude_login'){window.__fixtureAuthCalls.push({operation:'cancel',id:request.id});if(request.id!==fixtureLogin.id)throw Error('This sign-in has expired.');fixtureLogin={...fixtureLogin,phase:'cancelled',message:'Sign-in cancelled.',canOpenBrowser:false,canSubmitCode:false};return structuredClone(fixtureLogin);}
 if(command==='open_claude_login_browser'){window.__fixtureAuthCalls.push({operation:'openBrowser',id:request.id});if(request.id!==fixtureLogin.id)throw Error('This sign-in has expired.');return null;}
 if(command==='submit_claude_login_code'){window.__fixtureAuthCalls.push({operation:'submitCode',id:request.id,hasFullCode:request.code==='fixture-code#fixture-state'});if(request.id!==fixtureLogin.id)throw Error('This sign-in has expired.');window.__fixtureSetAuthPhase('completed');return structuredClone(fixtureLogin);}
 if(command==='get_extension_runtime')return [];
 if(command==='editor_recovery_open'||command==='editor_recovery_checkpoint')return {epoch:1,sequence:request?.sequence??0,documents:[]};
 if(command==='ide_resolve_working_copy')return {binding:{...binding,projectId:request.projectId},rootPath:request.projectId===second.id?second.rootPath:project.rootPath};
 if(command==='ide_list_directory')return {projectId:project.id,path:request.path,entries:request.path==='src'?[{name:'calculator.ts',path:'src/calculator.ts',kind:'file',size:content.length}]:[{name:'src',path:'src',kind:'directory',size:0}],truncated:false};
 if(command==='ide_read_file')return {projectId:project.id,path:request.path,content,version:'fixture-file-v1'};
 if(command==='ide_watch_start'||command==='ide_watch_read')return {watchId:'fixture-watch',binding,sequence:0,changes:[],rescan:false,error:null};
 if(command==='ide_watch_stop')return null;
 if(command==='ide_service_start')return {sessionId:'fixture-language',binding,mode:request.mode,phase:'ready',error:null};
 if(command==='ide_service_stop')return {sessionId:'fixture-language',binding,mode:'language',phase:'exited',error:null};
 if(command==='ide_service_request')return request.payload.method==='events'?{events:[],sequence:0,reset:false}:[];
 if(command==='ide_worktrees')return {projectId:project.id,workingCopies:wire.status.workingCopies};
 if(command==='get_project_parallel_activity')return {projectId:project.id,entries:[],runs:[],checkpoints:[],deliveries:[]};
 throw Error('Unsupported isolated UI fixture command: '+command);
}};
const fixtureAppearance=localStorage.getItem('codeswitch.appearance.v1');
localStorage.clear();
if(fixtureAppearance)localStorage.setItem('codeswitch.appearance.v1',fixtureAppearance);
localStorage.setItem('codeswitchos.workbench.layout.v2',JSON.stringify({selected:scenario==='git'?'source-control':null,sidebarOpen:innerWidth>1099,sidebarWidth:280,reviewWidth:420,editorLayout:scenario==='split'?'split':scenario==='code'?'code':'chat',codePercent:55}));
if(!['empty','new-project'].includes(scenario))localStorage.setItem('codeswitchos.direct-conversation-selection.v1',JSON.stringify({[project.id]:conversation.id}));
createRoot(document.getElementById('root')).render(<App api={api} directChatApi={chatApi}/>);
window.__fixtureReady=true;
`;

async function waitForChat(page) {
 await page.waitForSelector('.codex-workspace-header',{timeout:60000});
 await page.waitForSelector('.dc-composer',{timeout:30000});
 await page.waitForFunction(()=>document.querySelector('.shell-conversation-heading strong')?.textContent==='Add a subtract function');
}

async function openCodeFile(page) {
 const explorer=page.getByRole('button',{name:'Explorer',exact:true});
 if(await explorer.getAttribute('aria-pressed')!=='true')await explorer.click();
 await page.getByRole('treeitem',{name:'src',exact:true}).click();
 await page.getByRole('treeitem',{name:'calculator.ts',exact:true}).click();
 await page.waitForSelector('.monaco-editor',{timeout:60000});
}

async function shellGeometry(page) {
 return page.evaluate(()=>{
  const rect=selector=>document.querySelector(selector)?.getBoundingClientRect().toJSON();
  const visible=element=>!!element.getClientRects().length;
  return {
   shellPaddingRight:parseFloat(getComputedStyle(document.querySelector('.codex-shell')).paddingRight),width:innerWidth,height:innerHeight,documentWidth:document.documentElement.scrollWidth,documentHeight:document.documentElement.scrollHeight,
   headerTitle:document.querySelector('.shell-conversation-heading strong')?.textContent,
   headers:document.querySelectorAll('.codex-workspace-header').length,legacyRails:document.querySelectorAll('.activity-bar').length,
   appRails:document.querySelectorAll('.app-navigation-rail').length,rail:rect('.app-navigation-rail'),header:rect('.codex-workspace-header'),
   workspace:rect('.workspace-shell'),sidebar:rect('.codex-project-sidebar'),sidebarRadius:getComputedStyle(document.querySelector('.codex-project-sidebar')).borderTopLeftRadius,
   composer:rect('.dc-composer')??rect('.empty-chat-composer'),
   toolbarControls:[...document.querySelectorAll('.codex-workspace-header button')].map(button=>({name:button.getAttribute('aria-label')||button.textContent.trim(),visible:visible(button),width:button.getBoundingClientRect().width,height:button.getBoundingClientRect().height})),
   railControls:[...document.querySelectorAll('.app-navigation-rail button:not([role="menuitem"])')].map(button=>({name:button.getAttribute('aria-label')||button.textContent.trim(),title:button.title,visible:visible(button),width:button.getBoundingClientRect().width,height:button.getBoundingClientRect().height})),
  };
 });
}

function assertShellGeometry(geometry,viewport,scenario) {
 assert.equal(geometry.documentWidth,viewport.width,'No horizontal application overflow: '+scenario);
 assert.equal(geometry.documentHeight,viewport.height,'No vertical application overflow: '+scenario);
 assert.equal(geometry.headers,1,'Exactly one workspace toolbar');
 assert.equal(geometry.legacyRails,0,'The legacy VS Code Activity Bar stays removed');
 assert.equal(geometry.appRails,1,'Exactly one Codex-style application rail');
 assert.ok(Math.abs(geometry.rail.width-46)<1,'Application rail is 46px wide');
 assert.ok(Math.abs(geometry.header.height-44)<1,'Workspace toolbar is 44px high');
 if(viewport.width<1100)assert.ok(Math.abs(geometry.workspace.width-(viewport.width-46-geometry.shellPaddingRight))<1,'Narrow drawers overlay the full-width conversation instead of reserving a grid column');
 for(const name of ['Code','Changes','Agents','Context'])assert.ok(geometry.toolbarControls.some(button=>button.name===name&&button.visible),'Workspace tool stays reachable: '+name);
 for(const button of geometry.railControls){assert.ok(button.name,'Rail controls have accessible names');assert.ok(button.title,'Rail controls have tooltips');assert.ok(button.width>=28&&button.height>=28,'Rail control has usable target: '+button.name);}
 if(geometry.sidebar.width>0)assert.ok(parseFloat(geometry.sidebarRadius)>=10,'Sidebar has rounded chrome');
}

async function prepareClaudeLoginScenario(page,scenario) {
 const signIn=page.getByRole('region',{name:'Claude sign-in',exact:true});
 await signIn.getByRole('button',{name:'Sign in with Claude',exact:true}).waitFor();
 await page.getByRole('textbox',{name:'Message Claude Code',exact:true}).fill('Keep this draft while I connect Claude.');
 if(scenario==='claude-login-signed-out')return;
 await signIn.getByRole('button',{name:'Sign in with Claude',exact:true}).click();
 if(scenario==='claude-login-failed'){
  await signIn.getByRole('button',{name:'Try sign-in again',exact:true}).waitFor();
 }else if(scenario==='claude-login-completed'){
  await page.evaluate(()=>window.__fixtureSetAuthPhase('completed'));
  await signIn.waitFor({state:'hidden',timeout:10000});
  await page.waitForFunction(()=>window.__fixtureModelCalls.some(call=>call.provider==='claude'));
 }else{
  await signIn.getByRole('button',{name:'Open browser',exact:true}).waitFor();
 }
}

async function verifyClaudeLoginInteractions(browser,base,report,artifacts,viewport) {
 const page=await browser.newPage({viewport});
 const item={viewport,checks:[]};report.claudeLoginInteractions.push(item);
 page.on('pageerror',error=>report.pageErrors.push({scenario:'claude-login-interactions',message:String(error)}));
 try{
  await page.goto(base+'/__codex-ui.html?scenario=claude-login-signed-out',{waitUntil:'domcontentloaded',timeout:90000});await waitForChat(page);
  const signIn=page.getByRole('region',{name:'Claude sign-in',exact:true});
  const draft=page.getByRole('textbox',{name:'Message Claude Code',exact:true});
  await signIn.getByRole('button',{name:'Sign in with Claude',exact:true}).waitFor();
  await draft.fill('Preserve my Claude draft during sign-in.');
  assert.equal(await page.getByRole('button',{name:'Send message',exact:true}).isDisabled(),true);
  assert.equal(await page.evaluate(()=>window.__fixtureAuthCalls.filter(call=>call.operation==='start').length),0,'Viewing signed-out status never starts authentication');
  await page.locator('summary[aria-label="Conversation options"]').click();
  await page.getByRole('button',{name:'Refresh conversation',exact:true}).click();
  await draft.click();
  assert.equal(await page.evaluate(()=>window.__fixtureAuthCalls.filter(call=>call.operation==='start').length),0,'Refresh checks status without launching login');
  item.checks.push('signed-out and Refresh do not launch login; draft remains editable and send stays disabled');
  await signIn.getByRole('button',{name:'Sign in with Claude',exact:true}).click();
  await signIn.getByRole('button',{name:'Open browser',exact:true}).waitFor();
  assert.equal(await page.evaluate(()=>window.__fixtureAuthCalls.filter(call=>call.operation==='start').length),1,'One click creates one sign-in request');
  await signIn.getByRole('button',{name:'Open browser',exact:true}).click();
  await page.waitForFunction(()=>window.__fixtureAuthCalls.some(call=>call.operation==='openBrowser'));
  const firstId=await page.evaluate(()=>window.__fixtureAuthCalls.find(call=>call.operation==='openBrowser').id);
  assert.ok(firstId,'Browser retry is bound to the retained native login id');
  assert.equal(await page.locator('a[href*="oauth"]').count(),0,'Authorization URLs stay native and are not placed in page links');
  item.checks.push('explicit sign-in and browser retry reuse the native login without exposing authorization URLs');
  await signIn.getByText('Use a sign-in code',{exact:true}).click();
  const code=signIn.getByLabel('Sign-in code',{exact:true});
  assert.equal(await code.getAttribute('type'),'password','Fallback code is a transient masked field');
  await code.fill('fixture-code#fixture-state');
  await signIn.getByRole('button',{name:'Submit sign-in code',exact:true}).click();
  await signIn.waitFor({state:'hidden',timeout:10000});
  await page.waitForFunction(()=>window.__fixtureModelCalls.some(call=>call.provider==='claude'));
  assert.equal(await draft.inputValue(),'Preserve my Claude draft during sign-in.');
  await page.waitForFunction(()=>!document.querySelector('button[aria-label="Send message"]').disabled);
  assert.equal(await page.evaluate(()=>window.__fixtureSends.length),0,'Completing sign-in does not submit the draft');
  assert.equal(await page.evaluate(()=>window.__fixtureAuthCalls.find(call=>call.operation==='submitCode').hasFullCode),true);
  item.checks.push('manual code completion refreshes provider/models, preserves draft, enables send, and never sends automatically');
  item.connectedScreenshot=path.join(artifacts,'claude-login-connected-'+viewport.width+'.png');await page.screenshot({path:item.connectedScreenshot});
  await page.goto(base+'/__codex-ui.html?scenario=claude-login-signed-out',{waitUntil:'domcontentloaded',timeout:90000});await waitForChat(page);
  await draft.fill('Keep this draft after cancelling.');
  await signIn.getByRole('button',{name:'Sign in with Claude',exact:true}).click();
  await signIn.getByRole('button',{name:'Cancel sign-in',exact:true}).click();
  await signIn.getByRole('button',{name:'Try sign-in again',exact:true}).waitFor();
  assert.equal(await draft.inputValue(),'Keep this draft after cancelling.');
  assert.equal(await page.evaluate(()=>window.__fixtureAuthCalls.filter(call=>call.operation==='cancel').length),1);
  await signIn.getByRole('button',{name:'Try sign-in again',exact:true}).click();
  await signIn.getByRole('button',{name:'Open browser',exact:true}).waitFor();
  const starts=await page.evaluate(()=>window.__fixtureAuthCalls.filter(call=>call.operation==='start'));
  assert.equal(starts.length,2);assert.notEqual(starts[0].commandId,starts[1].commandId,'Explicit retry gets a new request identity after a confirmed cancellation');
  item.checks.push('cancellation preserves draft and permits a new explicit sign-in after the previous process settles');
  await page.evaluate(()=>window.__fixtureSetAuthPhase('failed'));
  await signIn.getByRole('button',{name:'Try sign-in again',exact:true}).waitFor({timeout:10000});
  assert.match(await signIn.innerText(),/Check your connection/);
  assert.equal(await draft.inputValue(),'Keep this draft after cancelling.');
  assert.equal(await page.evaluate(()=>window.__fixtureAuthCalls.filter(call=>call.operation==='start').length),2,'Failure does not automatically restart authentication');
  item.checks.push('polled failure is actionable, preserves the draft and never replays login');
  item.geometry=await shellGeometry(page);assertShellGeometry(item.geometry,viewport,'claude-login-interactions');
  item.calls=await page.evaluate(()=>window.__fixtureAuthCalls);item.passed=true;
 }catch(error){item.error=String(error);item.screenshot=path.join(artifacts,'claude-login-failure-'+viewport.width+'.png');await page.screenshot({path:item.screenshot});throw error;}finally{await page.close();}
}

async function prepareSkillsScenario(page,scenario) {
 await page.getByRole('button',{name:'Application menu',exact:true}).click();
 await page.getByRole('menuitem',{name:'Skills',exact:true}).click();
 await page.getByRole('region',{name:'Skills Hub registry'}).waitFor();
 if(scenario==='skills-learning'){
  await page.getByRole('button',{name:'New learning proposal',exact:true}).click();
  await page.getByRole('textbox',{name:'Title',exact:true}).fill('Preserve the project conventions');
  await page.getByRole('textbox',{name:'Rationale',exact:true}).fill('Retain reviewed naming and test conventions for a future coding turn.');
  await page.getByRole('textbox',{name:'Proposed memory',exact:true}).fill('Run the focused test suite before suggesting a commit.');
  await page.locator('.learning-proposals').scrollIntoViewIfNeeded();
 }else if(scenario==='skills-saved'){
  await page.getByRole('button',{name:'Refresh saved skills',exact:true}).click();
  await page.getByRole('button',{name:'local/project-conventions 1.0.0',exact:true}).click();
  await page.getByRole('region',{name:'Selected skill version',exact:true}).scrollIntoViewIfNeeded();
 }
}

async function verifySkillsStyles(page) {
 const result=await page.evaluate(()=>{
  const visible=element=>!!element.getClientRects().length;
  const rgb=value=>{const values=value.match(/[\d.]+/g)?.map(Number);return values?.length>=3?[values[0],values[1],values[2],values[3]??1]:[255,255,255,1];};
  const luminance=color=>color.slice(0,3).reduce((sum,value,index)=>{const channel=value/255;return sum+[.2126,.7152,.0722][index]*(channel<=.04045?channel/12.92:((channel+.055)/1.055)**2.4);},0);
  const background=element=>{let color=[255,255,255,1];const layers=[];for(let node=element;node;node=node.parentElement)layers.unshift(rgb(getComputedStyle(node).backgroundColor));for(const layer of layers)color=color.map((value,index)=>index===3?1:layer[index]*layer[3]+value*(1-layer[3]));return color;};
  const hub=document.querySelector('.skills-hub');
  const cards=[...hub.querySelectorAll('.skills-actions,section,.learning-actions,fieldset')].filter(visible).map(element=>({name:element.getAttribute('aria-label')||element.className||element.tagName,background:getComputedStyle(element).backgroundColor,luminance:luminance(background(element))}));
  const text=[...hub.querySelectorAll('h1,h2,h3,h4,p,label,legend,button,select,textarea,input:not([type="file"])')].filter(element=>visible(element)&&!element.matches(':disabled')&&!element.closest('fieldset:disabled')).map(element=>{const style=getComputedStyle(element),levels=[luminance(rgb(style.color)),luminance(background(element))].sort((a,b)=>b-a);return {tag:element.tagName,text:(element.getAttribute('aria-label')||element.textContent||element.value||'').trim().slice(0,90),ratio:(levels[0]+.05)/(levels[1]+.05)};});
  const controls=[...hub.querySelectorAll('button,input,select,textarea')].filter(visible).map(element=>({tag:element.tagName,type:element.type,name:element.getAttribute('aria-label')||element.closest('label')?.textContent?.trim().slice(0,80)||element.textContent?.trim().slice(0,80),disabled:element.matches(':disabled'),width:element.getBoundingClientRect().width,height:element.getBoundingClientRect().height}));
  const main=document.querySelector('.main-content');
  return {cards,text,controls,mainWidth:main.clientWidth,mainScrollWidth:main.scrollWidth,writes:window.__fixtureSkillWrites};
 });
 assert.ok(result.cards.length>=3,'Skills page exposes action, directory and learning surfaces');
 for(const card of result.cards)assert.ok(card.luminance>=.8,'Skills card is light: '+card.name+' '+card.background);
 for(const sample of result.text)assert.ok(sample.ratio>=4.5,'Skills text has readable contrast: '+sample.tag+' '+sample.text+' = '+sample.ratio.toFixed(2));
 for(const control of result.controls){assert.ok(control.name,'Skills controls have visible or accessible labels');assert.ok(control.height>=28,'Skills control has a usable target: '+control.name);if(['INPUT','SELECT','TEXTAREA'].includes(control.tag)&&control.type!=='checkbox')assert.ok(control.width>=100,'Skills field has usable width: '+control.name);}
 assert.ok(result.mainScrollWidth<=result.mainWidth+1,'Skills content has no horizontal scroll overflow');
 assert.equal(result.writes.length,0,'Visual Skills scenarios never write, approve or open real file pickers');
 return result;
}

async function openModelCatalogue(dialog) {
 await dialog.getByRole('button',{name:'Choose model',exact:true}).click();
 const models=dialog.getByRole('radiogroup',{name:'Model',exact:true});await models.waitFor();return models;
}

async function prepareModelScenario(page,scenario) {
 const trigger=page.getByRole('button',{name:/^Model and reasoning/});
 await trigger.click();
 const dialog=page.getByRole('dialog',{name:'Model and reasoning',exact:true});await dialog.waitFor();
 if(scenario==='model-effort'){
  const models=await openModelCatalogue(dialog);
  await models.getByRole('radio',{name:'GPT-5.6 Sol',exact:true}).click();
  const slider=dialog.getByRole('slider',{name:'Reasoning effort',exact:true});await slider.focus();await page.keyboard.press('End');
  assert.equal(await slider.getAttribute('aria-valuetext'),'Ultra');
  assert.equal(await dialog.getByRole('button',{name:'Choose model',exact:true}).textContent(),'GPT-5.6 Sol');
 }else if(scenario==='model-unavailable'){
  await dialog.getByText('Could not load models. Provider default remains available.',{exact:true}).waitFor();
  assert.equal(await dialog.getByRole('slider').count(),0,'Discovery failure does not invent reasoning choices');
  const models=await openModelCatalogue(dialog);
  assert.equal(await models.getByRole('radio',{name:'Provider default',exact:true}).getAttribute('aria-checked'),'true');
  assert.equal(await models.getByRole('radio').count(),1,'Discovery failure exposes only the honest provider fallback');
  await dialog.getByRole('button',{name:'Back to effort',exact:true}).click();
 }else if(scenario==='model-claude'){
  assert.equal(await dialog.getByRole('button',{name:'Choose model',exact:true}).textContent(),'Claude Sonnet');
  assert.equal(await dialog.getByRole('slider',{name:'Reasoning effort',exact:true}).getAttribute('aria-valuetext'),'Medium');
 }else if(scenario==='model-medium'){
  assert.equal(await dialog.getByRole('slider',{name:'Reasoning effort',exact:true}).getAttribute('aria-valuetext'),'Medium');
 }else if(scenario==='model-catalogue'){
  const models=await openModelCatalogue(dialog);await models.getByRole('radio',{name:'GPT-6 Astra',exact:true}).waitFor();
 }else {
  await dialog.getByRole('slider',{name:'Reasoning effort',exact:true}).waitFor();
  assert.equal(await dialog.getByRole('slider',{name:'Reasoning effort',exact:true}).getAttribute('aria-valuetext'),'Low');
 }
 return dialog;
}

async function verifyModelPickerGeometry(page) {
 const dialog=page.getByRole('dialog',{name:'Model and reasoning',exact:true});
 await dialog.evaluate(element=>Promise.all(element.getAnimations().filter(animation=>animation.effect?.getTiming().iterations!==Infinity).map(animation=>animation.finished.catch(()=>{}))));
 const geometry=await dialog.evaluate(element=>({rect:element.getBoundingClientRect().toJSON(),width:innerWidth,height:innerHeight,background:getComputedStyle(element).backgroundColor,color:getComputedStyle(element).color,transform:getComputedStyle(element).transform,opacity:getComputedStyle(element).opacity,retainedEntryAnimations:element.getAnimations().filter(animation=>animation.animationName==='effort-card-enter').length,outsideShell:!element.closest('.codex-shell'),scrollHeight:element.scrollHeight,clientHeight:element.clientHeight,buttons:[...element.querySelectorAll('button,input,[role="radio"],[role="tab"]')].map(node=>({name:node.getAttribute('aria-label')||node.textContent.trim(),width:node.getBoundingClientRect().width,height:node.getBoundingClientRect().height})),scrollRegions:[element,...element.querySelectorAll('*')].filter(node=>node.scrollHeight>node.clientHeight&&['auto','scroll'].includes(getComputedStyle(node).overflowY)).map(node=>({role:node.getAttribute('role'),scrollHeight:node.scrollHeight,clientHeight:node.clientHeight}))}));
 assert.equal(geometry.transform,'none','The popup releases its whole-card transform after entry');
 assert.equal(geometry.opacity,'1','The popup is fully opaque after entry');
 assert.equal(geometry.retainedEntryAnimations,0,'The whole-card entry animation is not retained after completion');
 assert.ok(geometry.rect.x>=4&&geometry.rect.right<=geometry.width-4,'Model picker stays within horizontal viewport edges');
 assert.ok(geometry.rect.y>=4&&geometry.rect.bottom<=geometry.height-4,'Model picker stays within vertical viewport edges');
 for(const button of geometry.buttons){assert.ok(button.name,'Model picker controls are named');assert.ok(button.height>=28,'Model picker target is usable: '+button.name);}
 const models=dialog.getByRole('radiogroup',{name:'Model',exact:true});
 if(await models.count()){
  const last=models.getByRole('radio').last();await last.scrollIntoViewIfNeeded();const lastBox=await last.boundingBox();
  assert.ok(lastBox.y>=geometry.rect.y&&lastBox.y+lastBox.height<=geometry.rect.bottom+1,'Last model can be scrolled into the visible popup');
  await models.locator('[aria-checked="true"]').scrollIntoViewIfNeeded();
 }
 return geometry;
}

async function verifyModelInteractions(browser,base,report,artifacts,viewport) {
 const page=await browser.newPage({viewport});const item={viewport,checks:[]};report.modelInteractions.push(item);
 page.on('pageerror',error=>report.pageErrors.push({scenario:'model-interactions',message:String(error)}));
 try {
  await page.goto(base+'/__codex-ui.html?scenario=model-effort',{waitUntil:'domcontentloaded',timeout:90000});await waitForChat(page);
  await prepareModelScenario(page,'model-effort');
  const trigger=page.getByRole('button',{name:/^Model and reasoning/});const dialog=page.getByRole('dialog',{name:'Model and reasoning',exact:true});
  await page.keyboard.press('Escape');await dialog.waitFor({state:'hidden'});
  assert.match(await page.evaluate(()=>document.activeElement?.getAttribute('aria-label')||''),/^Model and reasoning/,'Escape returns keyboard focus to the trigger');
  await trigger.click();await dialog.waitFor();
  assert.equal(await dialog.getByRole('button',{name:'Choose model',exact:true}).textContent(),'GPT-5.6 Sol');
  assert.equal(await dialog.getByRole('slider',{name:'Reasoning effort',exact:true}).getAttribute('aria-valuetext'),'Ultra');
  await page.getByRole('textbox',{name:'Message Codex',exact:true}).click({position:{x:16,y:16}});await dialog.waitFor({state:'hidden'});
  assert.equal(await page.evaluate(()=>document.activeElement?.getAttribute('aria-label')),'Message Codex','Outside dismissal keeps focus on the clicked field');
  item.checks.push('Selection persists across close/reopen; Escape returns focus; outside click dismisses without stealing composer focus.');
  await trigger.click();
  const slider=dialog.getByRole('slider',{name:'Reasoning effort',exact:true});await slider.focus();
  for(const [key,label] of [['Home','Low'],['ArrowRight','Medium'],['End','Ultra'],['ArrowLeft','Max'],['ArrowUp','Ultra'],['End','Ultra']]){
   await page.keyboard.press(key);assert.equal(await slider.getAttribute('aria-valuetext'),label,'Discrete slider keyboard mapping for '+key);
  }
  const range=await slider.boundingBox();
  await slider.click({position:{x:1,y:range.height/2}});assert.equal(await slider.getAttribute('aria-valuetext'),'Low');
  await slider.click({position:{x:range.width-1,y:range.height/2}});assert.equal(await slider.getAttribute('aria-valuetext'),'Ultra');
  assert.equal(await slider.evaluate(element=>document.activeElement===element),true,'Pointer range interaction takes keyboard focus');
  await page.keyboard.press('ArrowLeft');assert.equal(await slider.getAttribute('aria-valuetext'),'Max','Arrow keys work after a pointer endpoint click');
  await page.keyboard.press('ArrowRight');assert.equal(await slider.getAttribute('aria-valuetext'),'Ultra');
  await page.keyboard.press('Escape');
  item.checks.push('The native slider maps Home, End, arrow keys and pointer endpoints only to the supported discrete effort levels.');
  if(viewport.width>=1100){
   await page.locator('.codex-workspace-header').getByRole('button',{name:'Code',exact:true}).click();await page.waitForSelector('.iw-split');
   await trigger.click();item.splitGeometry=await verifyModelPickerGeometry(page);await page.keyboard.press('Escape');
   await page.getByRole('group',{name:'Workspace layout'}).getByRole('button',{name:'Chat',exact:true}).click();
   item.checks.push('Portal remains within the viewport from the narrow chat column in Split mode.');
  }
  await page.getByRole('textbox',{name:'Message Codex',exact:true}).fill('Verify this synthetic model and effort request.');
  await page.getByRole('button',{name:'Send message',exact:true}).click();
  await page.waitForFunction(()=>window.__fixtureSends.length===1);
  item.submitted=await page.evaluate(()=>window.__fixtureSends[0]);
  assert.deepEqual(item.submitted.settings,{model:'fixture-sol',effort:'ultra'});
  await page.getByText('Isolated fixture accepted the exact model and effort selection.',{exact:true}).waitFor();
  assert.equal(await page.getByRole('textbox',{name:'Message Codex',exact:true}).inputValue(),'');
  await trigger.click();assert.equal(await dialog.getByRole('slider',{name:'Reasoning effort',exact:true}).getAttribute('aria-valuetext'),'Ultra');await page.keyboard.press('Escape');
  item.checks.push('The retained send request and matching synthetic receipt carry the selected model/effort exactly; selection survives completion.');
  await trigger.click();await dialog.getByRole('button',{name:'Reset reasoning effort',exact:true}).click();
  assert.equal(await dialog.getByRole('button',{name:'Choose model',exact:true}).textContent(),'GPT-5.6 Sol');
  assert.equal(await dialog.getByRole('slider',{name:'Reasoning effort',exact:true}).getAttribute('aria-valuetext'),'Medium');
  const resetRange=dialog.getByRole('slider',{name:'Reasoning effort',exact:true});const resetRangeBox=await resetRange.boundingBox();
  await resetRange.click({position:{x:resetRangeBox.width-1,y:resetRangeBox.height/2}});
  assert.equal(await resetRange.evaluate(element=>document.activeElement===element),true,'The range regains keyboard focus after Reset');
  await page.keyboard.press('ArrowLeft');assert.equal(await resetRange.getAttribute('aria-valuetext'),'Max','Keyboard adjustment works after Reset and a pointer click');
  await dialog.getByRole('button',{name:'Reset reasoning effort',exact:true}).click();
  await page.keyboard.press('Escape');await dialog.waitFor({state:'hidden'});
  assert.equal(await trigger.getAttribute('aria-expanded'),'false','Escape closes immediately after Reset even if native pointer focus changed');
  assert.match(await page.evaluate(()=>document.activeElement?.getAttribute('aria-label')||''),/^Model and reasoning/,'Reset then Escape returns focus to the trigger');
  await page.getByRole('textbox',{name:'Message Codex',exact:true}).fill('Verify that resetting effort preserves the model and sends its default.');
  await page.getByRole('button',{name:'Send message',exact:true}).click();await page.waitForFunction(()=>window.__fixtureSends.length===2);
  assert.deepEqual(await page.evaluate(()=>window.__fixtureSends[1].settings),{model:'fixture-sol',effort:null});
  item.checks.push('Reset preserves the model, pointer-then-keyboard adjustment works, Escape dismisses immediately, and the next send carries null effort.');

  await page.goto(base+'/__codex-ui.html?scenario=model-unavailable',{waitUntil:'domcontentloaded',timeout:90000});await waitForChat(page);
  await prepareModelScenario(page,'model-unavailable');await page.keyboard.press('Escape');
  await page.getByRole('textbox',{name:'Message Codex',exact:true}).fill('Use the provider default in this isolated fixture.');
  await page.getByRole('button',{name:'Send message',exact:true}).click();await page.waitForFunction(()=>window.__fixtureSends.length===1);
  assert.deepEqual(await page.evaluate(()=>window.__fixtureSends[0].settings),{model:null,effort:null});
  item.checks.push('Discovery failure leaves Provider default usable without inventing a model choice.');

  await page.goto(base+'/__codex-ui.html?scenario=model-claude',{waitUntil:'domcontentloaded',timeout:90000});await waitForChat(page);
  await prepareModelScenario(page,'model-claude');
  const claudeRange=dialog.getByRole('slider',{name:'Reasoning effort',exact:true});await claudeRange.focus();
  await page.keyboard.press('End');assert.equal(await claudeRange.getAttribute('aria-valuetext'),'High');
  assert.equal(await claudeRange.getAttribute('max'),'2','Claude exposes exactly its three advertised levels');
  const claudeModels=await openModelCatalogue(dialog);
  assert.equal(await claudeModels.getByRole('radio',{name:'Claude Sonnet',exact:true}).getAttribute('aria-checked'),'true');
  assert.equal(await dialog.getByRole('tab',{name:'Claude Code',exact:true}).getAttribute('aria-selected'),'true');
  assert.equal(await dialog.getByRole('tab',{name:'Codex',exact:true}).isDisabled(),true,'Existing conversations retain the reviewed provider-switch flow');
  await dialog.getByRole('button',{name:'Back to effort',exact:true}).click();
  assert.equal(await dialog.getByRole('slider',{name:'Reasoning effort',exact:true}).getAttribute('aria-valuetext'),'High');
  await page.keyboard.press('Escape');
  item.checks.push('Claude uses only its advertised effort range, and the model subview retains provider-switch safeguards.');

  await page.goto(base+'/__codex-ui.html?scenario=running',{waitUntil:'domcontentloaded',timeout:90000});await waitForChat(page);
  await page.getByRole('button',{name:'Stop Codex',exact:true}).waitFor();
  assert.equal(await page.getByRole('button',{name:/^Model and reasoning/}).isDisabled(),true,'Running settings remain frozen');
  assert.equal(await page.getByRole('dialog',{name:'Model and reasoning',exact:true}).count(),0);
  assert.equal(await page.evaluate(()=>window.__fixtureSends.length),0);
  item.checks.push('Model changes remain disabled while a turn runs; Stop remains available.');
  item.passed=true;
 }catch(error){item.error=String(error);item.screenshot=path.join(artifacts,'model-interaction-failure-'+viewport.width+'.png');await page.screenshot({path:item.screenshot});throw error;}finally{await page.close();}
}

async function readEffortMotion(page) {
 return page.getByRole('dialog',{name:'Model and reasoning',exact:true}).evaluate(element=>{
  const style=selector=>{const node=element.querySelector(selector);if(!node)return null;const css=getComputedStyle(node);return {color:css.color,backgroundColor:css.backgroundColor,backgroundPosition:css.backgroundPosition,transform:css.transform,opacity:css.opacity,width:node.getBoundingClientRect().width};};
  const nodes=[element,...element.querySelectorAll('*')];
  const seconds=value=>Math.max(...value.split(',').map(part=>parseFloat(part)*(part.trim().endsWith('ms')?.001:1)));
  const animations=element.getAnimations({subtree:true}).map(animation=>({name:animation.animationName||animation.transitionProperty||'',playState:animation.playState,currentTime:animation.currentTime,duration:animation.effect?.getTiming().duration,target:animation.effect?.target?.className||''}));
  return {effort:element.dataset.effort,label:style('.effort-picker-value'),fill:style('.effort-picker-fill'),track:style('.effort-picker-track'),spectrum:style('.effort-picker-spectrum'),ticks:element.querySelectorAll('.effort-picker-ticks > *').length,particles:[...element.querySelectorAll('.effort-picker-particles i')].map(node=>({transform:getComputedStyle(node).transform,opacity:getComputedStyle(node).opacity})),animations,maxAnimation:Math.max(...nodes.map(node=>seconds(getComputedStyle(node).animationDuration))),maxTransition:Math.max(...nodes.map(node=>seconds(getComputedStyle(node).transitionDuration)))};
 });
}

async function verifyEffortMotion(browser,base,report,artifacts,viewport) {
 const page=await browser.newPage({viewport});const item={viewport,checks:[]};report.modelMotion.push(item);
 page.on('pageerror',error=>report.pageErrors.push({scenario:'effort-motion',message:String(error)}));
 const positiveGreen=color=>{const channels=color.match(/[\d.]+/g).slice(0,3).map(Number);return channels[1]>channels[0]&&channels[1]>channels[2];};
 try {
  await page.goto(base+'/__codex-ui.html?scenario=model-medium',{waitUntil:'domcontentloaded',timeout:90000});await waitForChat(page);
  const dialog=await prepareModelScenario(page,'model-medium');const trigger=page.getByRole('button',{name:/^Model and reasoning/});
  assert.match(await trigger.innerText(),/^Select effort/,'Open control displays Select effort');
  await page.waitForTimeout(450);item.normal=await readEffortMotion(page);
  assert.equal(item.normal.effort,'medium');assert.ok(positiveGreen(item.normal.label.color),'Ordinary effort label is green');
  assert.ok(positiveGreen(item.normal.fill.backgroundColor),'Ordinary effort fill is solid green');
  assert.ok(item.normal.fill.width>0&&item.normal.fill.width<item.normal.track.width,'Medium has a partial fill');
  assert.equal(item.normal.ticks,6,'Normal track has one stationary tick per supported effort');
  assert.equal(item.normal.spectrum,null,'Ordinary effort never runs an Ultra gradient');assert.equal(item.normal.particles.length,0);
  assert.equal(item.normal.animations.filter(animation=>animation.playState==='running').length,0,'Ordinary effort settles without ongoing animation');
  item.normalScreenshot=path.join(artifacts,'motion-medium-'+viewport.width+'.png');await dialog.screenshot({path:item.normalScreenshot});
  const slider=dialog.getByRole('slider',{name:'Reasoning effort',exact:true});await slider.focus();await page.keyboard.press('ArrowRight');
  assert.equal(await slider.getAttribute('aria-valuetext'),'High');await page.waitForTimeout(350);
  item.highScreenshot=path.join(artifacts,'motion-high-'+viewport.width+'.png');await dialog.screenshot({path:item.highScreenshot});
  await page.keyboard.press('End');
  assert.equal(await slider.getAttribute('aria-valuetext'),'Ultra');await page.waitForTimeout(450);
  item.ultraBefore=await readEffortMotion(page);assert.equal(item.ultraBefore.effort,'ultra');
  assert.ok(item.ultraBefore.spectrum,'Ultra has a gradient surface');assert.ok(item.ultraBefore.particles.length>0,'Ultra has animated particles');
  assert.ok(item.ultraBefore.animations.some(animation=>animation.playState==='running'),'Ultra animation is active while visible');
  item.beforeScreenshot=path.join(artifacts,'motion-ultra-a-'+viewport.width+'.png');const before=await dialog.screenshot({path:item.beforeScreenshot,animations:'allow'});
  await page.waitForTimeout(650);item.ultraAfter=await readEffortMotion(page);
  item.afterScreenshot=path.join(artifacts,'motion-ultra-b-'+viewport.width+'.png');const after=await dialog.screenshot({path:item.afterScreenshot,animations:'allow'});
  assert.notDeepEqual(item.ultraBefore.particles,item.ultraAfter.particles,'Particle transforms or opacity genuinely change over time');
  assert.notEqual(item.ultraBefore.spectrum.backgroundPosition,item.ultraAfter.spectrum.backgroundPosition,'The Ultra gradient flows over time');
  assert.equal(before.equals(after),false,'Two separated Ultra screenshots contain actual visual motion');
  await page.keyboard.press('Home');await page.waitForTimeout(450);item.returnedNormal=await readEffortMotion(page);
  assert.equal(item.returnedNormal.effort,'low');assert.equal(item.returnedNormal.spectrum,null,'Leaving Ultra removes its animated surface');
  assert.equal(item.returnedNormal.particles.length,0);assert.equal(item.returnedNormal.animations.filter(animation=>animation.playState==='running').length,0);
  await page.keyboard.press('End');await page.waitForTimeout(350);await page.keyboard.press('Escape');await dialog.waitFor({state:'hidden'});
  item.remainingAnimations=await page.evaluate(()=>document.getAnimations().filter(animation=>/effort/i.test(animation.animationName||'')).map(animation=>({name:animation.animationName,playState:animation.playState})));
  assert.deepEqual(item.remainingAnimations,[],'Closing the picker removes every effort animation');
  item.checks.push('Normal efforts use a stationary green partial fill and fixed ticks; Ultra alone flows and twinkles; leaving Ultra and closing stop its animations.');

  await page.emulateMedia({reducedMotion:'reduce'});await trigger.click();await dialog.waitFor();await page.waitForTimeout(450);
  item.reducedBefore=await readEffortMotion(page);await page.waitForTimeout(650);item.reducedAfter=await readEffortMotion(page);
  assert.equal(item.reducedBefore.effort,'ultra');assert.equal(item.reducedBefore.animations.filter(animation=>animation.playState==='running').length,0,'Reduced motion does not animate Ultra');
  assert.ok(item.reducedBefore.maxAnimation<=.001&&item.reducedBefore.maxTransition<=.001,'Reduced motion removes continuous motion and transitions');
  assert.deepEqual(item.reducedBefore.particles,item.reducedAfter.particles,'Reduced-motion particles remain still');
  assert.equal(item.reducedBefore.spectrum.backgroundPosition,item.reducedAfter.spectrum.backgroundPosition,'Reduced-motion gradient remains still');
  item.reducedScreenshot=path.join(artifacts,'motion-reduced-'+viewport.width+'.png');await dialog.screenshot({path:item.reducedScreenshot});
  await slider.focus();await page.keyboard.press('ArrowLeft');assert.equal(await slider.getAttribute('aria-valuetext'),'Max','Reduced motion retains functional effort input');
  await page.keyboard.press('Escape');await dialog.waitFor({state:'hidden'});
  item.checks.push('Reduced-motion preference produces a static Ultra appearance while effort selection remains functional.');item.passed=true;
 }catch(error){item.error=String(error);item.screenshot=path.join(artifacts,'effort-motion-failure-'+viewport.width+'.png');await page.screenshot({path:item.screenshot});throw error;}finally{await page.close();}
}

async function verifyInteractions(browser,base,report,artifacts,viewport) {
 const page=await browser.newPage({viewport});
 const item={kind:'keyboard-and-owner-continuity',viewport,checks:[]};report.interactions.push(item);
 page.on('pageerror',error=>report.pageErrors.push({scenario:'interactions',message:String(error)}));
 try {
  await page.goto(base+'/__codex-ui.html?scenario=populated',{waitUntil:'domcontentloaded',timeout:90000});await waitForChat(page);
  const composer=page.getByRole('textbox',{name:'Message Codex'});
  await composer.fill('Keep this unsent draft while I inspect the workspace.');
  await page.evaluate(()=>{window.__retainedComposer=document.querySelector('.dc-composer textarea');});
  const changes=page.locator('.codex-workspace-header').getByRole('button',{name:'Changes',exact:true});
  await changes.focus();await page.keyboard.press('Enter');
  await page.getByRole('button',{name:'Close tool panel'}).waitFor();
  await page.getByRole('button',{name:'Close tool panel'}).focus();await page.keyboard.press('Escape');
  await page.waitForFunction(()=>document.querySelector('.codex-tool-pane')?.hidden);
  assert.equal(await page.evaluate(()=>document.activeElement?.getAttribute('aria-label')),'Changes','Closing tool restores focus to its opener');
  assert.equal(await composer.inputValue(),'Keep this unsent draft while I inspect the workspace.');
  assert.equal(await page.evaluate(()=>window.__retainedComposer===document.querySelector('.dc-composer textarea')),true,'Panel switching retains the chat owner DOM');
  item.checks.push('Keyboard opens Changes; Escape closes it and restores focus; unsent chat and its owner survive.');

  const showSidebar=page.getByRole('button',{name:'Show project sidebar',exact:true});
  if(await showSidebar.isVisible())await showSidebar.click();
  await page.getByRole('searchbox',{name:'Search conversation titles'}).waitFor();
  if(viewport.width>=1100){
   const separator=page.getByRole('separator',{name:'Sidebar width'});const width=Number(await separator.getAttribute('aria-valuenow'));
   await separator.focus();await page.keyboard.press('ArrowRight');
   await page.waitForFunction(previous=>Number(document.querySelector('[role="separator"][aria-label="Sidebar width"]')?.getAttribute('aria-valuenow'))>previous,width);
   item.checks.push('Sidebar can be resized from the keyboard.');
  }
  await page.getByRole('searchbox',{name:'Search conversation titles'}).fill('Polish');
  await page.getByRole('button',{name:'Polish the landing page',exact:true}).waitFor();
  await page.getByRole('button',{name:'Polish the landing page',exact:true}).click();
  await page.waitForFunction(()=>document.querySelector('.shell-conversation-heading strong')?.textContent==='Polish the landing page');
  assert.equal(await composer.inputValue(),'','Another project does not inherit the first project draft');
  if(await showSidebar.isVisible())await showSidebar.click();
  await page.getByRole('searchbox',{name:'Search conversation titles'}).fill('');
  await page.getByRole('button',{name:'Add a subtract function',exact:true}).click();
  await waitForChat(page);
  assert.equal(await composer.inputValue(),'Keep this unsent draft while I inspect the workspace.','Cross-project navigation retains the original conversation draft');
  item.checks.push('Title search and cross-project chat selection preserve independent drafts.');
  if(await showSidebar.isVisible())await showSidebar.click();
  await page.getByRole('searchbox',{name:'Search conversation titles'}).focus();await page.keyboard.press('Escape');
  await page.waitForFunction(()=>document.querySelector('.codex-project-sidebar')?.hidden);
  assert.equal(await page.evaluate(()=>document.activeElement?.getAttribute('aria-controls')),'workbench-sidebar','Sidebar Escape restores focus to sidebar control');
  item.checks.push('Sidebar drawer dismisses with Escape and restores keyboard focus.');

  await page.locator('.codex-workspace-header').getByRole('button',{name:'Code',exact:true}).click();await openCodeFile(page);
  const codeInput=page.locator('.monaco-editor textarea.inputarea');await codeInput.focus();await page.keyboard.press('ControlOrMeta+Home');await page.keyboard.type('// retained editor draft\n');
  await page.waitForFunction(()=>document.querySelector('.ide-editor-status')?.textContent.includes('Unsaved'));
  const editor=await page.locator('.monaco-editor').elementHandle();
  await page.getByRole('group',{name:'Workspace layout'}).getByRole('button',{name:'Chat',exact:true}).click();
  await page.locator('.codex-workspace-header').getByRole('button',{name:'Code',exact:true}).click();
  assert.equal(await editor.evaluate(node=>node.isConnected),true,'Layout changes keep the original editor instance');
  assert.match(await page.locator('.ide-editor-status').innerText(),/Unsaved/);
  assert.match(await page.locator('.monaco-editor .view-lines').innerText(),/retained\s+editor\s+draft/);
  assert.equal(await composer.inputValue(),'Keep this unsent draft while I inspect the workspace.');
  assert.equal(await page.evaluate(()=>window.__fixtureSends.length),0,'Navigation never submitted a prompt');
  item.checks.push('Chat/Code/Split preserve the same editor instance, unsaved buffer and unsent chat; no provider execution.');
  item.screenshot=path.join(artifacts,'continuity-'+viewport.width+'.png');await page.screenshot({path:item.screenshot});item.passed=true;
 }catch(error){item.error=String(error);item.alerts=await page.getByRole('alert').allTextContents();item.screenshot=path.join(artifacts,'continuity-failure-'+viewport.width+'.png');await page.screenshot({path:item.screenshot});throw error;}finally{await page.close();}
}

async function readAppearanceGeometry(page) {
 return page.evaluate(()=>{
  const visible=node=>!!node?.getClientRects().length;
  const rect=selector=>{const node=document.querySelector(selector);return visible(node)?node.getBoundingClientRect().toJSON():null;};
  const rgb=value=>{const channels=value.match(/[\d.]+/g)?.map(Number);return channels?.length>=3?[...channels.slice(0,3),channels[3]??1]:[255,255,255,1];};
  const luminance=color=>color.slice(0,3).reduce((sum,value,index)=>{const channel=value/255;return sum+[.2126,.7152,.0722][index]*(channel<=.04045?channel/12.92:((channel+.055)/1.055)**2.4);},0);
  const background=node=>{let color=[255,255,255,1];const layers=[];for(let current=node;current;current=current.parentElement)layers.unshift(rgb(getComputedStyle(current).backgroundColor));for(const layer of layers)color=color.map((value,index)=>index===3?1:layer[index]*layer[3]+value*(1-layer[3]));return color;};
  const selectors=['.codex-shell','.app-navigation-rail','.codex-workspace-header','.dc-composer','.dc-project-row','.empty-chat-composer','.empty-chat-project','.model-picker-popover','.dc-options-menu','.workbench-menu-popover','.workbench-settings','.source-control','.scm-diff','.integrated-workspace','.monaco-editor-background','.skills-hub','.skills-bundle-import','.skill-directory-import','.learning-proposals','.connections-content','.connection-card','.claude-sign-in'];
  const surfaces=selectors.flatMap(selector=>{const node=document.querySelector(selector);if(!visible(node))return[];return[{selector,color:getComputedStyle(node).color,background:background(node),luminance:luminance(background(node))}];});
  const text=['.shell-conversation-heading strong','.dc-composer textarea','.dc-project-choice','.model-picker-trigger','.workbench-settings h3','.workbench-menu-popover [role="menuitem"]','.model-picker-models strong','.effort-picker-value','.skills-hub h2','.connections-content h2','.claude-sign-in-copy strong'].flatMap(selector=>{const node=document.querySelector(selector);if(!visible(node)||node.matches(':disabled'))return[];const levels=[luminance(rgb(getComputedStyle(node).color)),luminance(background(node))].sort((a,b)=>b-a);return[{selector,ratio:(levels[0]+.05)/(levels[1]+.05)}];});
  return {theme:document.documentElement.dataset.theme,appearance:document.documentElement.dataset.appearance,stored:localStorage.getItem('codeswitch.appearance.v1'),surfaces,text,
   composer:rect('.dc-composer'),shell:rect('.dc-composer-shell'),footer:rect('.dc-project-row'),model:rect('.model-picker-trigger'),send:rect('.dc-send'),options:rect('.dc-options > summary'),toolbar:rect('.dc-composer-toolbar'),toolbarPaddingRight:parseFloat(document.querySelector('.dc-composer-toolbar')?getComputedStyle(document.querySelector('.dc-composer-toolbar')).paddingRight:'0'),emptyComposer:rect('.empty-chat-composer'),emptyFooter:rect('.empty-chat-project')};
 });
}

function assertAppearanceGeometry(value,theme,viewport,scene) {
 assert.equal(value.theme,theme,'Resolved theme follows appearance for '+scene);
 for(const surface of value.surfaces){
  if(theme==='dark')assert.ok(surface.luminance<.23,'Dark surface does not retain a light panel: '+surface.selector+' ('+surface.luminance.toFixed(3)+')');
  else assert.ok(surface.luminance>.65,'Light surface stays neutral and light: '+surface.selector+' ('+surface.luminance.toFixed(3)+')');
 }
 for(const sample of value.text)assert.ok(sample.ratio>=4.5,'Readable control/title contrast: '+sample.selector+' ('+sample.ratio.toFixed(2)+')');
 if(value.composer){
  assert.ok(value.footer,'Selected project has a workspace footer');
  assert.ok(value.footer.top>=value.composer.bottom-1,'Workspace footer sits below the composer');
  assert.ok(value.footer.bottom<=viewport.height,'Workspace footer stays within the window');
  assert.ok(value.model&&value.send&&value.options&&value.toolbar,'Composer controls remain visible');
  assert.ok(value.model.right<=value.send.left+1,'Model selector and send button never overlap');
  assert.ok(value.send.right<=value.composer.right+1&&value.model.left>=value.options.right-1,'Controls fit inside composer');
  assert.ok(Math.abs(value.send.right-(value.toolbar.right-value.toolbarPaddingRight))<=1,'Send button stays at the right edge of the toolbar');
  assert.ok(value.model.left>=value.toolbar.left+value.toolbar.width/2-24,'Model selector sits in the right control group');
 }
 if(value.emptyComposer&&value.emptyFooter)assert.ok(value.emptyFooter.top>=value.emptyComposer.bottom-1,'Empty-project picker also sits below its composer');
}

async function openAppearanceSettings(page) {
 await page.getByRole('button',{name:'Application menu',exact:true}).click();
 await page.getByRole('menuitem',{name:'Settings',exact:true}).click();
 await page.getByRole('combobox',{name:'Appearance',exact:true}).waitFor();
}

async function verifyAppearanceScenes(browser,base,report,artifacts,viewport) {
 const scenes=process.env.CODEX_UI_APPEARANCE_SCENES?.split(',')??['empty','new-project','populated','picker','options','app-menu','settings','git','split',...(viewport.width>=1100?['skills','connections','claude-login-waiting']:[])];
 for(const theme of ['light','dark'])for(const scene of scenes){
  const page=await browser.newPage({viewport,colorScheme:theme});const item={theme,scene,viewport};report.appearanceCases.push(item);
  page.on('pageerror',error=>report.pageErrors.push({scenario:'appearance-'+scene+'-'+theme,message:String(error)}));
  try{
   await page.addInitScript(theme=>{localStorage.setItem('codeswitch.appearance.v1',theme);},theme);
   const scenario=['empty','new-project','git','split','claude-login-waiting'].includes(scene)?scene:'populated';
   await page.goto(base+'/__codex-ui.html?scenario='+scenario,{waitUntil:'domcontentloaded',timeout:90000});
   await page.waitForSelector('.codex-workspace-header',{timeout:60000});
   await page.waitForSelector(scene==='empty'?'.empty-chat-composer':'.dc-composer');
   await page.waitForFunction(theme=>document.documentElement.dataset.theme===theme,theme);
   if(!['empty','new-project'].includes(scene))await waitForChat(page);
   if(scene==='new-project'||scene==='populated')await page.getByRole('textbox',{name:'Message Codex'}).fill('Build a clear, focused workspace.');
   if(scene==='picker'){
    await page.getByRole('button',{name:/^Model and reasoning/}).click();
    await page.getByRole('slider',{name:'Reasoning effort',exact:true}).press('End');
    await page.waitForTimeout(400);
   }
   if(scene==='options')await page.locator('summary[aria-label="Conversation options"]').click();
   if(scene==='app-menu')await page.getByRole('button',{name:'Application menu',exact:true}).click();
   if(scene==='settings')await openAppearanceSettings(page);
   if(scene==='skills')await prepareSkillsScenario(page,'skills');
   if(scene==='claude-login-waiting')await prepareClaudeLoginScenario(page,scene);
   if(scene==='connections'){
    await page.getByRole('button',{name:'Application menu',exact:true}).click();
    await page.getByRole('menuitem',{name:'Connections',exact:true}).click();
    await page.waitForSelector('.connections-content');
   }
   if(scene==='git'){
    await page.getByRole('button',{name:'View working diff for src/calculator.ts'}).click();
    await page.waitForSelector('.scm-diff');
   }
   if(scene==='split'){
    await openCodeFile(page);
    await page.waitForSelector('.iw-split');
   }
   if(scene==='sidebar-open'||scene==='sidebar-closed'){
    const open=await page.getByRole('button',{name:'Hide project sidebar',exact:true}).count()>0;
    if(open!==(scene==='sidebar-open'))await page.locator('.codex-workspace-header [aria-controls="workbench-sidebar"]').click();
   }
   if(viewport.width>=1100&&(scene==='settings'||scene==='git')){
    const resize=page.getByRole('separator',{name:'Tool panel width',exact:true});
    await resize.focus();const before=await resize.getAttribute('aria-valuenow');await resize.press('ArrowLeft');
    await page.waitForFunction(before=>document.querySelector('.codex-tool-pane [role="separator"]')?.getAttribute('aria-valuenow')!==before,before);
    item.resizedTool={before,after:await resize.getAttribute('aria-valuenow')};
   }
   if(viewport.width>=1100&&scene==='sidebar-open'){
    const resize=page.getByRole('separator',{name:'Sidebar width',exact:true});
    await resize.focus();const before=await resize.getAttribute('aria-valuenow');await resize.press('ArrowRight');
    await page.waitForFunction(before=>document.querySelector('.codex-project-sidebar [role="separator"]')?.getAttribute('aria-valuenow')!==before,before);
    item.resizedSidebar={before,after:await resize.getAttribute('aria-valuenow')};
   }
   await page.waitForTimeout(250);
   item.cornerInspection=await page.evaluate(()=>{
    const visible=node=>!!node?.getClientRects().length;
    const surfaces=['.workspace-shell','.codex-project-sidebar','.codex-tool-pane','.integrated-workspace'].flatMap(selector=>{const node=document.querySelector(selector);if(!visible(node))return[];const style=getComputedStyle(node),rect=node.getBoundingClientRect();return[{selector,rect:rect.toJSON(),radii:[style.borderTopLeftRadius,style.borderTopRightRadius,style.borderBottomRightRadius,style.borderBottomLeftRadius],overflow:style.overflow,clipPath:style.clipPath,cornerHits:[[rect.right-1,rect.top+1],[rect.right-1,rect.bottom-1]].map(([x,y])=>{const target=document.elementFromPoint(x,y);return{className:target?.className,isWithinSurface:node.contains(target)}})}];});
    const controls=['.panel-resize-handle','.workbench-menu-popover [role="menuitem"]','.codex-tool-pane .workbench-sidebar-heading button','.model-picker-popover button'].flatMap(selector=>[...document.querySelectorAll(selector)].filter(visible).map(node=>{const r=node.getBoundingClientRect(),target=document.elementFromPoint(r.left+r.width/2,r.top+r.height/2);return{name:node.getAttribute('aria-label')||node.textContent?.trim(),selector,rect:r.toJSON(),centerReachable:node.contains(target)}}));return{surfaces,controls};
   });
   for(const control of item.cornerInspection.controls){
    // An intentionally open drawer overlays other panels; only test its handle.
    if(control.selector==='.panel-resize-handle'&&viewport.width<1100&&scene!=='sidebar-open'&&control.name==='Sidebar width')continue;
    assert.ok(control.centerReachable,'Corner clipping does not obscure '+control.name);
   }
   item.styles=await readAppearanceGeometry(page);
   assertAppearanceGeometry(item.styles,theme,viewport,scene);
   item.geometry=await shellGeometry(page);assertShellGeometry(item.geometry,viewport,'appearance-'+scene);
   item.screenshot=path.join(artifacts,'appearance-'+theme+'-'+scene+'-'+viewport.width+'.png');await page.screenshot({path:item.screenshot});
   assert.equal(await page.evaluate(()=>window.__fixtureSends.length),0,'Appearance checks never launch coding turns');item.passed=true;
   console.log('Captured appearance',theme,scene,viewport.width);
  }catch(error){item.error=String(error);item.styles??=await readAppearanceGeometry(page);item.screenshot=path.join(artifacts,'appearance-'+theme+'-'+scene+'-'+viewport.width+'-failure.png');await page.screenshot({path:item.screenshot});throw error;}finally{await page.close();}
 }
}

async function verifyAppearanceInteractions(browser,base,report,artifacts,viewport) {
 const page=await browser.newPage({viewport,colorScheme:'light'});const item={viewport,checks:[]};report.appearanceInteractions.push(item);
 page.on('pageerror',error=>report.pageErrors.push({scenario:'appearance-interactions',message:String(error)}));
 try{
  await page.addInitScript(()=>{if(!localStorage.getItem('codeswitch.appearance.v1'))localStorage.setItem('codeswitch.appearance.v1','system');});
  await page.goto(base+'/__codex-ui.html?scenario=populated',{waitUntil:'domcontentloaded',timeout:90000});await waitForChat(page);
  const draft=page.getByRole('textbox',{name:'Message Codex'});await draft.fill('Keep this draft through appearance changes.');
  await page.locator('.codex-workspace-header').getByRole('button',{name:'Code',exact:true}).click();await openCodeFile(page);
  const editorInput=page.locator('.monaco-editor textarea.inputarea');await editorInput.focus();await page.keyboard.press('ControlOrMeta+Home');await page.keyboard.type('// appearance draft remains unsaved\n');
  await page.waitForFunction(()=>document.querySelector('.ide-editor-status')?.textContent.includes('Unsaved'));
  await page.evaluate(()=>{window.__appearanceComposer=document.querySelector('.dc-composer textarea');window.__appearanceEditor=document.querySelector('.monaco-editor');});
  await openAppearanceSettings(page);
  const select=page.getByRole('combobox',{name:'Appearance',exact:true});
  await select.selectOption('dark');
  await page.waitForFunction(()=>document.documentElement.dataset.theme==='dark'&&document.documentElement.dataset.appearance==='dark');
  assert.equal(await page.evaluate(()=>localStorage.getItem('codeswitch.appearance.v1')),'dark');
  await page.emulateMedia({colorScheme:'light'});await page.waitForTimeout(150);
  assert.equal(await page.evaluate(()=>document.documentElement.dataset.theme),'dark','Explicit Dark overrides the system preference');
  await select.selectOption('light');await page.waitForFunction(()=>document.documentElement.dataset.theme==='light');
  await page.emulateMedia({colorScheme:'dark'});await page.waitForTimeout(150);
  assert.equal(await page.evaluate(()=>document.documentElement.dataset.theme),'light','Explicit Light overrides the system preference');
  await select.selectOption('system');await page.waitForFunction(()=>document.documentElement.dataset.theme==='dark'&&document.documentElement.dataset.appearance==='system');
  await page.emulateMedia({colorScheme:'light'});await page.waitForFunction(()=>document.documentElement.dataset.theme==='light');
  await page.emulateMedia({colorScheme:'dark'});await page.waitForFunction(()=>document.documentElement.dataset.theme==='dark');
  item.checks.push('Light/Dark overrides persist; System follows OS color-scheme changes immediately.');
  await page.getByRole('button',{name:'Close tool panel',exact:true}).click();
  assert.equal(await draft.inputValue(),'Keep this draft through appearance changes.');
  assert.equal(await page.evaluate(()=>window.__appearanceComposer===document.querySelector('.dc-composer textarea')&&window.__appearanceEditor===document.querySelector('.monaco-editor')),true,'Theme changes preserve chat and editor instances');
  await page.locator('.codex-workspace-header').getByRole('button',{name:'Code',exact:true}).click();
  await page.waitForSelector('.monaco-editor',{state:'visible'});
  assert.match(await page.locator('.ide-editor-status').innerText(),/Unsaved/);
  assert.match(await page.locator('.monaco-editor .view-lines').innerText(),/appearance\s+draft\s+remains\s+unsaved/);
  await page.waitForFunction(()=>{const node=document.querySelector('.monaco-editor-background');return node&&getComputedStyle(node).backgroundColor.match(/[\d.]+/g)?.slice(0,3).every(value=>Number(value)<128);});
  item.finalStyles=await readAppearanceGeometry(page);assertAppearanceGeometry(item.finalStyles,'dark',viewport,'appearance-continuity');
  assert.equal(await page.evaluate(()=>window.__fixtureSends.length),0);
  item.checks.push('Conversation DOM/draft and editor instance/unsaved text survive theme changes without sending or saving.');
  item.screenshot=path.join(artifacts,'appearance-continuity-'+viewport.width+'.png');await page.screenshot({path:item.screenshot});
  await openAppearanceSettings(page);await select.selectOption('dark');
  await page.reload({waitUntil:'domcontentloaded',timeout:90000});await waitForChat(page);
  await page.waitForFunction(()=>document.documentElement.dataset.theme==='dark'&&document.documentElement.dataset.appearance==='dark');
  await openAppearanceSettings(page);assert.equal(await select.inputValue(),'dark','Appearance survives a reload');
  await select.selectOption('system');await page.emulateMedia({colorScheme:'light'});
  await page.reload({waitUntil:'domcontentloaded',timeout:90000});await waitForChat(page);
  await page.waitForFunction(()=>document.documentElement.dataset.theme==='light'&&document.documentElement.dataset.appearance==='system');
  item.checks.push('Dark and System preferences survive reopening, including the current system resolution.');
  item.passed=true;
 }catch(error){item.error=String(error);item.screenshot=path.join(artifacts,'appearance-continuity-failure-'+viewport.width+'.png');await page.screenshot({path:item.screenshot});throw error;}finally{await page.close();}
}

// Sample inside the appearance event, before Playwright or screenshot waits can
// hide a WebKit transition retaining colors from the previous palette.
async function verifyAppearanceTransitions(browser,base,report,artifacts,viewport) {
 const page=await browser.newPage({viewport,colorScheme:'light'});const item={viewport,changes:[],checks:[]};report.appearanceTransitions.push(item);
 page.on('pageerror',error=>report.pageErrors.push({scenario:'appearance-transitions',message:String(error)}));
 try{
  await page.addInitScript(()=>localStorage.setItem('codeswitch.appearance.v1','light'));
  await page.goto(base+'/__codex-ui.html?scenario=populated',{waitUntil:'domcontentloaded',timeout:90000});await waitForChat(page);
  const draft=page.getByRole('textbox',{name:'Message Codex'});await draft.fill('Preserve this draft during rapid appearance changes.');
  await page.evaluate(()=>window.__transitionComposer=document.querySelector('.dc-composer textarea'));
  await openAppearanceSettings(page);
  await page.mouse.move(2,2);
  await page.waitForTimeout(200);
  await page.evaluate(()=>{
   const rgb=value=>{const values=value.match(/[\d.]+/g)?.map(Number);return values?.length>=3?[...values.slice(0,3),values[3]??1]:[255,255,255,1];};
   const luminance=color=>color.slice(0,3).reduce((sum,value,index)=>{const channel=value/255;return sum+[.2126,.7152,.0722][index]*(channel<=.04045?channel/12.92:((channel+.055)/1.055)**2.4);},0);
   const background=node=>{let result=[255,255,255,1];const layers=[];for(let current=node;current;current=current.parentElement)layers.unshift(rgb(getComputedStyle(current).backgroundColor));for(const layer of layers)result=result.map((value,index)=>index===3?1:layer[index]*layer[3]+value*(1-layer[3]));return result;};
   const probe=document.createElement('span');probe.style.cssText='position:fixed;visibility:hidden;pointer-events:none;transition:none!important;animation:none!important';document.documentElement.append(probe);
   const expected=(property,token)=>{probe.style[property]='var('+token+')';return getComputedStyle(probe)[property];};
   window.__transitionSample=stage=>({stage,theme:document.documentElement.dataset.theme,appearance:document.documentElement.dataset.appearance,
    labels:[['.dc-project-choice','--ui-muted'],['.dc-copy-choice','--ui-muted'],['.model-picker-trigger','--ui-text'],['.model-picker-label','--ui-text'],['.dc-options > summary','--ui-muted']].map(([selector,token])=>{const node=document.querySelector(selector);if(!node)throw Error('Missing transition target '+selector);const color=getComputedStyle(node).color;const levels=[luminance(rgb(color)),luminance(background(node))].sort((a,b)=>b-a);return {selector,color,expected:expected('color',token),contrast:(levels[0]+.05)/(levels[1]+.05)};}),
    shadows:['.dc-composer-shell'].map(selector=>({selector,actual:getComputedStyle(document.querySelector(selector)).boxShadow,expected:expected('boxShadow','--ui-shadow')}))
   });
   window.__transitionRecords=[];
   window.addEventListener('codeswitch:appearance-change',()=>{
    const record={theme:document.documentElement.dataset.theme,appearance:document.documentElement.dataset.appearance,samples:[window.__transitionSample('event')],complete:false};window.__transitionRecords.push(record);
    if(window.__transitionRapid){record.complete=true;return;}
    queueMicrotask(()=>record.samples.push(window.__transitionSample('microtask')));
    requestAnimationFrame(()=>{record.samples.push(window.__transitionSample('frame-1'));requestAnimationFrame(()=>record.samples.push(window.__transitionSample('frame-2')));});
    setTimeout(()=>{record.samples.push(window.__transitionSample('settled'));record.complete=true;},220);
   });
  });
  const assertRecords=records=>{
   assert.ok(records.length,'Appearance changes publish samples');
   for(const record of records)for(const sample of record.samples){
    assert.equal(sample.theme,record.theme,'Samples stay bound to their palette change');
    for(const label of sample.labels){assert.equal(label.color,label.expected,record.theme+' '+sample.stage+' updates '+label.selector+' atomically');assert.ok(label.contrast>=4.5,record.theme+' '+sample.stage+' readable '+label.selector+' ('+label.contrast.toFixed(2)+')');}
    for(const shadow of sample.shadows)assert.equal(shadow.actual,shadow.expected,record.theme+' '+sample.stage+' updates '+shadow.selector+' shadow atomically');
   }
  };
  const select=page.getByRole('combobox',{name:'Appearance',exact:true});
  const capture=async(change,label)=>{
   const count=await page.evaluate(()=>window.__transitionRecords.length);await change();
   await page.waitForFunction(count=>window.__transitionRecords.length===count+1&&window.__transitionRecords.at(-1).complete,count);
   const records=await page.evaluate(count=>window.__transitionRecords.slice(count),count);item.changes.push({label,records});assertRecords(records);
  };
  for(const theme of ['dark','light','dark','light'])await capture(()=>select.selectOption(theme),'Explicit '+theme);
  await capture(()=>select.selectOption('system'),'Follow system');
  await capture(()=>page.emulateMedia({colorScheme:'dark'}),'System dark');
  await capture(()=>page.emulateMedia({colorScheme:'light'}),'System light');
  item.checks.push('Project, working-copy, model and options labels and composer shadow match the new palette synchronously, in microtasks, in the first two frames, and after settling.');
  const rapid=await page.evaluate(()=>{
   const start=window.__transitionRecords.length;window.__transitionRapid=true;
   const select=document.querySelector('select[aria-label="Appearance"]');
   for(const theme of ['dark','light','dark','light']){select.value=theme;select.dispatchEvent(new Event('change',{bubbles:true}));}
   window.__transitionRapid=false;return window.__transitionRecords.slice(start);
  });
  assert.equal(rapid.length,4,'Rapid toggles exercise each requested palette');item.changes.push({label:'Rapid toggles within one task',records:rapid});assertRecords(rapid);
  await page.waitForTimeout(250);
  const final=await page.evaluate(()=>window.__transitionSample('after-rapid-toggle'));item.afterRapid=final;assertRecords([{theme:'light',samples:[final]}]);
  const durations=await page.locator('.model-picker-trigger').evaluate(node=>getComputedStyle(node).transitionDuration.split(',').map(value=>parseFloat(value)));
  assert.ok(durations.some(value=>value>0),'Normal control transitions resume after the palette switch');
  assert.equal(await draft.inputValue(),'Preserve this draft during rapid appearance changes.');
  assert.equal(await page.evaluate(()=>window.__transitionComposer===document.querySelector('.dc-composer textarea')),true,'Appearance changes preserve the same composer');
  assert.equal(await page.evaluate(()=>window.__fixtureSends.length),0,'Palette regression never submits a coding turn');
  item.checks.push('Repeated toggles do not leave stale colors or shadows, normal control transitions resume, and the original composer/draft are retained without execution.');
  await page.getByRole('button',{name:'Close tool panel',exact:true}).click();
  item.screenshot=path.join(artifacts,'appearance-transition-light-'+viewport.width+'.png');await page.screenshot({path:item.screenshot});
  item.passed=true;
 }catch(error){item.error=String(error);item.captured=await page.evaluate(()=>window.__transitionRecords??[]);item.screenshot=path.join(artifacts,'appearance-transition-failure-'+viewport.width+'.png');await page.screenshot({path:item.screenshot});throw error;}finally{await page.close();}
}

async function verifyAccessibilityMedia(browser,base,report,artifacts) {
 for(const profile of [
  {name:'reduced-motion',features:[{name:'prefers-reduced-motion',value:'reduce'}]},
  {name:'reduced-transparency',features:[{name:'prefers-reduced-transparency',value:'reduce'}]},
  {name:'increased-contrast',features:[{name:'prefers-contrast',value:'more'}]},
  {name:'forced-colors',features:[{name:'forced-colors',value:'active'}]},
 ]){
  const page=await browser.newPage({viewport:{width:900,height:640}});const item={profile:profile.name};report.accessibility.push(item);
  try {
   const cdp=await page.context().newCDPSession(page);await cdp.send('Emulation.setEmulatedMedia',{features:profile.features});
   await page.goto(base+'/__codex-ui.html?scenario=populated',{waitUntil:'domcontentloaded',timeout:90000});await waitForChat(page);
   const header=page.locator('.codex-workspace-header');await header.getByRole('button',{name:'Changes',exact:true}).focus();
   item.styles=await page.evaluate(features=>{
    const seconds=value=>Math.max(...value.split(',').map(part=>parseFloat(part)*(part.trim().endsWith('ms')?.001:1)));
    const visible=[...document.querySelectorAll('.codex-shell *')].filter(node=>node.getClientRects().length);
    const surfaces=['.app-navigation-rail','.codex-workspace-header','.codex-tool-pane','.dc-composer','.dc-options-menu'].map(selector=>{const element=document.querySelector(selector),style=getComputedStyle(element);return {selector,background:style.backgroundColor,backdropFilter:style.backdropFilter,color:style.color,border:style.borderColor};});
    const rgb=value=>{const values=value.match(/[\d.]+/g)?.map(Number);return values?.length>=3?[values[0],values[1],values[2],values[3]??1]:[255,255,255,1];};
    const luminance=color=>color.slice(0,3).reduce((total,value,index)=>{const channel=value/255;return total+[.2126,.7152,.0722][index]*(channel<=.04045?channel/12.92:((channel+.055)/1.055)**2.4);},0);
    const textContrast=['.shell-conversation-heading strong','.dc-message-text','.dc-project-choice','.dc-provider-controls button[aria-haspopup="dialog"]'].map(selector=>{
     const element=document.querySelector(selector),foreground=rgb(getComputedStyle(element).color);let background=[255,255,255,1];
     const layers=[];for(let node=element;node;node=node.parentElement)layers.unshift(rgb(getComputedStyle(node).backgroundColor));
     for(const layer of layers)background=background.map((value,index)=>index===3?1:layer[index]*layer[3]+value*(1-layer[3]));
     const values=[luminance(foreground),luminance(background)].sort((a,b)=>b-a);return {selector,ratio:(values[0]+.05)/(values[1]+.05)};
    });
    const focus=getComputedStyle(document.activeElement);return {matches:features.every(({name,value})=>matchMedia('('+name+': '+value+')').matches),maxAnimation:Math.max(...visible.map(node=>seconds(getComputedStyle(node).animationDuration))),maxTransition:Math.max(...visible.map(node=>seconds(getComputedStyle(node).transitionDuration))),surfaces,textContrast,focus:{outlineStyle:focus.outlineStyle,outlineWidth:focus.outlineWidth,outlineColor:focus.outlineColor}};
   },profile.features);
   assert.equal(item.styles.matches,true,'Browser emulates '+profile.name);
   assert.ok(parseFloat(item.styles.focus.outlineWidth)>=1&&item.styles.focus.outlineStyle!=='none','Keyboard focus stays visible under '+profile.name);
   if(profile.name==='reduced-motion')assert.ok(item.styles.maxAnimation<=.001&&item.styles.maxTransition<=.001,'Reduced motion removes interface animations/transitions');
   if(profile.name==='reduced-transparency')for(const surface of item.styles.surfaces){assert.equal(surface.backdropFilter,'none','Reduced transparency removes blur: '+surface.selector);if(surface.selector!=='.app-navigation-rail')assert.ok(!/rgba\([^)]*,\s*0(?:\.\d+)?\)$/.test(surface.background),'Reduced transparency gives opaque surfaces: '+surface.selector);}
   if(profile.name==='forced-colors')for(const surface of item.styles.surfaces)assert.notEqual(surface.color,surface.background,'Forced-colors keeps foreground distinct from surface');
   if(profile.name==='increased-contrast')for(const sample of item.styles.textContrast)assert.ok(sample.ratio>=4.5,'Small text reaches WCAG AA contrast: '+sample.selector+' = '+sample.ratio.toFixed(2));
   assertShellGeometry(await shellGeometry(page),{width:900,height:640},profile.name);
   item.screenshot=path.join(artifacts,profile.name+'.png');await page.screenshot({path:item.screenshot});item.passed=true;
  }catch(error){item.error=String(error);item.screenshot=path.join(artifacts,profile.name+'-failure.png');await page.screenshot({path:item.screenshot});throw error;}finally{await page.close();}
 }
}
(async()=>{
 const artifacts=await fs.mkdtemp(path.join(os.tmpdir(),'codeswitch-codex-ui-'));
 const {createServer}=await import(pathToFileURL(path.join(desktop,'node_modules/vite/dist/node/index.js')).href);
 const id=path.join(desktop,'.codex-ui-fixture.tsx');
 const server=await createServer({root:desktop,configFile:path.join(desktop,'vite.config.ts'),cacheDir:process.env.CODEX_UI_CACHE_DIR||path.join(artifacts,'vite-cache'),plugins:[{name:'codex-ui-fixture',resolveId(value){if(value==='/__codex-ui.tsx')return id},load(value){if(value===id)return source},configureServer(server){server.middlewares.use(async(req,res,next)=>{if(req.url?.startsWith('/__codex-ui.html')){res.setHeader('Content-Type','text/html');res.end(await server.transformIndexHtml(req.url,'<!doctype html><html><head><meta name="viewport" content="width=device-width, initial-scale=1.0"></head><body><div id="root"></div><script type="module" src="/__codex-ui.tsx"></script></body></html>'));return}next()})}}],server:{host:'127.0.0.1',port:0,strictPort:false,hmr:false}});
 await server.listen();const base='http://127.0.0.1:'+server.httpServer.address().port;
 const browserName=process.env.CODEX_UI_BROWSER||'chromium';
 if(!['chromium','webkit'].includes(browserName))throw Error('Unknown CODEX_UI_BROWSER selection.');
 const browser=await playwright[browserName].launch({headless:true,...(process.env.PLAYWRIGHT_EXECUTABLE_PATH?{executablePath:process.env.PLAYWRIGHT_EXECUTABLE_PATH}:{}),...(browserName==='chromium'?{args:['--disable-gpu']}:{})}).catch(async error=>{await server.close();throw error;});
 const availableScenarios=['empty','new-project','populated','running','permission','error','split','code','git','skills','skills-learning','skills-saved','model-picker','model-effort','model-unavailable','model-claude','model-catalogue','model-medium','claude-login-signed-out','claude-login-waiting','claude-login-failed','claude-login-completed','appearance','appearance-transitions'];
 const scenarios=process.env.CODEX_UI_SCENARIOS?process.env.CODEX_UI_SCENARIOS.split(','):availableScenarios;
 if(!scenarios.length||scenarios.some(scenario=>!availableScenarios.includes(scenario)))throw Error('Unknown CODEX_UI_SCENARIOS selection.');
 const report={kind:'isolated-assembled-react-fixtures',browser:browserName,started:new Date().toISOString(),cases:[],interactions:[],modelInteractions:[],modelMotion:[],claudeLoginInteractions:[],appearanceCases:[],appearanceInteractions:[],appearanceTransitions:[],accessibility:[],pageErrors:[],passed:false};
 try {
  for(const viewport of [{width:1400,height:900},{width:900,height:640}])for(const scenario of scenarios.filter(value=>!['appearance','appearance-transitions'].includes(value))){
   const page=await browser.newPage({viewport});const item={scenario,viewport};report.cases.push(item);page.on('pageerror',error=>report.pageErrors.push({scenario,message:String(error)}));
   await page.goto(base+'/__codex-ui.html?scenario='+scenario,{waitUntil:'domcontentloaded',timeout:90000});
   await page.waitForSelector('.codex-workspace-header',{timeout:60000});
   await page.waitForSelector(scenario==='empty'?'.empty-conversation':'.dc-composer',{state:'attached',timeout:30000});
   if(scenario==='git'){await page.getByRole('button',{name:'View working diff for src/calculator.ts'}).click();await page.waitForSelector('.scm-diff');}
   if(scenario==='split'||scenario==='code'){
    await openCodeFile(page);
    await page.waitForSelector(scenario==='code'?'.integrated-workspace.iw-code':'.iw-split');
   }
   if(!['empty','new-project'].includes(scenario))await page.waitForFunction(()=>document.querySelector('.shell-conversation-heading strong')?.textContent==='Add a subtract function');
   if(scenario.startsWith('skills'))await prepareSkillsScenario(page,scenario);
   if(scenario.startsWith('model-'))await prepareModelScenario(page,scenario);
   if(scenario.startsWith('claude-login-'))await prepareClaudeLoginScenario(page,scenario);
   if(['permission'].includes(scenario))await page.getByRole('region',{name:'Tool permission'}).waitFor();
   if(scenario==='running')await page.getByRole('button',{name:/^Stop /}).waitFor();
   await page.waitForTimeout(300);
   item.screenshot=path.join(artifacts,scenario+'-'+viewport.width+'.png');await page.screenshot({path:item.screenshot});
   item.geometry=await shellGeometry(page);
   if(scenario.startsWith('skills'))item.skillsStyles=await verifySkillsStyles(page);
   if(scenario.startsWith('model-'))item.modelGeometry=await verifyModelPickerGeometry(page);
   item.alerts=await page.getByRole('alert').allTextContents();item.nativeCalls=await page.evaluate(()=>window.__fixtureCalls);item.providerStatusCalls=await page.evaluate(()=>window.__fixtureStatusCalls);
   if(scenario==='code'&&item.providerStatusCalls!==0)throw Error('Code-only title discovery unexpectedly probed provider status.');
   assertShellGeometry(item.geometry,viewport,scenario);
   await page.close();console.log('Captured',scenario,viewport.width);
  }
  if(scenarios.some(scenario=>scenario.startsWith('model-')))for(const viewport of [{width:1400,height:900},{width:900,height:640}]){await verifyModelInteractions(browser,base,report,artifacts,viewport);await verifyEffortMotion(browser,base,report,artifacts,viewport);}
  if(scenarios.some(scenario=>scenario.startsWith('claude-login-')))for(const viewport of [{width:1400,height:900},{width:900,height:640}])await verifyClaudeLoginInteractions(browser,base,report,artifacts,viewport);
  if(scenarios.includes('appearance')){
   for(const viewport of [{width:1400,height:900},{width:900,height:640}]){
    await verifyAppearanceScenes(browser,base,report,artifacts,viewport);
    if(process.env.CODEX_UI_APPEARANCE_INTERACTIONS!=='0')await verifyAppearanceInteractions(browser,base,report,artifacts,viewport);
   }
  }
  if(scenarios.includes('appearance-transitions'))await verifyAppearanceTransitions(browser,base,report,artifacts,{width:1400,height:900});
  if(scenarios.includes('populated')){
   for(const viewport of [{width:1400,height:900},{width:900,height:640}])await verifyInteractions(browser,base,report,artifacts,viewport);
   await verifyAccessibilityMedia(browser,base,report,artifacts);
  }
  report.passed=!report.pageErrors.length;
 }catch(error){report.error=error.stack;console.error(error)}finally{await fs.writeFile(path.join(artifacts,'report.json'),JSON.stringify(report,null,2));await browser.close();await server.close();console.log((report.passed?'PASS ':'FAIL ')+path.join(artifacts,'report.json'));if(!report.passed)process.exitCode=1}
})().catch(error=>{console.error(error);process.exitCode=1});
