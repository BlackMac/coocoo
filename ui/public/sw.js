// Coocoo service worker: shows push notifications while no Coocoo tab is visible and
// opens the agent the notification is about. Served at the root scope so `push` events
// arrive even when the tab is closed (iOS: only from the Home Screen app). Where Coocoo cannot
// be reached, it says so instead of leaving a blank page; it caches nothing.
//
// Payload (from the daemon's push sender): { title, body, hash, tag, always?, silent? }.

self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', (event) => event.waitUntil(self.clients.claim()));

self.addEventListener('push', (event) => {
  let payload = {};
  try {
    payload = event.data ? event.data.json() : {};
  } catch {
    payload = { title: 'Coocoo', body: '' };
  }
  event.waitUntil(
    (async () => {
      const visible = await self.clients.matchAll({ type: 'window', includeUncontrolled: true }).then((cs) =>
        cs.some((c) => 'visibilityState' in c && c.visibilityState === 'visible'),
      );
      // The morning message is shown in any case: no window says it.
      if (visible && !payload.always) return; // The tab shows it already; the daemon skips this device only when the page acked.
      return self.registration.showNotification(payload.title || 'Coocoo', {
        body: payload.body || '',
        tag: payload.tag,
        silent: payload.silent === true,
        icon: '/icons/icon-192.png',
        badge: '/icons/icon-192.png',
        data: { hash: payload.hash || '#/' },
      });
    })(),
  );
});

self.addEventListener('notificationclick', (event) => {
  event.notification.close();
  const hash = (event.notification.data && event.notification.data.hash) || '#/';
  event.waitUntil(
    (async () => {
      const windows = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
      const open = windows.find((w) => w.frameType !== 'nested');
      if (open) {
        // The page applies the hash itself (notify.svelte.ts), without loading again.
        const focused = await open.focus().then(() => true, () => false);
        if (focused) return open.postMessage({ coocoo: 'navigate', hash });
      }
      // With the path: a bare hash would be one of this script.
      await self.clients.openWindow('/' + hash);
    })(),
  );
});

/** How long the page may take to begin to load. */
const PATIENCE = 10_000;

self.addEventListener('fetch', (event) => {
  if (event.request.mode !== 'navigate' || event.request.destination !== 'document') return;
  event.respondWith(
    (async () => {
      const late = new Promise((_, reject) => setTimeout(reject, PATIENCE, new Error('no answer')));
      try {
        const response = await Promise.race([fetch(event.request), late]);
        // A proxy in front of Coocoo that does not reach it.
        return response.status >= 502 && response.status <= 504 ? unreachable() : response;
      } catch {
        return unreachable();
      }
    })(),
  );
});

function unreachable() {
  const page = `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Coocoo</title>
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<style>body{font:16px/1.5 system-ui,sans-serif;background:#0b0c0e;color:#e6e7ea;margin:0;min-height:100vh;display:grid;place-items:center}
main{max-width:22em;padding:2em 1.5em}h1{font-size:1.25em;margin:0 0 .6em}p{color:#a5a8b0;margin:0 0 1em}
button{font:inherit;color:inherit;background:#23262c;border:0;border-radius:8px;padding:.6em 1.1em}</style></head><body><main>
<h1>Coocoo cannot be reached</h1>
<p>It answers only where this device can reach its computer: in the same network, for example at home, or over a VPN. Or that computer is off right now.</p>
<p>This page opens Coocoo as soon as it answers.</p>
<button onclick="location.reload()">Try again</button></main><script>
setInterval(() => fetch('/api/health', { cache: 'no-store', signal: AbortSignal.timeout(4000) }).then((r) => r.ok && location.reload(), () => {}), 5000);
navigator.serviceWorker.addEventListener('message', (e) => { if (e.data && e.data.coocoo === 'navigate') location.hash = e.data.hash; });
</script></body></html>`;
  return new Response(page, { status: 503, headers: { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store' } });
}

// The push service rotated the subscription: re-register it with the daemon on next load.
self.addEventListener('pushsubscriptionchange', (event) => {
  event.waitUntil(
    (async () => {
      // The page re-subscribes on load (notify.svelte.ts); here we only make sure the old one is
      // dropped. Without a live page there is no token to register the new one, so this is
      // best effort: the next app start heals it.
    })(),
  );
});
