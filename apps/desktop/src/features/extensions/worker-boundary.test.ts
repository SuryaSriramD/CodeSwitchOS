import { afterEach, describe, expect, it, vi } from 'vitest';
import { extensionFrameTargetOrigin, stopExtensionWorkerTrees } from './worker-boundary';

afterEach(() => { document.querySelectorAll('iframe.web-worker-ext-host-iframe').forEach(frame => frame.remove()); vi.useRealTimers(); });
function fixture() {
  const frame = document.createElement('iframe'); frame.className = 'web-worker-ext-host-iframe'; frame.src = new URL('/editor-extension-host.html?host=one', location.href).href;
  document.body.appendChild(frame); const target = frame.contentWindow!;
  const childPost = vi.spyOn(target, 'postMessage').mockImplementation(() => {});
  const post = vi.spyOn(window, 'postMessage').mockImplementation(() => {});
  const reply = (nonce: string, source: MessageEventSource = target, origin = window.origin) => window.dispatchEvent(new MessageEvent('message', { source, origin, data: { type: 'codeswitch.workers-stopped', nonce } }));
  return { frame, target, post, childPost, reply };
}
describe('trusted extension frame origin and stop receipts', () => {
  it('retains explicit HTTP origins and handles native opaque origins without postMessage null', () => {
    expect(extensionFrameTargetOrigin('http://localhost:1420/editor-extension-host.html?host=1', 'http://localhost:1420/', 'http://localhost:1420')).toBe('http://localhost:1420');
    expect(extensionFrameTargetOrigin('tauri://localhost/editor-extension-host.html', 'tauri://localhost/', 'tauri://localhost')).toBe('tauri://localhost');
    expect(extensionFrameTargetOrigin('tauri://localhost/editor-extension-host.html', 'tauri://localhost/', 'null')).toBe('*');
  });
  it.each([
    ['https://localhost:1420/editor-extension-host.html', 'http://localhost:1420/'],
    ['http://elsewhere:1420/editor-extension-host.html', 'http://localhost:1420/'],
    ['http://localhost:1421/editor-extension-host.html', 'http://localhost:1420/'],
    ['http://localhost:1420/other.html', 'http://localhost:1420/'],
    ['http://user:password@localhost:1420/editor-extension-host.html', 'http://localhost:1420/'],
    ['tauri://elsewhere/editor-extension-host.html', 'tauri://localhost/'],
  ])('rejects an unrecognized frame %s', (frame, page) => {
    expect(() => extensionFrameTargetOrigin(frame, page, 'null')).toThrow('Unrecognized');
  });
  it('waits for the exact frame, origin and nonce before accepting shutdown', async () => {
    const { post, childPost, target, reply } = fixture(); let settled = false;
    const stopping = stopExtensionWorkerTrees().then(() => { settled = true; });
    const message = post.mock.calls[0][0];
    expect(post.mock.calls[0][1]).toBe(window.origin);
    expect(post.mock.contexts[0]).toBe(target);
    expect(childPost).not.toHaveBeenCalled();
    reply(message.nonce, window); reply('wrong-nonce'); reply(message.nonce, undefined, 'https://other.example');
    await Promise.resolve(); expect(settled).toBe(false);
    reply(message.nonce); await stopping; expect(settled).toBe(true);
  });
  it('fails a stop without acknowledgement rather than proceeding after timeout', async () => {
    vi.useFakeTimers(); fixture();
    const stopping = stopExtensionWorkerTrees();
    const rejected = expect(stopping).rejects.toThrow('shutdown was not acknowledged');
    await vi.advanceTimersByTimeAsync(10000); await rejected;
    expect(vi.getTimerCount()).toBe(0);
  });
});
