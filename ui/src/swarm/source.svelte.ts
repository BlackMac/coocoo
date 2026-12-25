// Feeds the Swarm view: asks every online host for its own numbers (`insights.swarm`) and puts
// them together with the agents the fleet store knows. Each host answers on its own time, and a
// silent one only lacks its numbers. Everything here runs only while the view is on screen.

import { untrack } from 'svelte';
import { RpcError } from '../lib/client';
import { fleet } from '../lib/fleet.svelte';
import type { AgentSummary, SwarmPart } from '../lib/protocol';
import { agentState, fullName } from '../lib/status';
import type { Saved } from './graph';
import { build, onlyHost, type HostInput, type LiveAgent, type Swarm } from './model';

export type Days = 1 | 7 | 30;
export const PERIODS: { days: Days; label: string; phrase: string }[] = [
  { days: 1, label: '24h', phrase: 'in 24 hours' },
  { days: 7, label: '7d', phrase: 'in 7 days' },
  { days: 30, label: '30d', phrase: 'in 30 days' },
];

const DAYS_KEY = 'coocoo.swarm.days';
const HOSTS_KEY = 'coocoo.swarm.hosts';
/** Changes in the fleet show up at most this often. */
const BUILD_MS = 300;
/** A host with news is asked again at most this often. */
const ASK_MS = 5_000;
/** Without news: the period moves on. */
const IDLE_MS = 5 * 60_000;
const RETRY_MS = 30_000;
const TIMEOUT_MS = 30_000;
/** How long the first picture waits for the hosts. */
const PATIENCE_MS = 400;
/** Until then a host that answers may rearrange the picture. */
const SETTLE_MS = 3_000;

/** What is remembered of a host for when it is offline. */
interface Remembered {
  at: number;
  parts: Partial<Record<Days, SwarmPart>>;
  agents: LiveAgent[];
  projects: Record<string, string>;
}

/** One host's state while the view is open. */
interface Ask {
  status: 'loading' | 'ok' | 'old' | 'failed';
  error?: string;
  busy: boolean;
  /** News came while it was asked. */
  again: boolean;
  askedAt: number;
  /** The agents' activity as of the last question. */
  seen: string;
  timer?: number;
}

function stored<T>(key: string, fallback: T): T {
  try {
    return (JSON.parse(localStorage.getItem(key) ?? 'null') as T | null) ?? fallback;
  } catch {
    return fallback;
  }
}

const liveAgent = (a: AgentSummary): LiveAgent => ({
  id: a.id,
  name: fullName(a, fleet.project(a.hostId, a.projectId)?.name),
  coordinator: a.role === 'coordinator',
  projectId: a.projectId,
  parentId: a.parentId,
  state: agentState(a),
  lastActivityAt: a.lastActivityAt,
});

class SwarmSource {
  days = $state<Days>(PERIODS.find((p) => p.days === stored(DAYS_KEY, 7))?.days ?? 7);
  /** Everything; null until the first picture. */
  all = $state.raw<Swarm | null>(null);
  /** What the sidebar's host filter leaves. */
  swarm = $derived(this.all && fleet.hostFilter ? onlyHost(this.all, fleet.hostFilter) : this.all);
  /** Changes when the picture may be arranged anew. */
  epoch = $state(0);
  errors = $state.raw<Record<string, string>>({});
  // What the view shows again on the next visit.
  selected: string | null = null;
  listed = false;
  saved: { swarm: string; graph: Saved } | undefined;

  #tick = $state(0);
  #active = false;
  #openedAt = 0;
  #builtAt = 0;
  #buildTimer: number | undefined;
  #idleTimer: number | undefined;
  #asks = new Map<string, Ask>();
  #hosts: Map<string, Remembered> = new Map(Object.entries(stored<Record<string, Remembered>>(HOSTS_KEY, {})));

  setDays(days: Days) {
    if (days === this.days) return;
    this.days = days;
    localStorage.setItem(DAYS_KEY, JSON.stringify(days));
    this.epoch++;
    if (this.#active) this.#open();
  }

  /** Call while a component starts: runs as long as `on()` holds and the component lives. */
  run(on: () => boolean) {
    $effect(() => {
      if (!on()) return;
      this.#active = true;
      untrack(() => this.#open());
      return () => this.#close();
    });
    // Builds when something it read changes. Within BUILD_MS after a build it reads nothing, so
    // that the many small updates of working agents cost nothing until the timer.
    $effect(() => {
      void this.#tick;
      if (!on() || !fleet.ready) return;
      const wait = this.#builtAt + BUILD_MS - performance.now();
      if (wait > 0) this.#buildSoon(wait);
      else this.#build();
    });
  }

  #open() {
    this.#openedAt = performance.now();
    this.#builtAt = 0;
    for (const ask of this.#asks.values()) clearTimeout(ask.timer);
    this.#asks.clear();
    clearInterval(this.#idleTimer);
    this.#idleTimer = window.setInterval(() => {
      for (const host of this.#asks.keys()) void this.#ask(host);
    }, IDLE_MS);
    this.#tick++;
  }

  #close() {
    this.#active = false;
    clearInterval(this.#idleTimer);
    clearTimeout(this.#buildTimer);
    this.#buildTimer = undefined;
    for (const ask of this.#asks.values()) clearTimeout(ask.timer);
    this.#asks.clear();
    this.#remember();
  }

  #buildSoon(ms: number) {
    this.#buildTimer ??= window.setTimeout(() => {
      this.#buildTimer = undefined;
      this.#tick++;
    }, ms);
  }

  #build() {
    const now = Date.now();
    const agents = new Map<string, LiveAgent[]>();
    const activity = new Map<string, string>();
    for (const a of Object.values(fleet.agents)) {
      const list = agents.get(a.hostId) ?? [];
      if (!list.length) agents.set(a.hostId, list);
      list.push(liveAgent(a));
    }
    for (const [host, list] of agents) activity.set(host, `${list.length} ${list.reduce((most, a) => Math.max(most, a.lastActivityAt), 0)}`);
    const projects = new Map<string, Record<string, string>>();
    for (const p of Object.values(fleet.projects)) {
      const names = projects.get(p.hostId) ?? {};
      names[p.id] = p.name;
      projects.set(p.hostId, names);
    }

    const errors: Record<string, string> = {};
    let waiting = false;
    const hosts = fleet.hostList.map((host): HostInput => {
      const known = this.#hosts.get(host.id);
      const live = agents.get(host.id);
      let ask = this.#asks.get(host.id);
      if (!host.online) {
        if (ask) clearTimeout(ask.timer);
        this.#asks.delete(host.id);
      } else if (!ask) {
        this.#asks.set(host.id, (ask = { status: 'loading', busy: false, again: false, askedAt: 0, seen: '', timer: undefined }));
        void this.#ask(host.id);
      } else if (ask.status === 'ok' && ask.seen !== activity.get(host.id)) this.#askSoon(host.id, ask);
      if (ask) ask.seen = activity.get(host.id) ?? '';
      const part = known?.parts[this.days];
      const status = !host.online ? 'offline' : ask!.status;
      if (ask?.error) errors[host.id] = ask.error;
      waiting ||= status === 'loading' && !part;
      return {
        id: host.id,
        name: host.name,
        // Numbers from a moment ago do until the new ones are here.
        status: status === 'loading' && part ? 'ok' : status,
        part: status === 'old' ? undefined : part,
        at: known?.at,
        agents: live ?? (host.online ? [] : (known?.agents ?? [])),
        projects: { ...known?.projects, ...projects.get(host.id) },
      };
    });
    const patience = this.#openedAt + PATIENCE_MS - performance.now();
    if (waiting && patience > 0) return this.#buildSoon(patience);
    this.#builtAt = performance.now();
    this.errors = errors;
    this.all = build(hosts, this.days, now);
  }

  #askSoon(host: string, ask: Ask) {
    if (ask.timer !== undefined) return;
    // A second for the log to have it.
    const wait = Math.max(ask.askedAt + ASK_MS - performance.now(), 1_000);
    ask.timer = window.setTimeout(() => {
      ask.timer = undefined;
      void this.#ask(host);
    }, wait);
  }

  async #ask(host: string) {
    const ask = this.#asks.get(host);
    if (!ask) return;
    if (ask.busy) {
      ask.again = true;
      return;
    }
    const days = this.days;
    ask.busy = true;
    ask.askedAt = performance.now();
    try {
      const part = await fleet.call('insights.swarm', { days }, host, TIMEOUT_MS);
      const known = this.#hosts.get(host);
      this.#hosts.set(host, { agents: [], projects: {}, ...known, at: Date.now(), parts: { ...known?.parts, [days]: part } });
      if (ask.status !== 'ok' && performance.now() - this.#openedAt < SETTLE_MS) this.epoch++;
      ask.status = 'ok';
      ask.error = undefined;
    } catch (err) {
      const code = err instanceof RpcError ? err.code : '';
      ask.status = code === 'unknown_method' ? 'old' : 'failed';
      ask.error = err instanceof Error ? err.message : String(err);
      if (ask.status === 'failed' && this.#asks.get(host) === ask) {
        clearTimeout(ask.timer);
        ask.timer = window.setTimeout(() => {
          ask.timer = undefined;
          void this.#ask(host);
        }, RETRY_MS);
      }
    }
    ask.busy = false;
    if (this.#asks.get(host) !== ask) return;
    if (ask.again) {
      ask.again = false;
      this.#askSoon(host, ask);
    }
    this.#tick++;
  }

  /** Keeps what linked hosts said last, for when one is offline on the next visit. */
  #remember() {
    for (const host of [...this.#hosts.keys()]) if (!fleet.hosts[host]) this.#hosts.delete(host);
    for (const [id, known] of this.#hosts) {
      if (!fleet.hosts[id]?.online) continue;
      const agents = Object.values(fleet.agents).filter((a) => a.hostId === id);
      known.agents = agents.map(liveAgent);
      known.projects = Object.fromEntries(Object.values(fleet.projects).filter((p) => p.hostId === id).map((p) => [p.id, p.name]));
    }
    try {
      localStorage.setItem(HOSTS_KEY, JSON.stringify(Object.fromEntries([...this.#hosts].filter(([id]) => id !== fleet.homeId))));
    } catch {
      /* storage unavailable or full: an offline host is then only named */
    }
  }
}

export const source = new SwarmSource();
