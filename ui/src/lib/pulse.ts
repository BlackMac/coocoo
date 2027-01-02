// Notices when answers are slow to arrive. Nothing is polled: a request that waits too long makes it
// ask the host for a sign of life, which needs no work there. Only when that is late too it is not
// just the request. Then it is the host or the way to it: what the host is busy with tells which, and
// a linked host is timed from when the home daemon, which passes its answers on, has answered.

import type { HostStats } from './protocol';

export const LATE_MS = 1500;
const AGAIN_MS = 2000;
const WHY_MS = 10_000;

export interface PulseHooks {
  /** Asks the host for a sign of life. */
  ping: (host: string) => Promise<unknown>;
  /** The daemon the connection goes to. */
  home: () => string;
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
    for (;;) {
      const linked = host !== this.#hooks.home();
      let [start, done, slept] = [Date.now(), false, false];
      let timer: ReturnType<typeof setTimeout> | undefined;
      const time = () => {
        if (done) return;
        start = Date.now();
        timer = setTimeout(() => {
          // The page itself was asleep, as in the pocket: that says nothing.
          slept = Date.now() - start > 2 * LATE_MS;
          if (slept) return;
          if (!slow) this.#hooks.slow(host);
          slow = true;
        }, LATE_MS);
      };
      if (linked) {
        const first = this.#hooks.ping(this.#hooks.home());
        this.watch(this.#hooks.home(), first);
        first.then(time, time);
      } else time();
      let gone = false;
      try {
        await this.#hooks.ping(host);
      } catch (err) {
        // An older Coocoo does not know the method, which is an answer.
        gone = codeOf(err) === 'unavailable';
      }
      const took = Date.now() - start;
      // It was not timed yet: what was late is the way home, and that is told there.
      const timed = !linked || timer !== undefined;
      done = true;
      clearTimeout(timer);
      if (gone || (!slept && (!timed || took < (slow ? LATE_MS / 3 : LATE_MS)))) break;
      if (slept) continue;
      if (Date.now() - asked > WHY_MS) {
        asked = Date.now();
        this.#hooks.why(host).then(
          (stats) => slow && this.#hooks.slow(host, stats),
          () => {},
        );
      }
      await new Promise((next) => setTimeout(next, AGAIN_MS));
    }
    this.#asking.delete(host);
    this.#watched.delete(host);
    if (slow) {
      slow = false;
      this.#hooks.fine(host);
    }
  }
}

/** Why `name` answers slowly, in words. `home`: what the home daemon is called when `name` is linked to
 *  it. `owner`: what a process tree of Coocoo's is called. */
export function slowNotice(name: string, home: string | undefined, stats: HostStats | undefined, owner: (key: string) => string | undefined): string {
  // Nobody knows yet why.
  if (!stats) return home ? `${name} is slow to answer.` : 'Coocoo is slow to answer.';
  const load = stats.load[0] ?? 0;
  // Windows has no load average.
  if (load <= stats.cpuCount * 1.5 && stats.cpu <= 90) return home ? `The connection between ${home} and ${name} is slow.` : 'Your connection to Coocoo is slow.';
  const measure = load ? `load ${Math.round(load)} on ${stats.cpuCount} cores` : `CPU ${Math.round(stats.cpu)}%`;
  const top = (stats.top ?? []).slice(0, 3).map((p) => {
    const by = p.key && owner(p.key);
    return `${p.name}${p.count > 1 ? ` ×${p.count}` : ''}${by ? ` (${by})` : ''}`;
  });
  return `${name} is under heavy load and slow to answer: ${measure}${top.length ? `, mostly ${top.join(', ')}` : ''}.`;
}
