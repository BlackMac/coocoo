// Notices when a host is slow to answer. Nothing is polled: a request that waits too long makes it
// ask the host for a sign of life, which needs no work there. Only when that is late too the host is
// slow, and not just the request.

import type { HostStats } from './protocol';

export const LATE_MS = 1500;
const AGAIN_MS = 2000;
const WHY_MS = 10_000;

export interface PulseHooks {
  /** Asks the host for a sign of life. */
  ping: (host: string) => Promise<unknown>;
  /** What the host is busy with; asked while it is slow. */
  why: (host: string) => Promise<HostStats>;
  slow: (host: string, stats?: HostStats) => void;
  fine: (host: string) => void;
}

const codeOf = (err: unknown) => (err as { code?: string } | undefined)?.code;

export class Pulse {
  #hooks: PulseHooks;
  /** Hosts with a request that is timed, or which are being asked. */
  #watched = new Set<string>();

  constructor(hooks: PulseHooks) {
    this.#hooks = hooks;
  }

  /** `request` went to `host`. */
  watch(host: string, request: Promise<unknown>): void {
    if (this.#watched.has(host)) return;
    this.#watched.add(host);
    const timer = setTimeout(() => void this.#ask(host), LATE_MS);
    // Answered in time (also with an error): the next request is timed again.
    const answered = () => {
      clearTimeout(timer);
      if (!this.#asking.has(host)) this.#watched.delete(host);
    };
    request.then(answered, answered);
  }

  #asking = new Set<string>();

  async #ask(host: string) {
    this.#asking.add(host);
    let slow = false;
    let asked = -Infinity;
    const late = () => {
      if (!slow) this.#hooks.slow(host);
      slow = true;
    };
    for (;;) {
      const start = Date.now();
      const timer = setTimeout(late, LATE_MS);
      let gone = false;
      try {
        await this.#hooks.ping(host);
      } catch (err) {
        // An older Coocoo does not know the method, which is an answer.
        gone = codeOf(err) === 'unavailable';
      }
      clearTimeout(timer);
      if (gone || Date.now() - start < (slow ? LATE_MS / 3 : LATE_MS)) break;
      if (Date.now() - asked > WHY_MS) {
        asked = Date.now();
        this.#hooks.why(host).then(
          (stats) => slow && this.#hooks.slow(host, stats),
          () => {},
        );
      }
      await new Promise((done) => setTimeout(done, AGAIN_MS));
    }
    this.#asking.delete(host);
    this.#watched.delete(host);
    if (slow) {
      slow = false;
      this.#hooks.fine(host);
    }
  }
}

/** Why `name` answers slowly, in words. `owner`: what a process tree of Coocoo's is called. */
export function slowNotice(name: string, stats: HostStats | undefined, owner: (key: string) => string | undefined): string {
  const load = stats?.load[0] ?? 0;
  // Windows has no load average.
  const busy = !!stats && (load > stats.cpuCount * 1.5 || stats.cpu > 90);
  if (!stats || !busy) return `${name} is slow to answer.`;
  const measure = load ? `load ${Math.round(load)} on ${stats.cpuCount} cores` : `CPU ${Math.round(stats.cpu)}%`;
  const top = (stats.top ?? []).slice(0, 3).map((p) => {
    const by = p.key && owner(p.key);
    return `${p.name}${p.count > 1 ? ` ×${p.count}` : ''}${by ? ` (${by})` : ''}`;
  });
  return `${name} is under heavy load and slow to answer: ${measure}${top.length ? `, mostly ${top.join(', ')}` : ''}.`;
}
