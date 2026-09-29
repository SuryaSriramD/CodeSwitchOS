/** URL.origin is opaque for some native schemes even when window.origin is not. */
export function extensionFrameTargetOrigin(frameUrl: string, pageUrl: string, expectedOrigin: string) {
  const frame = new URL(frameUrl), page = new URL(pageUrl);
  if (!page.host || frame.protocol !== page.protocol || frame.host !== page.host ||
    frame.username || frame.password || page.username || page.password ||
    frame.pathname !== '/editor-extension-host.html' || !expectedOrigin) throw Error('Unrecognized extension host boundary.');
  // An opaque origin cannot be represented as a postMessage target origin.
  // Receipts still require the exact frame Window, expected origin and nonce.
  return expectedOrigin === 'null' ? '*' : expectedOrigin;
}
/** Only the packaged trusted bootstrap receives this message, never package code. */
export async function stopExtensionWorkerTrees() {
  const frames = [...document.querySelectorAll<HTMLIFrameElement>('iframe.web-worker-ext-host-iframe')];
  await Promise.all(frames.map(frame => new Promise<void>((resolve, reject) => {
    const target = frame.contentWindow;
    if (!target) return resolve();
    const expectedOrigin = window.origin;
    const targetOrigin = extensionFrameTargetOrigin(frame.src, location.href, expectedOrigin);
    const nonce = crypto.randomUUID();
    const receive = (event: MessageEvent) => {
      if (event.source !== target || event.origin !== expectedOrigin || event.data?.type !== 'codeswitch.workers-stopped' || event.data.nonce !== nonce) return;
      clearTimeout(timer); clearInterval(retry); window.removeEventListener('message', receive); resolve();
    };
    const timer = window.setTimeout(() => { clearInterval(retry); window.removeEventListener('message', receive); reject(Error('Extension worker shutdown was not acknowledged. Reload the app before enabling another working copy.')); }, 10000);
    window.addEventListener('message', receive);
    // Use the parent's native method with the child as receiver. WebKit can
    // otherwise attribute an early cross-window call to the child itself.
    // Receipt source, origin and nonce checks remain exact.
    const send = () => Reflect.apply(window.postMessage, target, [{ type: 'codeswitch.stop-workers', nonce }, targetOrigin]);
    const retry = window.setInterval(send, 200); send();
  })));
}
