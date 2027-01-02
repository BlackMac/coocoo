// Loads files few at a time and only while somebody wants them, and does not give up: what failed is
// tried again by itself, or at once when `again` says that the connection is back or the user asks.

/** How many at a time. */
const AT_ONCE = 3;
const RETRY_MS = [3000, 10_000, 30_000];

/** A failure that stays one however often it is tried. */
export class Gone extends Error {}

/** Has to end, one way or the other, and soon after `signal`. `tries`: how often it failed before. */
export type Fetch = (signal: AbortSignal, tries: number) => Promise<string>;

interface Job {
  fetch: Fetch;
  /** By how many it is wanted now. */
  wanted: number;
  state: 'waiting' | 'loading' | 'failed';
  tries: number;
  timer?: ReturnType<typeof setTimeout>;
  gone?: boolean;
  stop?: AbortController;
}

export class Loader {
  #jobs = new Map<string, Job>();
  #loading = 0;
  #set: (key: string, value: string | undefined) => void;
  #has: (key: string) => boolean;

  /** `set`: what was loaded, `''` when that failed, `undefined` when it is tried again on demand.
   *  `has`: whether it was loaded before. */
  constructor(has: (key: string) => boolean, set: (key: string, value: string | undefined) => void) {
    this.#has = has;
    this.#set = set;
  }

  /** Wants `key` until the returned function is called. `first`: before all that wait. */
  want(key: string, fetch: Fetch, first = false): () => void {
    if (this.#has(key)) return () => {};
    let job = this.#jobs.get(key);
    if (!job) this.#jobs.set(key, (job = { fetch, wanted: 0, state: 'waiting', tries: 0 }));
    job.wanted++;
    if (first && job.state === 'waiting') {
      const rest = [...this.#jobs].filter(([k]) => k !== key);
      this.#jobs = new Map([[key, job], ...rest]);
    }
    // It was not tried again while nobody looked.
    if (job.state === 'failed' && !job.timer && !job.gone) job.state = 'waiting';
    this.#next();
    let done = false;
    return () => {
      if (done) return;
      done = true;
      job.wanted--;
      if (!job.wanted && job.state === 'waiting' && this.#jobs.get(key) === job) this.#jobs.delete(key);
    };
  }

  /** The connection is a new one: what is under way over the old one may never arrive. */
  restart(): void {
    for (const job of this.#jobs.values()) job.stop?.abort();
    this.again();
  }

  /** Tries what failed again now: `key`, or all that is wanted. */
  again(key?: string): void {
    for (const [k, job] of this.#jobs) {
      if (job.state !== 'failed' || (key === undefined ? job.gone || !job.wanted : k !== key)) continue;
      clearTimeout(job.timer);
      job.timer = undefined;
      job.state = 'waiting';
      job.tries = 0;
      if (key !== undefined) this.#set(k, undefined);
    }
    this.#next();
  }

  #retry(job: Job) {
    job.timer = setTimeout(
      () => {
        job.timer = undefined;
        if (!job.wanted) return;
        job.state = 'waiting';
        this.#next();
      },
      RETRY_MS[Math.min(job.tries, RETRY_MS.length) - 1],
    );
  }

  #next() {
    for (const [key, job] of this.#jobs) {
      if (this.#loading >= AT_ONCE) return;
      if (job.state === 'waiting') void this.#load(key, job);
    }
  }

  async #load(key: string, job: Job) {
    job.state = 'loading';
    this.#loading++;
    const stop = (job.stop = new AbortController());
    try {
      const value = await job.fetch(stop.signal, job.tries);
      this.#jobs.delete(key);
      this.#set(key, value);
    } catch (err) {
      if (stop.signal.aborted) {
        job.state = 'waiting';
        if (!job.wanted) this.#jobs.delete(key);
        return;
      }
      job.state = 'failed';
      job.gone = err instanceof Gone;
      job.tries++;
      this.#set(key, '');
      if (!job.gone) this.#retry(job);
    } finally {
      job.stop = undefined;
      this.#loading--;
      this.#next();
    }
  }
}

/** No byte for so long: it hangs, as after a change of the network. Or a linked host is slow to hand it
 *  over: the more often it failed, the more time there is. */
const STALL_MS = [8000, 30_000, 60_000];

/** The picture at `path` of the daemon at `base`, as an address for `<img>`. Over HTTP it does not hold
 *  up the answers on the WebSocket, and the browser keeps it. */
export async function fetchPicture(base: string, path: string, token: string, signal: AbortSignal, tries = 0, stall = STALL_MS[Math.min(tries, STALL_MS.length - 1)]): Promise<string> {
  const stop = new AbortController();
  signal.addEventListener('abort', () => stop.abort());
  let timer: ReturnType<typeof setTimeout> | undefined;
  const alive = () => {
    clearTimeout(timer);
    timer = setTimeout(() => stop.abort(), stall);
  };
  alive();
  try {
    const res = await fetch(base + path, { headers: { authorization: `Bearer ${token}` }, signal: stop.signal });
    const type = res.headers.get('content-type') ?? '';
    if (!res.ok || !type.startsWith('image/')) {
      // Not there, or not to be had: asking again changes nothing.
      throw res.status >= 400 && res.status < 500 ? new Gone(`HTTP ${res.status}`) : new Error(`HTTP ${res.status}`);
    }
    const parts: Uint8Array<ArrayBuffer>[] = [];
    const reader = res.body!.getReader();
    for (;;) {
      alive();
      const { done, value } = await reader.read();
      if (done) break;
      parts.push(value);
    }
    const blob = new Blob(parts, { type });
    // A drawing can carry scripts, and a `blob:` address opened in a tab belongs to this site.
    return type.startsWith('image/svg') ? await dataUrl(blob) : URL.createObjectURL(blob);
  } finally {
    clearTimeout(timer);
  }
}

async function dataUrl(blob: Blob): Promise<string> {
  let bytes = '';
  for (const b of new Uint8Array(await blob.arrayBuffer())) bytes += String.fromCharCode(b);
  return `data:${blob.type};base64,${btoa(bytes)}`;
}
