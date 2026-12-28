// Notifications for agents that need input or finished while the page is hidden.
// Inside the desktop shell (`__COOCOO__.native`), the shell owns OS notifications.
//
// Web browsers only deliver notifications from a service worker; a suspended tab (mobile
// background) never fires `new Notification`. So the preferred path is Web Push: the
// daemon (this origin's) pushes to a subscription this page registers (`push.subscribe`),
// and `sw.js` shows it. Where Web Push is unavailable (plain HTTP LAN, no SW), the old
// in-tab `new Notification` remains as the fallback.
//
// At once come only things somebody's work waits for. Finished turns are held back for the morning
// message, as long as the daemon says that there is one (`push.poll`): with Web Push the daemon
// sends it, else this page fetches and shows it.
//
// Presence: `push.ack { visible }` tells the daemon this device is actively looking at
// Coocoo, so it skips pushing (the SW double-checks no window is visible).

import { fleet } from './fleet.svelte';
import { clientId, device } from './track';
import type { PushPrefs } from './protocol';

const PREF_KEY = 'coocoo.notify';
const PUSH_PREFS_KEY = 'coocoo.pushPrefs';

export function notificationsSupported(native: boolean): boolean {
  return !native && typeof Notification !== 'undefined';
}

/** iOS: only the installed Home Screen app can ask for notification permission. */
export function pushRequiresInstall(): boolean {
  if (typeof navigator === 'undefined' || !('serviceWorker' in navigator)) return false;
  const ios = /iPad|iPhone|iPod/.test(navigator.userAgent) || (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);
  return ios && !window.matchMedia('(display-mode: standalone)').matches && !((navigator as Navigator & { standalone?: boolean }).standalone === true);
}

export function pushAvailable(): boolean {
  return (
    typeof navigator !== 'undefined' &&
    'serviceWorker' in navigator &&
    'PushManager' in window &&
    typeof Notification !== 'undefined' &&
    location.protocol === 'https:'
  );
}

export function notificationsEnabled(): boolean {
  try {
    return typeof Notification !== 'undefined' && Notification.permission === 'granted' && localStorage.getItem(PREF_KEY) !== 'off';
  } catch {
    return false;
  }
}

/** The device's saved notification preferences, sent with the subscription. */
export function pushPrefs(): PushPrefs {
  const on = { needsYou: true, finished: true, agentNames: true, atOnce: false, morningAt: '08:00' };
  const timeZone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  try {
    const raw = localStorage.getItem(PUSH_PREFS_KEY);
    return { ...on, ...(raw ? (JSON.parse(raw) as Partial<PushPrefs>) : {}), timeZone };
  } catch {
    return { ...on, timeZone };
  }
}

export async function setPushPrefs(prefs: Partial<PushPrefs>): Promise<void> {
  const merged = { ...pushPrefs(), ...prefs };
  try {
    localStorage.setItem(PUSH_PREFS_KEY, JSON.stringify(merged));
  } catch {
    /* storage unavailable */
  }
  // Sends them along, now and every minute until it succeeds.
  if (notificationsEnabled()) await poll();
}

/** This device's way to Web Push; no `state` while notifications are off or push is not available. */
export const push = $state<{ state?: 'registering' | 'registered' | 'failed'; error?: string }>({});

let swRegistration: ServiceWorkerRegistration | null = null;
let pushSubscription: PushSubscription | null = null;
let presenceTimer: number | undefined;
let pollTimer: number | undefined;
/** The daemon has a morning message for this client: finished turns wait for it. */
let hold = false;
/** Hosts something was held back of that the daemon has not heard of yet. */
const held = new Set<string>();

/** Whether they are on now. The registration goes on in the background: `push` tells how it went. */
export async function setNotifications(on: boolean): Promise<boolean> {
  try {
    localStorage.setItem(PREF_KEY, on ? 'on' : 'off');
  } catch {
    /* storage unavailable */
  }
  if (!on) {
    stopPolling();
    await disablePush().catch(() => {});
    return false;
  }
  if (typeof Notification === 'undefined') return false;
  if (Notification.permission !== 'granted') {
    const answer = await Notification.requestPermission();
    if (answer !== 'granted') return false;
  }
  void begin();
  return true;
}

/** Once per page load: notifications that are on go on. */
export function resumeNotifications(): void {
  if (!fleet.native && notificationsEnabled()) void begin();
}

async function begin(): Promise<void> {
  if (pushAvailable()) await registerPush();
  stopPolling();
  pollTimer = window.setInterval(poll, 60_000);
  await poll();
}

function stopPolling(): void {
  clearInterval(pollTimer);
  hold = false;
}

async function poll(): Promise<void> {
  const reported = [...held];
  try {
    const answer = await fleet.call('push.poll', { clientId: clientId(), device: device(), prefs: pushPrefs(), deviceKey: deviceKey(), held: reported });
    for (const host of reported) held.delete(host);
    hold = answer.hold;
    if (answer.message) show(answer.message.title, answer.message.body, answer.message.hash, answer.message.tag);
  } catch {
    // Nobody would send a morning message: everything at once.
    hold = false;
  }
}

/**
 * The same id on the pages of all hosts this browser may share a cookie with (hosts under one
 * domain), so that daemons that are linked send this device one morning message, not one each.
 */
function deviceKey(): string {
  const read = (name: string) => new RegExp(`(?:^|; )${name}=([0-9a-f]+)`).exec(document.cookie)?.[1];
  const write = (name: string, value: string, domain: string, age: number) => {
    document.cookie = `${name}=${value}; path=/; max-age=${age}; SameSite=Lax${domain && `; domain=${domain}`}${location.protocol === 'https:' ? '; Secure' : ''}`;
  };
  const id = read('coocoo_device') ?? Array.from(crypto.getRandomValues(new Uint8Array(12)), (b) => b.toString(16).padStart(2, '0')).join('');
  const labels = location.hostname.split('.');
  // The widest one the browser accepts: it refuses public suffixes.
  const domain = labels.map((_, i) => labels.slice(labels.length - 1 - i).join('.')).find((d) => {
    write('coocoo_probe', '1', d, 60);
    const taken = !!read('coocoo_probe');
    write('coocoo_probe', '1', d, 0);
    return taken;
  });
  write('coocoo_device', id, domain ?? '', 400 * 86_400);
  return id;
}

/** Also the way to try again. The outcome is in `push`. */
export async function registerPush(): Promise<void> {
  push.state = 'registering';
  push.error = undefined;
  try {
    await enablePush();
    push.state = 'registered';
  } catch (err) {
    pushSubscription = null;
    push.state = 'failed';
    push.error = err instanceof Error ? err.message : String(err);
  }
}

/** `ready` never settles when the worker cannot be installed. */
const WORKER_START = 15_000;

async function enablePush(): Promise<void> {
  await navigator.serviceWorker.register('/sw.js');
  // On the first visit the worker starts only after `register`, and WebKit refuses to subscribe without an active one.
  swRegistration = await Promise.race([
    navigator.serviceWorker.ready,
    new Promise<never>((_, reject) => setTimeout(reject, WORKER_START, new Error('the service worker did not start'))),
  ]);
  const state = await fleet.call('push.state', undefined);
  const key = urlB64ToUint8Array(state.vapidPublicKey);
  const existing = await swRegistration.pushManager.getSubscription();
  pushSubscription =
    existing ??
    (await swRegistration.pushManager.subscribe({
      userVisibleOnly: true,
      applicationServerKey: key.buffer as ArrayBuffer,
    }));
  await fleet.call('push.subscribe', {
    endpoint: pushSubscription.endpoint,
    keys: keysOf(pushSubscription),
    clientId: clientId(),
    device: device(),
    prefs: pushPrefs(),
    deviceKey: deviceKey(),
  });
  startPresence();
}

async function disablePush(): Promise<void> {
  stopPresence();
  const sub = pushSubscription ?? (await swRegistration?.pushManager.getSubscription());
  if (sub) {
    await fleet.call('push.unsubscribe', { endpoint: sub.endpoint }).catch(() => {});
    await sub.unsubscribe().catch(() => {});
  }
  pushSubscription = null;
  push.state = undefined;
}

/** One message to this device, on the way all others take. */
export async function sendTestPush(): Promise<void> {
  const sub = pushSubscription ?? (await (await navigator.serviceWorker.getRegistration('/'))?.pushManager.getSubscription());
  if (!sub) throw new Error('this device is not registered: switch notifications off and on again');
  // The daemon waits 30 s for the push service.
  await fleet.client!.call('push.test', { endpoint: sub.endpoint }, { timeout: 40_000 });
}

function sendPresence(): void {
  fleet.send('push.ack', { clientId: clientId(), visible: document.visibilityState === 'visible' });
}

/** Reports visibility now, on every change and every 30 s. */
function startPresence(): void {
  stopPresence();
  sendPresence();
  document.addEventListener('visibilitychange', sendPresence);
  presenceTimer = window.setInterval(sendPresence, 30_000);
}

function stopPresence(): void {
  document.removeEventListener('visibilitychange', sendPresence);
  if (presenceTimer !== undefined) {
    clearInterval(presenceTimer);
    presenceTimer = undefined;
  }
}

function keysOf(sub: PushSubscription): { p256dh: string; auth: string } {
  const raw = sub.toJSON().keys as { p256dh?: string; auth?: string } | undefined;
  return { p256dh: raw?.p256dh ?? '', auth: raw?.auth ?? '' };
}

function urlB64ToUint8Array(base64: string): Uint8Array {
  const padding = '='.repeat((4 - (base64.length % 4)) % 4);
  const b64 = (base64 + padding).replace(/-/g, '+').replace(/_/g, '/');
  const raw = atob(b64);
  return Uint8Array.from(raw, (c) => c.charCodeAt(0));
}

// The service worker asks the (focused) page to open the agent a notification names.
if (typeof navigator !== 'undefined' && 'serviceWorker' in navigator && typeof window !== 'undefined') {
  navigator.serviceWorker.addEventListener('message', (event) => {
    if (event.data && event.data.coocoo === 'navigate' && typeof event.data.hash === 'string') {
      location.hash = event.data.hash;
    }
  });
}

/** Shows a notification while the page is hidden, unless the daemon pushes it. */
export function notify(title: string, body: string, hash: string, tag: string): void {
  if (document.visibilityState === 'visible' || !notificationsEnabled() || pushSubscription) return;
  show(title, body, hash, tag);
}

/** Takes the place of the notification with the same `tag`. */
export function notifySilently(title: string, body: string, hash: string, tag: string): void {
  if (document.visibilityState === 'visible' || !notificationsEnabled() || pushSubscription) return;
  show(title, body, hash, tag, true);
}

/** `notify` for a finished turn, which waits for the morning message if there is one. */
export function notifyFinished(title: string, body: string, hash: string, tag: string, host: string): void {
  if (!hold) return notify(title, body, hash, tag);
  if (document.visibilityState === 'visible' || pushSubscription) return;
  held.add(host);
  void poll();
}

function show(title: string, body: string, hash: string, tag: string, silent = false): void {
  const n = new Notification(title, { body, tag, silent });
  n.onclick = () => {
    window.focus();
    location.hash = hash;
    n.close();
  };
}
