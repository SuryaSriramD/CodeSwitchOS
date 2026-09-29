// Read-only check of the already-built theme assets under the unchanged Tauri CSP.
// No app entry point, IPC bridge, account, project, provider, or persistent profile.
const fs = require('node:fs/promises');
const path = require('node:path');
const http = require('node:http');
const crypto = require('node:crypto');
const pw = require('/Users/suryasriramduvvuri/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules/playwright');
const root = '/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const desktop = path.join(root, 'apps/desktop');
const dist = path.resolve(process.env.THEME_PROBE_DIST || path.join(desktop, 'dist'));
const output = path.resolve(process.env.THEME_PROBE_REPORT || '/tmp/codeswitch-production-theme-probe/before.json');
const sha = bytes => crypto.createHash('sha256').update(bytes).digest('hex');

(async () => {
 const conf = JSON.parse(await fs.readFile(path.join(desktop, 'src-tauri/tauri.conf.json'), 'utf8'));
 const csp = conf.app.security.csp;
 const names = await fs.readdir(path.join(dist, 'assets'));
 let mapping = {}, chunk = '', source;
 for (const name of names.filter(name => /^editor-services-.*\.js$/.test(name))) {
  const bytes = await fs.readFile(path.join(dist, 'assets', name)); const text = bytes.toString();
  const entries = [...text.matchAll(/[`"'](themes\/[^`"']+\.json)[`"'],new URL\([`"']([^`"']+)[`"']/g)];
  if (entries.length) { chunk = name; source = bytes; mapping = Object.fromEntries(entries.map(match => [match[1], match[2]])); break; }
 }
 if (!source) throw Error('Built-in theme registration was not found in the production editor-services chunk.');
 const cache = new Map(); const files = [];
 for (const [themePath, url] of Object.entries(mapping)) {
  if (!url.startsWith('/assets/')) continue;
  const target = path.resolve(dist, '.' + url);
  if (!target.startsWith(path.join(dist, 'assets') + path.sep)) throw Error('Out-of-scope built asset path.');
  const bytes = await fs.readFile(target); cache.set(url, bytes);
  files.push({ themePath, url, bytes: bytes.length, sha256: sha(bytes) });
 }
 const script = `const mapping=${JSON.stringify(mapping)};
 window.themeProbe={themes:[],violations:[]};
 addEventListener('securitypolicyviolation',e=>themeProbe.violations.push({directive:e.effectiveDirective,blocked:e.blockedURI.startsWith('data:')?'data:':e.blockedURI}));
 const safe=url=>url.startsWith('data:')?'data:application/json':url;
 async function load(name,chain,visited=new Set()){
  if(visited.has(name))throw Error('Theme include cycle'); visited.add(name);
  const url=mapping[name]; if(!url)throw Error('Missing registered include '+name);
  const record={name,url:safe(url)};chain.push(record);
  const response=await fetch(url);record.status=response.status;if(!response.ok)throw Error('Theme fetch failed '+response.status);
  const text=await response.text();const json=JSON.parse(text);record.bytes=new TextEncoder().encode(text).length;
  if(json.include){record.include=json.include;const resolved=new URL(json.include,'https://fixture.invalid/'+name).pathname.slice(1);await load(resolved,chain,visited);}
 }
 for(const name of ['themes/dark_modern.json','themes/light_modern.json']){
  const result={name,chain:[]};try{await load(name,result.chain);result.ok=true;}catch(error){result.ok=false;result.error=String(error);}themeProbe.themes.push(result);
 }
 await new Promise(resolve=>setTimeout(resolve,50));window.themeProbeComplete=true;`;
 const requests = [];
 const server = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://localhost').pathname;
  res.setHeader('Content-Security-Policy', csp);
  res.setHeader('Cache-Control', 'no-store');
  if (url === '/') {res.setHeader('Content-Type', 'text/html');res.end('<!doctype html><html><head><meta charset="utf-8"></head><body><script type="module" src="/probe.js"></script></body></html>');return;}
  if (url === '/probe.js') {res.setHeader('Content-Type', 'text/javascript');res.end(script);return;}
  if (cache.has(url)) {requests.push({url,status:200});res.setHeader('Content-Type', 'application/json');res.end(cache.get(url));return;}
  requests.push({url,status:404});res.statusCode=404;res.end('Not found');
 });
 await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
 const browser = await pw.webkit.launch({headless:true,executablePath:'/Users/suryasriramduvvuri/Library/Caches/ms-playwright/webkit-2359/pw_run.sh'});
 const report = {kind:'production-built-theme-csp',timestamp:new Date().toISOString(),dist,chunk,chunkSha256:sha(source),csp,cspSha256:sha(csp),browser:browser.version(),files,requests,passed:false};
 try {
  const page = await browser.newPage();
  await page.goto('http://127.0.0.1:'+server.address().port+'/',{waitUntil:'load'});
  await page.waitForFunction(()=>window.themeProbeComplete,null,{timeout:30000});
  report.result = await page.evaluate(()=>window.themeProbe);
  report.passed = report.result.themes.every(theme=>theme.ok) && report.result.violations.length===0;
 } catch (error) {report.error=String(error);}
 finally {await browser.close();await new Promise(resolve=>server.close(resolve));await fs.writeFile(output,JSON.stringify(report,null,2));}
 console.log(JSON.stringify({passed:report.passed,report:output,themes:report.result?.themes,violations:report.result?.violations},null,2));
 if(!report.passed)process.exitCode=1;
})().catch(error=>{console.error(error);process.exitCode=1;});
