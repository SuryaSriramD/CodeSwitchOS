import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { createRequire } from 'node:module';
import { readFile } from 'node:fs/promises';
import { pathToFileURL } from 'node:url';
import { Script } from 'node:vm';
import { MessageChannel as RealChannel, MessagePort as RealPort } from 'node:worker_threads';
import { once } from 'node:events';
import { buildEditorHost, createWorkerBoundary } from './prepare-editor-host.mjs';

const MIB = 1024 * 1024;
function fixture(parentOrigin = 'https://app.test') {
  const workers = [], channels = [], posts = [], errors = [], revoked = [], listeners = new Map();
  let time = 0;
  class Port {
    closed = false; started = false; onmessage = null; onmessageerror = null; sent = [];
    postMessage(data, transfer) { if (this.closed) throw Error('closed port'); this.sent.push({ data, transfer }); }
    start() { this.started = true; }
    close() { this.closed = true; }
    deliver(data, ports = []) { this.onmessage?.({ data, ports }); }
  }
  class Channel {
    port1 = new Port(); port2 = new Port();
    constructor() { channels.push(this); }
  }
  class Worker {
    stopped = false; sent = []; onmessage = null; onerror = null;
    constructor(url, options) { this.url = url; this.options = options; workers.push(this); }
    terminate() { this.stopped = true; }
    postMessage(data, transfer) { this.sent.push({ data, transfer }); }
  }
  const parent = { postMessage(data, origin, transfer) { posts.push({ data, origin, transfer, allStopped: workers.every(worker => worker.stopped), portsClosed: channels.every(channel => channel.port1.closed && channel.port2.closed) }); } };
  const window = { parent, onmessage: null, addEventListener(type, callback) { const values = listeners.get(type) ?? []; values.push(callback); listeners.set(type, values); } };
  const boundary = createWorkerBoundary({ window, parentOrigin, hostId: 'host-one', sendError: error => errors.push(error.message), Worker, MessageChannel: Channel, MessagePort: Port, ArrayBuffer, URL: { revokeObjectURL: url => revoked.push(url) }, TextEncoder, now: () => time });
  const event = data => ({ data, origin: parentOrigin, source: parent, ports: [] });
  const start = () => {
    assert.equal(boundary.beginBootstrap(event({ type: 'vscode.bootstrap.nls', data: { workerUrl: 'https://app.test/worker.js', nls: {} } })), true);
    const worker = new Worker('blob:https://app.test/main');
    boundary.trackUrl(worker.url); assert.equal(boundary.attachWorker(worker), true);
    worker.onmessage = message => boundary.onWorkerMessage(message);
    return worker;
  };
  const primary = () => {
    const worker = start(), port = new Port();
    boundary.onWorkerMessage({ data: port, ports: [port] });
    return { worker, port, relay: channels[0].port1, outward: channels[0].port2 };
  };
  const stop = () => { for (const callback of listeners.get('message') ?? []) callback(event({ type: 'codeswitch.stop-workers', nonce: 'stop-once' })); };
  return { boundary, event, start, primary, stop, Port, Worker, workers, channels, posts, errors, revoked, listeners, window, advance: value => { time += value; } };
}

test('primary RPC retains the real port and relays unchanged buffers with transfer lists', () => {
  const f = fixture(), { port, relay, outward } = f.primary();
  assert.equal(f.posts[0].data.data, outward);
  assert.notEqual(f.posts[0].data.data, port);
  assert.deepEqual(f.posts[0].transfer, [outward]);
  assert.ok(port.started && relay.started);
  for (const [source, target, bytes] of [[port, relay, new Uint8Array([2]).buffer], [relay, port, new TextEncoder().encode('{"initData":true}').buffer], [port, relay, new Uint8Array([1]).buffer]]) {
    source.deliver(bytes); assert.equal(target.sent.at(-1).data, bytes); assert.deepEqual(target.sent.at(-1).transfer, [bytes]);
  }
  assert.equal(f.errors.length, 0);
});
test('opaque parent origins normalize outbound addressing without weakening admission', () => {
  const f = fixture('null');
  const bootstrap = f.event({ type: 'vscode.bootstrap.nls', data: { workerUrl: 'tauri://localhost/worker.js', nls: {} } });
  assert.equal(f.boundary.beginBootstrap({ ...bootstrap, origin: 'https://foreign.test' }), false);
  assert.equal(f.boundary.beginBootstrap({ ...bootstrap, source: {} }), false);
  const { worker } = f.primary();
  assert.equal(f.posts[0].origin, '*');
  for (const listener of f.listeners.get('message')) listener({ ...f.event({ type: 'codeswitch.stop-workers', nonce: 'wrong-origin' }), origin: 'https://foreign.test' });
  assert.equal(worker.stopped, false);
  f.stop(); assert.equal(f.posts.at(-1).origin, '*'); assert.equal(worker.stopped, true);
  const ordinary = fixture(); ordinary.primary(); ordinary.stop();
  assert.ok(ordinary.posts.every(post => post.origin === 'https://app.test'));
});
test('RPC permits a full 8 MiB frame, then fails closed on an oversized frame', () => {
  const f = fixture(), { worker, port, relay } = f.primary();
  port.deliver(new ArrayBuffer(8 * MIB)); assert.equal(relay.sent.length, 1);
  port.deliver(new ArrayBuffer(8 * MIB + 1));
  assert.equal(relay.sent.length, 1); assert.ok(worker.stopped && port.closed && relay.closed);
  assert.match(f.errors[0], /8 MiB.*Reload/);
});
test('RPC byte-rate is shared across directions and never drops or delays excess frames', () => {
  const f = fixture(), { worker, port, relay } = f.primary();
  for (let index = 0; index < 4; index++) (index % 2 ? relay : port).deliver(new ArrayBuffer(8 * MIB));
  assert.equal(f.errors.length, 0);
  port.deliver(new ArrayBuffer(1)); assert.ok(worker.stopped); assert.equal(relay.sent.length + port.sent.length, 4);
  assert.match(f.errors[0], /rate exceeded/);
});
test('RPC frame rate uses a rolling second and admits new frames only after expiry', () => {
  const f = fixture(), { port, relay } = f.primary();
  for (let index = 0; index < 1024; index++) port.deliver(new ArrayBuffer(1));
  f.advance(999); port.deliver(new ArrayBuffer(1));
  assert.equal(relay.sent.length, 1024); assert.match(f.errors[0], /rate exceeded/);
  const g = fixture(), next = g.primary();
  for (let index = 0; index < 1024; index++) next.port.deliver(new ArrayBuffer(1));
  g.advance(1000); next.port.deliver(new ArrayBuffer(1));
  assert.equal(next.relay.sent.length, 1025); assert.equal(g.errors.length, 0);
});
test('unexpected structured RPC data or extra transferred ports closes the boundary', () => {
  for (const invalid of [{ arbitrary: true }, new ArrayBuffer(0)]) {
    const f = fixture(), { port, worker } = f.primary(); port.deliver(invalid);
    assert.ok(worker.stopped); assert.equal(f.errors.length, 1);
  }
  const f = fixture(), { port, worker } = f.primary(), extra = new f.Port();
  port.deliver(new ArrayBuffer(1), [extra]); assert.ok(extra.closed && worker.stopped);
});
test('ordinary controls remain limited to 512 KiB independently of RPC', () => {
  const f = fixture(), { worker } = f.primary(), childPort = new f.Port();
  f.boundary.onWorkerMessage({ data: { type: '_newWorker', id: 'blob:https://app.test/child', url: 'blob:https://app.test/child', port: childPort, padding: 'x'.repeat(512 * 1024) }, ports: [childPort] });
  assert.equal(f.workers.length, 1); assert.ok(worker.stopped && childPort.closed); assert.match(f.errors[0], /512 KiB/);
});
test('trusted initialization preserves the Map and its transferred ports', () => {
  const f = fixture(), { worker } = f.primary(), supplied = new f.Port();
  const data = { type: 'vscode.init', data: new Map([['extension-channel', supplied]]) };
  f.boundary.onParentMessage({ ...f.event(data), ports: [supplied] });
  assert.equal(worker.sent[0].data, data); assert.deepEqual(worker.sent[0].transfer, [supplied]);
  assert.equal(f.errors.length, 0);
  f.boundary.onParentMessage({ ...f.event(data), ports: [supplied] });
  assert.ok(worker.stopped); assert.equal(worker.sent.length, 1);
});
test('nested worker ports are preserved while duplicate IDs fail closed', () => {
  const f = fixture(), { worker } = f.primary(), supplied = new f.Port();
  const data = { type: '_newWorker', id: 'blob:https://app.test/child', url: 'blob:https://app.test/child', options: { name: 'yaml' }, port: supplied };
  f.boundary.onWorkerMessage({ data, ports: [supplied] });
  const child = f.workers[1]; assert.equal(child.sent[0].data, supplied); assert.deepEqual(child.sent[0].transfer, [supplied]);
  const duplicate = new f.Port(); f.boundary.onWorkerMessage({ data: { ...data, port: duplicate }, ports: [duplicate] });
  assert.ok(worker.stopped && child.stopped && duplicate.closed); assert.equal(f.workers.length, 2);
});
test('shutdown fences ports and handlers before ACK and ignores queued worker creation', () => {
  const f = fixture(), { worker, port, relay } = f.primary(), queuedHandler = worker.onmessage;
  f.boundary.onWorkerMessage({ data: { type: '_newWorker', id: 'blob:https://app.test/child', url: 'blob:https://app.test/child', port: new f.Port() }, ports: [] });
  const late = new f.Port(); f.stop();
  const ack = f.posts.at(-1); assert.equal(ack.data.type, 'codeswitch.workers-stopped'); assert.ok(ack.allStopped && ack.portsClosed);
  assert.equal(worker.onmessage, null); assert.equal(worker.onerror, null); assert.equal(port.onmessage, null); assert.equal(relay.onmessage, null);
  queuedHandler({ data: { type: '_newWorker', id: 'blob:https://app.test/late', url: 'blob:https://app.test/late', port: late }, ports: [late] });
  assert.equal(f.workers.length, 2); assert.ok(late.closed);
  assert.ok(f.revoked.includes('blob:https://app.test/main') && f.revoked.includes('blob:https://app.test/child'));
  assert.equal(f.boundary.beginBootstrap(f.event({ type: 'vscode.bootstrap.nls', data: {} })), false);
});
test('shutdown before bootstrap is acknowledged and permanently prevents bootstrap revival', () => {
  const f = fixture(); f.stop();
  assert.equal(f.posts.at(-1).data.type, 'codeswitch.workers-stopped');
  assert.equal(f.boundary.beginBootstrap(f.event({ type: 'vscode.bootstrap.nls', data: {} })), false);
  const late = new f.Worker('blob:late'); assert.equal(f.boundary.attachWorker(late), false); assert.ok(late.stopped);
  assert.equal(f.errors.length, 0);
});
test('foreign windows cannot bootstrap or stop the host and pagehide stops everything', () => {
  const f = fixture();
  assert.equal(f.boundary.beginBootstrap({ ...f.event({ type: 'vscode.bootstrap.nls', data: {} }), source: {} }), false);
  const { worker, port } = f.primary();
  for (const callback of f.listeners.get('message')) callback({ ...f.event({ type: 'codeswitch.stop-workers', nonce: 'untrusted' }), source: {} });
  assert.equal(worker.stopped, false);
  for (const callback of f.listeners.get('pagehide')) callback();
  assert.ok(worker.stopped && port.closed);
});
test('additional primary ports cannot bypass the proxy or revive a stopped host', () => {
  const f = fixture(), { worker } = f.primary(), extra = new f.Port();
  f.boundary.onWorkerMessage({ data: extra, ports: [extra] });
  assert.ok(extra.closed && worker.stopped); assert.equal(f.channels.length, 1);
});
test('generated artifacts match pinned bootstrap and exact inline-script CSP hash', async () => {
  const require = createRequire(new URL('../apps/desktop/package.json', import.meta.url));
  const entry = require.resolve('@codingame/monaco-vscode-extensions-service-override');
  const source = await readFile(new URL('./vscode/src/vs/workbench/services/extensions/worker/webWorkerExtensionHostIframe.html', pathToFileURL(entry)), 'utf8');
  const built = buildEditorHost(source), script = built.html.match(/<script>([\s\S]*?)<\/script>/)[1];
  assert.doesNotThrow(() => new Script(script));
  const hash = createHash('sha256').update(script).digest('base64');
  assert.ok(built.csp.includes(`'sha256-${hash}'`));
  assert.ok(!built.csp.includes('ipc:') && !built.csp.includes('http:') && !built.csp.includes('https:'));
  assert.equal(await readFile(new URL('../apps/desktop/public/editor-extension-host.html', import.meta.url), 'utf8'), built.html);
  assert.equal(await readFile(new URL('../apps/desktop/public/editor-extension-host.csp', import.meta.url), 'utf8'), built.csp);
  assert.match(script, /codeswitch.beginBootstrap/); assert.match(script, /codeswitch.onWorkerMessage/);
  assert.throws(() => buildEditorHost(source.replace('const nestedWorkers = new Map();', 'const upstreamChanged = true;')));
});
test('a trusted stop remains available when the control traffic budget is saturated', () => {
  const f = fixture(), { worker } = f.primary();
  for (let index = 0; index < 255; index++) f.boundary.onWorkerMessage({ data: { type: '_terminateWorker', id: `blob:old-${index}` }, ports: [] });
  assert.equal(f.errors.length, 0); f.stop();
  assert.ok(worker.stopped); assert.equal(f.posts.at(-1).data.type, 'codeswitch.workers-stopped');
  assert.equal(f.errors.length, 0);
});
test('malformed bootstrap and queued nested ports are closed without worker revival', () => {
  const f = fixture(); assert.equal(f.boundary.beginBootstrap(f.event({ type: 'vscode.bootstrap.nls' })), false);
  assert.match(f.errors[0], /bootstrap/);
  const g = fixture(), late = new g.Port(); g.stop();
  g.boundary.onWorkerMessage({ data: { type: '_newWorker', port: late }, ports: [] });
  assert.ok(late.closed); assert.equal(g.workers.length, 0);
});
test('real MessageChannels transfer and detach binary RPC frames in both directions', { timeout: 2000 }, async () => {
  let outward;
  const listeners = [], source = new RealChannel(), worker = { terminate() {}, postMessage() {} };
  const parent = { postMessage(data) { if (data.data instanceof RealPort) outward = data.data; } };
  const window = { parent, addEventListener(type, listener) { if (type === 'message') listeners.push(listener); } };
  const errors = [];
  const boundary = createWorkerBoundary({ window, parentOrigin: 'https://app.test', hostId: 'real-transfer', sendError: error => errors.push(error), Worker: class {}, MessageChannel: RealChannel, MessagePort: RealPort, ArrayBuffer, URL, TextEncoder, now: () => 0 });
  boundary.attachWorker(worker); boundary.onWorkerMessage({ data: source.port1, ports: [source.port1] });
  try {
    const fromWorker = new Uint8Array([2, 4, 6]).buffer, received = once(outward, 'message');
    source.port2.postMessage(fromWorker, [fromWorker]); assert.equal(fromWorker.byteLength, 0);
    assert.deepEqual(new Uint8Array((await received)[0]), new Uint8Array([2, 4, 6]));
    const fromParent = new Uint8Array([1, 3, 5]).buffer, returned = once(source.port2, 'message');
    outward.postMessage(fromParent, [fromParent]); assert.equal(fromParent.byteLength, 0);
    assert.deepEqual(new Uint8Array((await returned)[0]), new Uint8Array([1, 3, 5]));
    assert.equal(errors.length, 0);
  } finally {
    for (const listener of listeners) listener({ source: parent, origin: 'https://app.test', data: { type: 'codeswitch.stop-workers', nonce: 'done' }, ports: [] });
    source.port2.close(); outward.close();
  }
});
