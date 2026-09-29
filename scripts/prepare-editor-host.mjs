import { createRequire } from 'node:module';
import { readFile, writeFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

// This function is serialized into the trusted iframe, never into an extension.
// VS Code 37.1.0 sends complete binary RPC frames (including whole documents).
// RPC: 8 MiB/frame, 1024 frames/rolling second, 32 MiB/rolling second total across
// both directions. Healthy JSON activation measured 270 frames/second. Keep
// headroom for language startup while retaining the independent byte budget.
// Ordinary bootstrap/worker controls: 512 KiB/frame and 256/s.
// Verified extension assets have a separate native 8 MiB fetch limit.
export function createWorkerBoundary(env) {
  const { window, parentOrigin, hostId, sendError, Worker, MessageChannel, MessagePort, ArrayBuffer, URL, TextEncoder, now } = env;
  // Opaque custom-protocol origins serialize to "null", which is not a valid
  // postMessage targetOrigin. Only outbound addressing uses '*'; admission
  // still requires the exact parent Window and serialized event origin.
  const targetOrigin = parentOrigin === 'null' ? '*' : parentOrigin;
  const RPC_FRAME = 8 * 1024 * 1024, RPC_BYTES = 32 * 1024 * 1024;
  const CONTROL_FRAME = 512 * 1024, CONTROL_RATE = 256, RPC_RATE = 1024, MAX_CHILDREN = 32, MAX_PORTS = 32;
  const encoder = new TextEncoder();
  let stopped = false, failed = false, bootstrapped = false, initialized = false, worker, primary;
  const children = new Map(), ports = new Set(), urls = new Set();
  const rpcSamples = [], controlSamples = [];
  const closeTransferred = event => {
    const incoming = new Set(event?.ports ?? []);
    if (event?.data instanceof MessagePort) incoming.add(event.data);
    if (event?.data?.port instanceof MessagePort) incoming.add(event.data.port);
    for (const port of incoming) try { port.close(); } catch {}
  };
  const stop = () => {
    if (stopped) return;
    stopped = true;
    window.onmessage = null;
    for (const port of ports) {
      port.onmessage = null; port.onmessageerror = null;
      try { port.close(); } catch {}
    }
    ports.clear();
    if (worker) { worker.onmessage = null; worker.onerror = null; worker.terminate(); }
    for (const child of children.values()) { child.onmessage = null; child.onerror = null; child.terminate(); }
    children.clear();
    for (const url of urls) URL.revokeObjectURL(url);
    urls.clear(); rpcSamples.length = 0; controlSamples.length = 0;
  };
  const fail = message => {
    stop();
    if (!failed) {
      failed = true;
      sendError(new Error(`${message} Extension workers were stopped. Reload the app before enabling extensions or switching working copies.`));
    }
  };
  const rate = (samples, bytes, byteLimit, frameLimit) => {
    const time = now();
    while (samples.length && samples[0][0] <= time - 1000) samples.shift();
    if (samples.length >= frameLimit || samples.reduce((sum, item) => sum + item[1], 0) + bytes > byteLimit) throw Error('Extension message rate exceeded its safety limit.');
    samples.push([time, bytes]);
  };
  const control = (value, allowedPorts = new Set(), chargeRate = true) => {
    let bytes = 0, count = 0;
    const stack = [value], seen = new Set();
    const textBytes = text => {
      if (text.length > CONTROL_FRAME) throw Error('Extension control message exceeds 512 KiB.');
      return encoder.encode(text).byteLength;
    };
    while (stack.length) {
      if (++count > 32768) throw Error('Extension control message is too complex.');
      const item = stack.pop();
      if (typeof item === 'string') bytes += textBytes(item);
      else if (item == null || ['number', 'boolean', 'undefined'].includes(typeof item)) bytes += 8;
      else if (item instanceof MessagePort) { if (!allowedPorts.has(item)) throw Error('Unexpected extension message port.'); bytes += 8; }
      else if (item instanceof ArrayBuffer) bytes += item.byteLength;
      else if (typeof item === 'object') {
        if (seen.has(item)) throw Error('Cyclic extension control message.');
        seen.add(item);
        if (item instanceof Map) {
          if (item.size > MAX_PORTS) throw Error('Too many extension initialization ports.');
          for (const [key, entry] of item) stack.push(key, entry);
        } else {
          const keys = Object.keys(item);
          if (keys.length + stack.length > 32768) throw Error('Extension control message is too complex.');
          for (const key of keys) { bytes += textBytes(key); stack.push(item[key]); }
        }
      } else throw Error('Unsupported extension control message.');
      if (bytes > CONTROL_FRAME) throw Error('Extension control message exceeds 512 KiB.');
    }
    if (chargeRate) rate(controlSamples, bytes, 32 * 1024 * 1024, CONTROL_RATE);
  };
  const relay = target => event => {
    if (stopped) { closeTransferred(event); return; }
    try {
      if (!(event.data instanceof ArrayBuffer) || event.ports?.length) throw Error('Unexpected extension RPC frame or transferred port.');
      if (event.data.byteLength === 0 || event.data.byteLength > RPC_FRAME) throw Error('Extension RPC frame exceeds the 8 MiB limit or is empty.');
      rate(rpcSamples, event.data.byteLength, RPC_BYTES, RPC_RATE);
      target.postMessage(event.data, [event.data]);
    } catch (error) { closeTransferred(event); fail(error.message); }
  };
  const bindPrimary = port => {
    if (primary) throw Error('The extension host attempted to replace its RPC port.');
    primary = port;
    const channel = new MessageChannel();
    ports.add(port); ports.add(channel.port1); ports.add(channel.port2);
    port.onmessage = relay(channel.port1);
    channel.port1.onmessage = relay(port);
    port.onmessageerror = channel.port1.onmessageerror = () => fail('An extension RPC frame could not be decoded.');
    port.start(); channel.port1.start();
    // Only the replacement endpoint leaves this trusted iframe. The real
    // worker endpoint remains behind the limits for the entire host lifetime.
    window.parent.postMessage({ vscodeWebWorkerExtHostId: hostId, data: channel.port2 }, targetOrigin, [channel.port2]);
  };
  window.addEventListener('pagehide', stop, { once: true });
  window.addEventListener('message', event => {
    if (event.source !== window.parent || event.origin !== parentOrigin || event.data?.type !== 'codeswitch.stop-workers') return;
    try {
      if (typeof event.data.nonce !== 'string' || !event.data.nonce || event.data.nonce.length > 128 || event.ports?.length) throw Error('Invalid extension shutdown request.');
      // A trusted stop is out-of-band: traffic saturation must never prevent
      // shutting down. Its ordinary 512 KiB size/shape bound still applies.
      control(event.data, new Set(), false);
      stop();
      // Handler removal, all retained ports and tracked workers are fenced
      // before acknowledging. A queued bootstrap/control cannot revive them.
      window.parent.postMessage({ type: 'codeswitch.workers-stopped', nonce: event.data.nonce }, targetOrigin);
    } catch (error) { closeTransferred(event); fail(error.message); }
  });
  return {
    beginBootstrap(event) {
      if (stopped) { closeTransferred(event); return false; }
      if (event.source !== window.parent || event.origin !== parentOrigin || event.data?.type !== 'vscode.bootstrap.nls') return false;
      try {
        if (bootstrapped || event.ports?.length) throw Error('The extension worker bootstrap was repeated.');
        const data = event.data.data;
        if (!data || typeof data.workerUrl !== 'string' || !data.workerUrl || data.workerUrl.length > 8192 || !data.nls || typeof data.nls !== 'object') throw Error('Invalid extension worker bootstrap.');
        control(event.data); bootstrapped = true; return true;
      } catch (error) { closeTransferred(event); fail(error.message); return false; }
    },
    attachWorker(value) {
      if (stopped || worker) { value.terminate(); return false; }
      worker = value; return true;
    },
    trackUrl(url) { if (stopped) URL.revokeObjectURL(url); else urls.add(url); },
    onWorkerMessage(event) {
      if (stopped) { closeTransferred(event); if (event.data instanceof MessagePort) event.data.close(); return; }
      try {
        const data = event.data;
        if (data instanceof MessagePort) {
          if ((event.ports ?? []).length > 1 || (event.ports ?? []).some(port => port !== data)) throw Error('Unexpected primary extension ports.');
          bindPrimary(data); return;
        }
        if (data?.type === '_newWorker') {
          if (!(data.port instanceof MessagePort) || (event.ports ?? []).some(port => port !== data.port)) throw Error('Invalid nested extension worker port.');
          control(data, new Set([data.port]));
          if (typeof data.id !== 'string' || data.id !== data.url || data.id.length > 4096 || !data.url.startsWith('blob:') || children.has(data.id) || children.size >= MAX_CHILDREN) throw Error('Invalid or excessive nested extension workers.');
          const child = new Worker(data.url, data.options);
          children.set(data.id, child); urls.add(data.url);
          child.onerror = () => fail('A nested extension worker failed.');
          child.postMessage(data.port, [data.port]);
        } else if (data?.type === '_terminateWorker') {
          if (event.ports?.length) throw Error('Unexpected nested shutdown ports.');
          control(data);
          if (typeof data.id !== 'string' || data.id.length > 4096) throw Error('Invalid nested extension worker identity.');
          const child = children.get(data.id);
          if (child) { child.onmessage = null; child.onerror = null; child.terminate(); children.delete(data.id); URL.revokeObjectURL(data.id); urls.delete(data.id); }
        } else throw Error('Unexpected extension worker control message.');
      } catch (error) { closeTransferred(event); fail(error.message); }
    },
    onParentMessage(event) {
      if (stopped) { closeTransferred(event); return; }
      if (event.source !== window.parent || event.origin !== parentOrigin) return;
      try {
        if (!worker || !primary || initialized || event.data?.type !== 'vscode.init' || !(event.data.data instanceof Map)) throw Error('Invalid extension initialization message.');
        const values = [...event.data.data.values()];
        if (values.length > MAX_PORTS || values.some(port => !(port instanceof MessagePort)) || new Set(values).size !== values.length || (event.ports ?? []).length !== values.length || (event.ports ?? []).some(port => !values.includes(port))) throw Error('Invalid extension initialization ports.');
        control(event.data, new Set(values)); initialized = true;
        worker.postMessage(event.data, event.ports ?? []);
      } catch (error) { closeTransferred(event); fail(error.message); }
    },
    fail(error) { fail(error instanceof Error ? error.message : String(error)); },
  };
}

function replaceOnce(source, before, after) {
  if (!source.includes(before) || source.indexOf(before) !== source.lastIndexOf(before)) throw Error('Upstream worker bootstrap changed. Review the pinned integration.');
  return source.replace(before, after);
}
export function buildEditorHost(source) {
  let html = replaceOnce(source, "\tconst salt = searchParams.get('salt');", `\tconst salt = searchParams.get('salt');
    const codeswitchTargetOrigin = parentOrigin === 'null' ? '*' : parentOrigin;
    const codeswitch = (${createWorkerBoundary.toString()})({ window, parentOrigin, hostId: vscodeWebWorkerExtHostId, sendError, Worker, MessageChannel, MessagePort, ArrayBuffer, URL, TextEncoder, now: () => performance.now() });`);
  // Upstream error and bootstrap requests use '*'; restrict them to the
  // serialized parent origin unless that parent has an opaque origin.
  const parentSends = html.match(/\}, '\*'\);/g) ?? [];
  if (parentSends.length !== 2) throw Error('Upstream parent messaging changed.');
  html = html.replaceAll("}, '*');", '}, codeswitchTargetOrigin);');
  html = replaceOnce(html, "if (event.origin !== parentOrigin || event.data.type !== bootstrapNlsType)", "if (!codeswitch.beginBootstrap(event))");
  html = replaceOnce(html, 'const worker = new Worker(URL.createObjectURL(blob), { name, ...workerOptions });', 'const workerBlobUrl = URL.createObjectURL(blob);\n            codeswitch.trackUrl(workerBlobUrl);\n            const worker = new Worker(workerBlobUrl, { name, ...workerOptions });\n            if (!codeswitch.attachWorker(worker)) return;');
  const start = html.indexOf('\t\t\tconst nestedWorkers = new Map();');
  const end = html.indexOf('\n\t\t\tworker.onerror = (event) => {', start);
  if (start < 0 || end < 0) throw Error('Upstream worker message bridge changed.');
  html = html.slice(0, start) + '\t\t\tworker.onmessage = event => codeswitch.onWorkerMessage(event);\n' + html.slice(end);
  html = replaceOnce(html, 'sendError(event.error);', 'codeswitch.fail(event.error || new Error(event.message));');
  html = replaceOnce(html, `self.onmessage = (event) => {
\t\t\t\tif (event.origin !== parentOrigin) {
\t\t\t\t\treturn;
\t\t\t\t}
\t\t\t\tworker.postMessage(event.data, event.ports);
\t\t\t};`, 'self.onmessage = event => codeswitch.onParentMessage(event);');
  html = replaceOnce(html, 'sendError(err);', 'codeswitch.fail(err);');
  const script = html.match(/<script>([\s\S]*?)<\/script>/)?.[1];
  if (!script) throw Error('Missing trusted worker bootstrap.');
  const hash = createHash('sha256').update(script).digest('base64');
  const csp = `default-src 'none'; child-src 'self' blob:; script-src 'self' 'unsafe-eval' 'sha256-${hash}' blob:; connect-src 'self' blob:; object-src 'none'; base-uri 'none'`;
  const oldCsp = html.match(/<meta http-equiv="Content-Security-Policy" content="[\s\S]*?"\/>/)?.[0];
  if (!oldCsp) throw Error('Upstream worker CSP changed.');
  html = replaceOnce(html, oldCsp, `<meta http-equiv="Content-Security-Policy" content="${csp}"/>`);
  return { html: '<!-- Generated from Monaco VS Code API 37.1.0 (MIT); bounded local worker bridge. See scripts/prepare-editor-host.mjs. -->\n' + html, csp };
}
export async function prepareEditorHost() {
  const require = createRequire(new URL('../apps/desktop/package.json', import.meta.url));
  const entry = require.resolve('@codingame/monaco-vscode-extensions-service-override');
  const source = await readFile(new URL('./vscode/src/vs/workbench/services/extensions/worker/webWorkerExtensionHostIframe.html', pathToFileURL(entry)), 'utf8');
  const { html, csp } = buildEditorHost(source);
  await writeFile(new URL('../apps/desktop/public/editor-extension-host.html', import.meta.url), html);
  await writeFile(new URL('../apps/desktop/public/editor-extension-host.csp', import.meta.url), csp);
}
if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) await prepareEditorHost();
