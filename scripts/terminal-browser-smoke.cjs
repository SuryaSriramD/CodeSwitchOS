#!/usr/bin/env node
// Actual xterm + workbench CSS in an isolated browser with fixture-only IPC.
// No installed app, native shell, provider, authentication or user project access.
// PLAYWRIGHT_MODULE_PATH=/path/to/playwright-core PLAYWRIGHT_EXECUTABLE_PATH=/path/to/browser node scripts/terminal-browser-smoke.cjs
const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const { pathToFileURL } = require('node:url');
const root = path.resolve(__dirname, '..'), desktop = path.join(root, 'apps/desktop');
const sourcePaths = ['scripts/terminal-browser-smoke.cjs', 'apps/desktop/src/features/ide/TerminalPane.tsx', 'apps/desktop/src/features/ide/IdeWorkbench.tsx', 'apps/desktop/src/features/ide/ide.css', 'apps/desktop/src/features/ide/TerminalSessionDetails.tsx', 'apps/desktop/src/features/ide/ProcessHistoryPanel.tsx', 'apps/desktop/src/styles.css', 'apps/desktop/src/conversation-shell.css', 'apps/desktop/src/workspace-ui.css', 'apps/desktop/src/codex-shell.css', 'apps/desktop/src/appearance.css', 'pnpm-lock.yaml'];
const source = `
import React, {useState} from 'react';
import {createRoot} from 'react-dom/client';
import {IdeWorkbench} from '/src/features/ide/IdeWorkbench.tsx';
import '/src/styles.css'; import '/src/conversation-shell.css'; import '/src/workspace-ui.css'; import '/src/codex-shell.css'; import '/src/appearance.css';
const session={projectId:'fixture-project',sessionId:'fixture-original-terminal',rootPath:'/fixture',phase:'running',nextSequence:0,reset:false,message:'Fixture metadata is retained. No native process is running.',output:Array.from({length:30},(_,i)=>'Fixture output line '+(i+1)+'\\r\\n').join('')+'fixture % ',evidence:{persistence:'retained',pendingObservations:0,requestId:'11111111-1111-4111-8111-111111111111',processRunId:'22222222-2222-4222-8222-222222222222'}};
window.fixture={resizes:[],errors:[],writes:[]};
const workspace={scopeKey:'fixture',projectId:'fixture-project',projectRevision:1,activeDocument:null,documents:[],recoverableDrafts:[],recovery:{error:null},workingCopy:null,terminalVisible:true,terminal:session,terminalOwnsProject:true,terminalError:'Retained fixture diagnostic: permission review is still required.',
 processHistory:{available:true,view:{loading:false,error:null,loaded:true,entries:[],hasMore:false},loadMore:async()=>{}},
 api:{available:true,readTerminal:async()=>({...session,output:''}),writeTerminal:async request=>{window.fixture.writes.push(request)},resizeTerminal:async request=>{window.fixture.resizes.push(request);if(request.rows<2||request.rows>300||request.cols<10||request.cols>500)throw Error('Terminal size is out of range')}},
 updateTerminal:()=>{},reportTerminalError:error=>window.fixture.errors.push(String(error)),refreshActiveFile:async()=>{},setTerminalVisible:()=>{},stopTerminal:()=>{throw Error('This fixture must not dispatch Stop')}
};
function Fixture(){const [state,setState]=useState({width:480,height:620,visible:true});window.fixture.set=setState;return <div id="fixture-workbench" className="reference-ui workspace-ui" style={{width:state.width,height:state.height,minHeight:0,maxHeight:state.height,overflow:"hidden",display:state.visible?'block':'none'}}><IdeWorkbench workspace={workspace} visible={state.visible}/></div>}
createRoot(document.getElementById('root')).render(<Fixture/>);
`;
(async () => {
 const artifacts = await fs.mkdtemp(path.join(os.tmpdir(), 'codeswitch-terminal-layout-'));
 console.log('Evidence: '+artifacts);
 const report={qualification:'Headless browser fixture using actual xterm/workbench source and synthetic IPC. Installed Tauri/Wry and native PTY acceptance remain separate.',started:new Date().toISOString(),cases:[],errors:[]};
 let browser,server;
 const hashes=async()=>Object.fromEntries(await Promise.all(sourcePaths.map(async p=>[p,createHash('sha256').update(await fs.readFile(path.join(root,p))).digest('hex')])));
 const deadline=setTimeout(()=>{report.deadlineExceeded=true;void browser?.close();void server?.close();},180000);
 try {
  report.sourceBefore=await hashes();
  const playwright=require(process.env.PLAYWRIGHT_MODULE_PATH||'playwright');
  const {createServer}=await import(pathToFileURL(path.join(desktop,'node_modules/vite/dist/node/index.js')).href);
  const id=path.join(desktop,'__terminal-layout-fixture.tsx');
  server=await createServer({root:desktop,configFile:path.join(desktop,'vite.config.ts'),cacheDir:path.join(artifacts,'vite-cache'),plugins:[{name:'terminal-layout-fixture',resolveId(value){if(value==='/__terminal-layout.tsx')return id},load(value){if(value===id)return source},configureServer(server){server.middlewares.use(async(req,res,next)=>{if(req.url==='/__terminal-layout.html'){res.setHeader('Content-Type','text/html');res.end(await server.transformIndexHtml(req.url,'<!doctype html><html><body><div id="root"></div><script type="module" src="/__terminal-layout.tsx"></script></body></html>'));return}next()})}}],server:{host:'127.0.0.1',port:0,hmr:false}});
  await server.listen(); const base='http://127.0.0.1:'+server.httpServer.address().port;
  report.browserExecutable=process.env.PLAYWRIGHT_EXECUTABLE_PATH||playwright.chromium.executablePath();
  browser=await playwright.chromium.launch({headless:true,executablePath:report.browserExecutable,args:['--disable-gpu']});
  report.browserVersion=browser.version(); const page=await browser.newPage({viewport:{width:1100,height:820}});
  page.on('pageerror',error=>report.errors.push(String(error)));
  await page.goto(base+'/__terminal-layout.html');
  await page.waitForFunction(()=>window.fixture?.resizes.length>0);
  const geometry=()=>page.evaluate(()=>{
    const panel=document.querySelector('.ide-terminal-panel'),canvas=document.querySelector('.ide-terminal-canvas'),context=document.querySelector('.ide-terminal-context'),container=document.querySelector('#fixture-workbench');
    return {containerWidth:container.getBoundingClientRect().width,containerHeight:container.getBoundingClientRect().height,panelBottom:panel.getBoundingClientRect().bottom,containerBottom:container.getBoundingClientRect().bottom,panelHeight:panel.getBoundingClientRect().height,canvasHeight:canvas.getBoundingClientRect().height,contextHeight:context.clientHeight,contextScrollHeight:context.scrollHeight,lastResize:window.fixture.resizes.at(-1),errors:[...window.fixture.errors]};
  });
  for(const [name,width,height] of [['split',480,620],['narrow-short',360,440]]){
    const previous=await geometry(),previousCalls=await page.evaluate(()=>window.fixture.resizes.length);
    await page.evaluate(state=>window.fixture.set(state),{width,height,visible:true});
    await page.waitForFunction(({width,height})=>{const box=document.querySelector('#fixture-workbench').getBoundingClientRect();return box.width===width&&box.height===height},{width,height});
    if(previous.containerWidth!==width)await page.waitForFunction(count=>window.fixture.resizes.length>count,previousCalls);
    await page.waitForFunction(()=>{const canvas=document.querySelector('.ide-terminal-canvas');return canvas.clientHeight>=120&&window.fixture.resizes.at(-1)?.rows>=8});
    const measured=await geometry();assert.equal(measured.containerWidth,width);assert.equal(measured.containerHeight,height);assert(measured.panelBottom<=measured.containerBottom); assert(measured.canvasHeight>=120);assert(measured.lastResize.rows>=8);assert.equal(measured.lastResize.sessionId,'fixture-original-terminal');assert.deepEqual(measured.errors,[]);
    report.cases.push({name,...measured});
  }
  const before=await geometry();
  await page.getByText('Retained process history',{exact:true}).click();
  const context=page.getByRole('region',{name:'Terminal status and history'});await context.focus();await page.keyboard.press('End');
  await page.waitForFunction(()=>document.querySelector('.ide-terminal-context').scrollTop>0);
  const expanded=await geometry();assert(expanded.contextScrollHeight>expanded.contextHeight);assert(Math.abs(expanded.canvasHeight-before.canvasHeight)<1);assert(expanded.lastResize.rows>=8);
  report.cases.push({name:'expanded-history',...expanded});
  await page.screenshot({path:path.join(artifacts,'terminal-expanded.png')});
  await page.evaluate(()=>window.fixture.set({width:360,height:440,visible:false}));
  await page.waitForFunction(()=>document.querySelector('.ide-terminal-canvas').clientHeight===0);
  const hiddenCount=await page.evaluate(()=>window.fixture.resizes.length);
  await page.evaluate(()=>window.fixture.set({width:480,height:620,visible:true}));
  await page.waitForFunction(previous=>window.fixture.resizes.length>previous,hiddenCount);
  const restored=await geometry();assert(restored.lastResize.rows>=8);assert.deepEqual(restored.errors,[]);
  report.cases.push({name:'hidden-reopened',...restored});
  report.resizes=await page.evaluate(()=>window.fixture.resizes);assert(report.resizes.every(s=>Number.isInteger(s.rows)&&s.rows>=2&&s.rows<=300&&Number.isInteger(s.cols)&&s.cols>=10&&s.cols<=500));
  assert.deepEqual(await page.evaluate(()=>window.fixture.writes),[]);assert.deepEqual(report.errors,[]);
  await page.screenshot({path:path.join(artifacts,'terminal-restored.png')});
  report.sourceAfter=await hashes();assert.deepEqual(report.sourceBefore,report.sourceAfter);report.passed=true;
 } catch(error){report.error=error.stack||String(error);process.exitCode=1;console.error(report.error)}
 finally {clearTimeout(deadline);await browser?.close();await server?.close();await fs.writeFile(path.join(artifacts,'report.json'),JSON.stringify(report,null,2));console.log(JSON.stringify({passed:report.passed||false,cases:report.cases.length,artifacts}));}
})();
