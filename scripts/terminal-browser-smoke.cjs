#!/usr/bin/env node
// Actual xterm + workbench CSS in an isolated browser with fixture-only IPC.
// No installed app, native shell, provider, authentication or user project access.
// PLAYWRIGHT_MODULE_PATH=/path/to/playwright-core PLAYWRIGHT_EXECUTABLE_PATH=/path/to/browser
// PLAYWRIGHT_BROWSER=chromium|webkit node scripts/terminal-browser-smoke.cjs
const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const { pathToFileURL } = require('node:url');
const root = path.resolve(__dirname, '..'), desktop = path.join(root, 'apps/desktop');
const engine = process.env.PLAYWRIGHT_BROWSER || 'chromium';
if (!['chromium', 'webkit'].includes(engine)) throw Error('Choose chromium or webkit.');
const sourcePaths = ['scripts/terminal-browser-smoke.cjs', 'apps/desktop/src/features/ide/TerminalPane.tsx', 'apps/desktop/src/features/ide/IdeWorkbench.tsx', 'apps/desktop/src/features/ide/ide.css', 'apps/desktop/src/features/ide/TerminalSessionDetails.tsx', 'apps/desktop/src/features/ide/ProcessHistoryPanel.tsx', 'apps/desktop/src/IntegratedWorkspace.tsx', 'apps/desktop/src/IntegratedWorkspace.css', 'apps/desktop/src/styles.css', 'apps/desktop/src/conversation-shell.css', 'apps/desktop/src/workspace-ui.css', 'apps/desktop/src/codex-shell.css', 'apps/desktop/src/appearance.css', 'pnpm-lock.yaml'];
const source = `
import React, {useState} from 'react';
import {createRoot} from 'react-dom/client';
import {IdeWorkbench} from '/src/features/ide/IdeWorkbench.tsx';
import {IntegratedWorkspace} from '/src/IntegratedWorkspace.tsx';
import '/src/styles.css'; import '/src/conversation-shell.css'; import '/src/workspace-ui.css'; import '/src/codex-shell.css'; import '/src/appearance.css';
const session={projectId:'fixture-project',sessionId:'fixture-original-terminal',rootPath:'/fixture',phase:'running',nextSequence:0,reset:false,message:'Fixture metadata is retained. No native process is running.',output:Array.from({length:30},(_,i)=>'Fixture output line '+(i+1)+'\\r\\n').join('')+'fixture % ',evidence:{persistence:'retained',pendingObservations:0,requestId:'11111111-1111-4111-8111-111111111111',processRunId:'22222222-2222-4222-8222-222222222222'}};
const chunks=[];
const original={projectId:session.projectId,sessionId:session.sessionId};
const assertOriginal=request=>{if(request.projectId!==original.projectId||request.sessionId!==original.sessionId)throw Error('Wrong fixture terminal identity')};
window.fixture={resizes:[],errors:[],writes:[],reads:[],forbidden:[],phase:'running',sequence:0,
 emit:output=>{if(chunks.length>=32||typeof output!=='string'||output.length>4096)throw Error('Fixture output bound exceeded');chunks.push({sequence:++window.fixture.sequence,output});return window.fixture.sequence}
};
const forbidden=operation=>{window.fixture.forbidden.push(operation);throw Error('Fixture must not dispatch '+operation)};
const workspace={scopeKey:'fixture',projectId:'fixture-project',projectRevision:1,activeDocument:null,documents:[],recoverableDrafts:[],recovery:{error:null},workingCopy:null,terminalVisible:true,terminal:session,terminalOwnsProject:true,terminalError:'Retained fixture diagnostic: permission review is still required.',
 processHistory:{available:true,view:{loading:false,error:null,loaded:true,entries:[],hasMore:false},loadMore:async()=>{}},
 api:{available:true,startTerminal:async()=>forbidden('start'),recoverTerminalRequest:async()=>forbidden('recover'),stopTerminal:async()=>forbidden('stop'),
 readTerminal:async request=>{assertOriginal(request);if(window.fixture.reads.length>=2048||!Number.isSafeInteger(request.afterSequence)||request.afterSequence<0||request.afterSequence>window.fixture.sequence)throw Error('Invalid fixture output cursor');window.fixture.reads.push(request);return {...session,phase:window.fixture.phase,nextSequence:window.fixture.sequence,output:chunks.filter(chunk=>chunk.sequence>request.afterSequence).map(chunk=>chunk.output).join('')}},
 writeTerminal:async request=>{assertOriginal(request);if(window.fixture.writes.length>=256||typeof request.data!=='string'||request.data.length>4096)throw Error('Fixture input bound exceeded');window.fixture.writes.push(request)},
 resizeTerminal:async request=>{assertOriginal(request);window.fixture.resizes.push(request);if(request.rows<2||request.rows>300||request.cols<10||request.cols>500)throw Error('Terminal size is out of range')}},
 updateTerminal:()=>{},reportTerminalError:error=>window.fixture.errors.push(String(error)),refreshActiveFile:async()=>{},setTerminalVisible:()=>{},stopTerminal:()=>forbidden('Stop control'),startTerminal:()=>forbidden('Start control')
};
function Fixture(){const [state,setState]=useState({width:480,height:620,visible:true});window.fixture.set=setState;return <div className="app-shell workspace-ui codex-shell native-macos chat-active sidebar-closed" style={{width:state.width+52,height:state.height+50,minHeight:0,maxHeight:state.height+50,visibility:state.visible?'visible':'hidden'}}>
 <div id="fixture-workbench" className="workspace-shell" style={{display:state.visible?undefined:'none'}}><main className="main-content"><div className="conversation-route"><IntegratedWorkspace layout="code" codePercent={55} onLayout={()=>forbidden('layout change')} onResize={()=>forbidden('split resize')} conversation={null} code={<div className="code-workspace-content"><IdeWorkbench workspace={workspace} visible={state.visible}/></div>}/></div></main></div>
 </div>}
createRoot(document.getElementById('root')).render(<Fixture/>);
`;
(async () => {
 const artifacts = await fs.mkdtemp(path.join(os.tmpdir(), `codeswitch-terminal-${engine}-`));
 console.log('Evidence: '+artifacts);
 const report={schema:2,engine,qualification:'Isolated browser fixture using actual xterm, full app-shell ancestors, synthetic IPC and a constructed clipboard event. Keyboard events use browser automation; no OS clipboard or CUA accessibility-input claim. Installed Tauri/Wry, native PTY and shell acceptance remain separate.',started:new Date().toISOString(),cases:[],errors:[]};
 let browser,server,page;
 const hashes=async()=>Object.fromEntries(await Promise.all(sourcePaths.map(async p=>[p,createHash('sha256').update(await fs.readFile(path.join(root,p))).digest('hex')])));
 const deadline=setTimeout(()=>{report.deadlineExceeded=true;void browser?.close();void server?.close();},180000);
 try {
  report.sourceBefore=await hashes();
  const module=process.env.PLAYWRIGHT_MODULE_PATH||'playwright';
  const playwright=require(module);report.runtime={node:process.version,playwrightModule:module,playwrightVersion:JSON.parse(await fs.readFile(require.resolve(module+'/package.json'),'utf8')).version};
  const {createServer}=await import(pathToFileURL(path.join(desktop,'node_modules/vite/dist/node/index.js')).href);
  const id=path.join(desktop,'__terminal-layout-fixture.tsx');
  server=await createServer({root:desktop,configFile:path.join(desktop,'vite.config.ts'),cacheDir:path.join(artifacts,'vite-cache'),plugins:[{name:'terminal-layout-fixture',resolveId(value){if(value==='/__terminal-layout.tsx')return id},load(value){if(value===id)return source},configureServer(server){server.middlewares.use(async(req,res,next)=>{if(req.url==='/__terminal-layout.html'){res.setHeader('Content-Type','text/html');res.end(await server.transformIndexHtml(req.url,'<!doctype html><html><body><div id="root"></div><script type="module" src="/__terminal-layout.tsx"></script></body></html>'));return}next()})}}],server:{host:'127.0.0.1',port:0,hmr:false}});
  await server.listen(); const base='http://127.0.0.1:'+server.httpServer.address().port;
  report.browserExecutable=process.env.PLAYWRIGHT_EXECUTABLE_PATH||playwright[engine].executablePath();
  browser=await playwright[engine].launch({headless:true,executablePath:report.browserExecutable,...(engine==='chromium'?{args:['--disable-gpu']}: {})});
  report.browserVersion=browser.version(); page=await browser.newPage({viewport:{width:1100,height:820}});
  page.setDefaultTimeout(15000);
  page.on('pageerror',error=>report.errors.push(String(error)));
  await page.goto(base+'/__terminal-layout.html');
  await page.waitForFunction(()=>window.fixture?.resizes.length>0);
  const geometry=()=>page.evaluate(()=>{
    const panel=document.querySelector('.ide-terminal-panel'),canvas=document.querySelector('.ide-terminal-canvas'),context=document.querySelector('.ide-terminal-context'),container=document.querySelector('#fixture-workbench');
    return {containerWidth:container.getBoundingClientRect().width,containerHeight:container.getBoundingClientRect().height,panelBottom:panel.getBoundingClientRect().bottom,containerBottom:container.getBoundingClientRect().bottom,panelHeight:panel.getBoundingClientRect().height,canvasHeight:canvas.getBoundingClientRect().height,contextHeight:context.clientHeight,contextScrollHeight:context.scrollHeight,lastResize:window.fixture.resizes.at(-1),errors:[...window.fixture.errors]};
  });
  for(const [name,width,height] of [['wide-pane',480,620],['narrow-short',360,440]]){
    const previous=await geometry(),previousCalls=await page.evaluate(()=>window.fixture.resizes.length);
    await page.evaluate(state=>window.fixture.set(state),{width,height,visible:true});
    await page.waitForFunction(({width,height})=>{const box=document.querySelector('#fixture-workbench').getBoundingClientRect();return box.width===width&&box.height===height},{width,height});
    if(previous.containerWidth!==width)await page.waitForFunction(count=>window.fixture.resizes.length>count,previousCalls);
    await page.waitForFunction(()=>{const canvas=document.querySelector('.ide-terminal-canvas');return canvas.clientHeight>=120&&window.fixture.resizes.at(-1)?.rows>=8});
    const measured=await geometry();assert.equal(measured.containerWidth,width);assert.equal(measured.containerHeight,height);assert(measured.panelBottom<=measured.containerBottom); assert(measured.canvasHeight>=120);assert(measured.lastResize.rows>=8);assert.equal(measured.lastResize.sessionId,'fixture-original-terminal');assert.deepEqual(measured.errors,[]);
    report.cases.push({name,...measured});
  }
  // Exercise public browser input through the real xterm listener. The fixture
  // never echoes writes: output must arrive independently through readTerminal.
  const scope={projectId:'fixture-project',sessionId:'fixture-original-terminal'};
  const writes=()=>page.evaluate(()=>window.fixture.writes);
  const writeBytes=()=>page.evaluate(()=>window.fixture.writes.map(request=>request.data).join(''));
  const expectBytes=async expected=>{
    await page.waitForFunction(expected=>window.fixture.writes.map(request=>request.data).join('')===expected,expected);
    const observed=await writes();assert.equal(observed.map(request=>request.data).join(''),expected);
    for(const request of observed)assert.deepEqual({projectId:request.projectId,sessionId:request.sessionId},scope);
    return observed;
  };
  // The DOM renderer may append one explicit blank cursor cell. Preserve every
  // non-cursor glyph; never trim away missing or mismatched output.
  const rendered=async text=>{
    await page.waitForFunction(text=>[...document.querySelectorAll('.xterm-rows > div')].some(row=>row.textContent===text||row.textContent===text+' '&&row.lastElementChild?.matches('.xterm-cursor')&&row.lastElementChild.textContent===' '),text);
    const observation=await page.evaluate(text=>{
      const canvas=document.querySelector('.ide-terminal-canvas'),row=[...document.querySelectorAll('.xterm-rows > div')].find(row=>row.textContent===text||row.textContent===text+' '&&row.lastElementChild?.matches('.xterm-cursor')&&row.lastElementChild.textContent===' ');
      const box=canvas.getBoundingClientRect(),range=document.createRange();range.selectNodeContents(row);const glyphs=range.getBoundingClientRect(),style=getComputedStyle(row);
      return {text:row.textContent,visible:style.visibility!=='hidden'&&style.display!=='none'&&Number(style.opacity)>0,
        withinViewport:glyphs.width>0&&glyphs.height>0&&glyphs.left>=box.left-1&&glyphs.right<=box.right+1&&glyphs.top>=box.top-1&&glyphs.bottom<=box.bottom+1,
        readOnly:document.querySelector('.xterm-helper-textarea').readOnly};
    },text);
    assert.equal(observation.visible,true);assert.equal(observation.withinViewport,true);return observation;
  };
  const emit=output=>page.evaluate(output=>window.fixture.emit(output),output);
  const paste=async text=>page.locator('.xterm-helper-textarea').evaluate((element,text)=>{
    const data=new DataTransfer();data.setData('text/plain',text);
    element.dispatchEvent(new ClipboardEvent('paste',{clipboardData:data,bubbles:true,cancelable:true}));
  },text);
  await page.locator('.xterm-screen').click({position:{x:10,y:10}});
  assert.equal(await page.locator('.xterm-helper-textarea').evaluate(element=>document.activeElement===element&&!element.readOnly),true);
  let expected='key-marker';await page.keyboard.type(expected);await page.keyboard.press('Enter');await page.keyboard.press('ArrowUp');await page.keyboard.press('ArrowDown');expected+='\r\x1b[A\x1b[B';
  report.cases.push({name:'keyboard-exact-original-input',writes:await expectBytes(expected)});
  assert.equal(await page.locator('.xterm-rows').innerText().then(text=>text.includes('key-marker')),false,'Input alone must not manufacture a PTY echo');
  await emit('\x1b[2J\x1b[HOUTPUT-FIRST');
  const first=await rendered('OUTPUT-FIRST');
  await emit('\r\nOUTPUT-SECOND');const second=await rendered('OUTPUT-SECOND');await rendered('OUTPUT-FIRST');
  report.cases.push({name:'incremental-rendered-output',first,second});
  // Enable bracketed paste via the output parser, then prove the paste bytes
  // and newline normalization, independently of generic textarea assignment.
  await emit('\x1b[?2004h\r\nPASTE-READY');await rendered('PASTE-READY');
  await paste('paste-marker α\nsecond-line');expected+='\x1b[200~paste-marker α\rsecond-line\x1b[201~';
  report.cases.push({name:'clipboard-event-exact-original-input',writes:await expectBytes(expected)});
  await page.locator('.xterm-helper-textarea').evaluate(element=>{element.value='VALUE-ONLY-NOT-INPUT';element.dispatchEvent(new Event('input',{bubbles:true}));});
  await page.keyboard.press('Enter');expected+='\r';
  report.cases.push({name:'generic-value-is-not-terminal-input',writes:await expectBytes(expected)});
  await page.screenshot({path:path.join(artifacts,'terminal-input-output.png')});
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
  assert.equal(await writeBytes(),expected,'Layout changes must not replay input');
  await emit('\r\nAFTER-REOPEN');report.cases.push({name:'incremental-output-after-reopen',...await rendered('AFTER-REOPEN')});
  // A terminal final phase must disable input without converting retained text
  // into a new command or granting a new terminal session.
  await page.evaluate(()=>{window.fixture.phase='exited';window.fixture.emit('\r\nFINAL-OUTPUT');});
  await page.waitForFunction(()=>document.querySelector('.xterm-helper-textarea').readOnly);
  const final=await rendered('FINAL-OUTPUT');await page.locator('.xterm-screen').click({position:{x:10,y:10}});
  await page.keyboard.type('forbidden-after-exit');await paste('forbidden-paste');await page.keyboard.press('Enter');
  assert.equal(await writeBytes(),expected);report.cases.push({name:'final-phase-disables-input',...final});
  report.writes=await writes();report.reads=await page.evaluate(()=>window.fixture.reads);
  assert(report.reads.length>2);for(const [index,request]of report.reads.entries()){
    assert.deepEqual({projectId:request.projectId,sessionId:request.sessionId},scope);
    if(index)assert(request.afterSequence>=report.reads[index-1].afterSequence,'Original output cursor must not rewind');
  }
  report.forbidden=await page.evaluate(()=>window.fixture.forbidden);report.fixtureErrors=await page.evaluate(()=>window.fixture.errors);
  assert.deepEqual(report.forbidden,[]);assert.deepEqual(report.fixtureErrors,[]);assert.deepEqual(report.errors,[]);
  await page.screenshot({path:path.join(artifacts,'terminal-restored.png')});
  report.sourceAfter=await hashes();assert.deepEqual(report.sourceBefore,report.sourceAfter);report.passed=true;
 } catch(error){report.error=error.stack||String(error);process.exitCode=1;console.error(report.error);
  if(page){try{report.failureObservation=await page.evaluate(()=>({rows:[...document.querySelectorAll('.xterm-rows > div')].map(row=>row.textContent),screen:document.querySelector('.xterm-screen')?.innerHTML.slice(0,8192),fixture:window.fixture,active:document.activeElement?.className}));await page.screenshot({path:path.join(artifacts,'terminal-failure.png')});}catch(captureError){report.captureError=String(captureError)}}
 }
 finally {clearTimeout(deadline);await browser?.close();await server?.close();await fs.writeFile(path.join(artifacts,'report.json'),JSON.stringify(report,null,2));console.log(JSON.stringify({passed:report.passed||false,cases:report.cases.length,artifacts}));}
})();
