// Fleet store: every host, project, agent, pending request and browser profile the home daemon
// can see, kept current from events. Entities from peers are keyed `${hostId}:${id}`.

import { Client, RpcError, type ConnState } from './client';
import { Pulse, slowNotice } from './pulse';
import { notify, notifyFinished, notifySilently } from './notify.svelte';
import { QuotaNews } from './quotaNews';
import type {
  AgentDetail,
  AgentSummary,
  Board,
  BrowserProfileInfo,
  Coordinator,
  CoordinatorRules,
  FleetRole,
  FleetState,
  ImproverCosts,
  ImproverState,
  HostInfo,
  HostStats,
  ImageInput,
  Method,
  ModelInfo,
  Need,
  ParamsOf,
  Project,
  ProviderUsage,
  QuotaUsage,
  ResultOf,
  Schedule,
  SecretInfo,
  SlashCommand,
  TerminalInfo,
  TimelineItem,
  UiRequest,
  UiResponse,
  WaitTarget,
} from './protocol';
import { href } from './router.svelte';
import { now, seconds } from './clock.svelte';
import { agentState, delegation, limitEnd, namedRole, STATE_LABEL, type Delegation } from './status';
import { dayStart, dueTitle, isUrgent, type NeedsItem } from './needs';
import { waitLine } from './wait';
import { parseError } from './providerError';
import { clientId, device } from './track';
import type { Draft, ImageChip } from './ui.svelte';
import type { PromptContext } from './protocol';

export const key = (host: string, id: string) => `${host}:${id}`;

const TIMELINE_PAGE = 120;
const TIMELINE_CACHE = 8;
/** How long a delivered prompt may stay unconfirmed once its agent is idle again. */
const OUTBOX_GRACE = 2000;
/** How long the first view waits for linked hosts before it shows what there is. */
const LINKED_MS = 1000;
/** A host that did not answer everything is asked again after this. */
const RELOAD_MS = 5000;

export type PromptMode = 'auto' | 'steer' | 'followUp';

/**
 * A prompt sent from this client, shown provisionally until omp confirms it: in the transcript
 * (`auto`: a new turn) or in the queued strip (`steer`/`followUp` while the agent runs).
 */
export interface Outgoing {
  id: number;
  message: string;
  images: ImageInput[];
  /** One-line form: the message plus `[N images]`. omp's `user` item matches it with its `images`
   *  counted the same way (daemons before `TimelineItem.images` put the marker into the text). */
  text: string;
  /** What the composer held, for Edit. */
  draft: Draft;
  mode: PromptMode;
  /** The composer's choice between a fresh session and the agent's context. */
  context?: PromptContext;
  target: 'transcript' | 'queue';
  /** `sent`: the daemon accepted it; its `user` item (or queue entry) has not arrived yet. */
  state: 'sending' | 'sent' | 'failed';
  error?: string;
  /** When it was sent (`sending`) or accepted (`sent`). */
  sentAt: number;
}

let outgoingSeq = 1;

/** One agent's transcript: loaded lazily, paginated backwards, live-updated from events. */
export class Timeline {
  items = $state<TimelineItem[]>([]);
  hasMore = $state(false);
  loading = $state(false);
  loaded = $state(false);
  error = $state<string | null>(null);

  readonly host: string;
  readonly id: string;
  #fleet: Fleet;
  #index = new Map<string, number>();
  /** Events that arrived while the first page was in flight. */
  #backlog: ((t: Timeline) => void)[] | null = null;

  constructor(fleet: Fleet, host: string, id: string) {
    this.#fleet = fleet;
    this.host = host;
    this.id = id;
  }

  async load(): Promise<void> {
    this.loading = true;
    this.error = null;
    this.#backlog = [];
    try {
      const page = await this.#fleet.call('agents.timeline', { id: this.id, limit: TIMELINE_PAGE }, this.host);
      this.items = page.items;
      this.hasMore = page.hasMore;
      this.#reindex();
      this.loaded = true;
      const backlog = this.#backlog;
      this.#backlog = null;
      for (const apply of backlog) apply(this);
    } catch (err) {
      this.#backlog = null;
      this.error = err instanceof Error ? err.message : String(err);
    } finally {
      this.loading = false;
    }
  }

  /** Loads the page before the oldest loaded item. Resolves to the number of items added. */
  async loadOlder(): Promise<number> {
    if (!this.hasMore || this.loading || !this.items.length) return 0;
    this.loading = true;
    try {
      const before = this.items[0].seq;
      const page = await this.#fleet.call('agents.timeline', { id: this.id, before, limit: TIMELINE_PAGE }, this.host);
      const fresh = page.items.filter((i) => !this.#index.has(i.id));
      this.items.unshift(...fresh);
      this.hasMore = page.hasMore;
      this.#reindex();
      return fresh.length;
    } catch (err) {
      this.error = err instanceof Error ? err.message : String(err);
      return 0;
    } finally {
      this.loading = false;
    }
  }

  upsert(item: TimelineItem) {
    if (this.#backlog) return void this.#backlog.push((t) => t.upsert(item));
    if (!this.loaded) return;
    const idx = this.#index.get(item.id);
    if (idx !== undefined) {
      item.seq = this.items[idx].seq;
      this.items[idx] = item;
      return;
    }
    const last = this.items.at(-1);
    if (!last || item.seq > last.seq) {
      this.#index.set(item.id, this.items.length);
      this.items.push(item);
      return;
    }
    // Older than the loaded window: paging fetches it (unless everything is loaded already).
    if (item.seq < this.items[0].seq && this.hasMore) return;
    const at = this.items.findIndex((i) => i.seq > item.seq);
    this.items.splice(at, 0, item);
    this.#reindex();
  }

  delta(itemId: string, text: string) {
    if (this.#backlog) return void this.#backlog.push((t) => t.delta(itemId, text));
    const idx = this.#index.get(itemId);
    if (idx === undefined) return;
    const item = this.items[idx];
    item.text = (item.text ?? '') + text;
  }

  #reindex() {
    this.#index.clear();
    this.items.forEach((it, i) => this.#index.set(it.id, i));
  }
}

export class Fleet {
  client: Client | null = null;
  native = $state(false);
  /** The home daemon over HTTP (`http://host:port`) and its token: the OpenAI-compatible agent API. */
  api = $state<{ base: string; token: string } | null>(null);
  conn = $state<ConnState>('connecting');
  /** True once the first hello completed (initial data present). */
  ready = $state(false);
  homeId = $state('');
  protocol = $state(0);

  hosts = $state<Record<string, HostInfo>>({});
  stats = $state<Record<string, HostStats>>({});
  /** Hosts that are slow to answer now, and what they are busy with once they said so. */
  slow = $state<Record<string, { stats?: HostStats }>>({});
  #pulse = new Pulse({
    ping: (host) => this.#ask('system.ping', undefined, host),
    home: () => this.homeId,
    why: (host) => this.#ask('stats.get', undefined, host),
    slow: (host, stats) => (this.slow[host] = { stats: stats ?? this.slow[host]?.stats }),
    fine: (host) => {
      delete this.slow[host];
      for (const tl of this.#timelines.values()) if (tl.host === host && tl.error && !tl.loading) void tl.load();
    },
  });
  #reloads = new Map<string, number>();
  projects = $state<Record<string, Project>>({});
  agents = $state<Record<string, AgentSummary>>({});
  requests = $state<Record<string, UiRequest[]>>({});
  profiles = $state<Record<string, BrowserProfileInfo>>({});
  details = $state<Record<string, AgentDetail>>({});
  /** Model lists per host; see [`refreshModels`]. */
  models = $state<Record<string, ModelInfo[]>>({});
  #modelLoads = new Map<string, Promise<ModelInfo[]>>();
  /** Kanban boards per `host:projectId`, loaded on demand and kept current by `project.board`. */
  boards = $state<Record<string, Board>>({});
  /** Scheduled runs per `host:projectId`, loaded on demand and kept current by `project.schedules`. */
  schedules = $state<Record<string, Schedule[]>>({});
  /** Coordinators per `host:projectId` (also switched-off ones), loaded with the host and kept
   *  current by `project.coordinator`. */
  coordinators = $state<Record<string, Coordinator>>({});
  /** Hosts whose daemon knows `coordinators.*`. */
  #coordinatorHosts = $state<Record<string, boolean>>({});
  /** `fleet.get` per host (missing: its daemon is too old), kept current by `fleet.updated`. */
  fleets = $state<Record<string, FleetState>>({});
  /** The Fleet Coordinators the hosts name: one, or two that met when hosts were linked. */
  fleetRoles = $derived(namedRoles(this.fleets));
  /** The same for the Improver: `improver.get` per host, kept current by `improver.updated`. */
  improvers = $state<Record<string, ImproverState>>({});
  improverRoles = $derived(latest(namedRoles(this.improvers)));
  /** Counts what changed in the Improver's feed, on any host: the view loads it again. */
  improverChanges = $state(0);
  /** Posts of the Feed and replies in it the user has not seen, per host that keeps one (missing: its daemon is too old). */
  feedNew = $state<Record<string, number>>({});
  feedUnseen = $derived(Object.values(this.feedNew).reduce((a, b) => a + b, 0));
  /** Counts what changed in the Feed, on any host: the view loads it again. */
  feedChanges = $state(0);
  /** Counts changes of what runs, per host: the Feed's view loads that list again. */
  pagesChanges = $state<Record<string, number>>({});
  /** Entries of “Needs you” per `host:id`, open and closed today, kept current by `needs.updated`. */
  needs = $state<Record<string, Need>>({});
  /** Per host whose Coocoo knows them: until when dialogs and stopped agents are put off. */
  needsLater = $state<Record<string, Record<string, number>>>({});
  /** Hosts whose Coocoo takes questions about to-dos (`needs.ask`). */
  needsAsks = $state<Record<string, boolean>>({});
  /** The entry whose time is near, of which the user was just reminded. */
  reminder = $state.raw<Need | null>(null);
  #loaded = $state<Record<string, boolean>>({});
  /** Counts changes of each host's Forum (`forum.*` events): views showing it load again. */
  forumChanges = $state<Record<string, number>>({});
  /** Secrets (names and files, never values) per `host:projectId`, kept current by `project.secrets`. */
  secrets = $state<Record<string, SecretInfo[]>>({});
  /** Slash-command catalogs per `host:agentId`, loaded on demand and kept current by `agent.commands`. */
  commands = $state<Record<string, SlashCommand[]>>({});
  /** `agents.usage` per `host:provider`. */
  usage = $state<Record<string, ProviderUsage>>({});
  /** Terminals per `host:id` (shells and action runs), kept current by `terminal.updated/removed`. */
  terminals = $state<Record<string, TerminalInfo>>({});
  /** Prompts sent from this client that omp has not confirmed yet, per `host:agentId`, oldest first. */
  outbox = $state<Record<string, Outgoing[]>>({});
  /** Items with images (`agents.images`) per `host:agentId`, loaded by the Images tab, kept current by `agent.timeline`. */
  images = $state<Record<string, TimelineItem[]>>({});
  /** Tool items that started subagents (`agents.subagents`) per `host:agentId`, loaded by the Subagents tab, kept current by `agent.timeline`. */
  subagents = $state<Record<string, TimelineItem[]>>({});
  /** Items upserted into `images`/`subagents` while that list (`<list>:host:agentId`) is in
   *  flight; the fetched list may predate them, so they are applied on top of it. */
  #listBacklog = new Map<string, TimelineItem[]>();
  /** The latest picture an agent produced while this client watched: a tool result image by
   *  `name`, or `''` for a refinement (its mocks land on the board). `n` counts arrivals. */
  imageArrived = $state<{ key: string; name: string; n: number } | null>(null);
  /** Images already announced per item (a task call gains its subagents' images one by one). */
  #announced = new Map<string, number>();
  #outboxTimers = new Map<string, number>();
  /** `user` item ids seen per agent: only a new one confirms a prompt (not a re-sent update). */
  #seenUser = new Map<string, Set<string>>();
  /** Local receipt time per `usage` key (hosts' clocks may differ). */
  #usageAt = new Map<string, number>();
  /** `quota.usage` by host. */
  quota = $state<Record<string, QuotaUsage[]>>({});
  #quotaNews = new QuotaNews();
  #usageLoads = new Map<string, Promise<ProviderUsage>>();
  /** Project icon and persona avatar data URLs per `host:id:path:modified` / `persona:host:id:path:…`. */
  projectIcons = $state<Record<string, string>>({});
  #iconLoads = new Set<string>();
  /** Sidebar host filter; `null` = all hosts. */
  hostFilter = $state<string | null>(null);

  hostList = $derived(
    Object.values(this.hosts).sort((a, b) => {
      if (a.kind === 'local' !== (b.kind === 'local')) return a.kind === 'local' ? -1 : 1;
      return a.name.localeCompare(b.name);
    }),
  );

  projectList = $derived(
    Object.values(this.projects)
      .filter((p) => !this.hostFilter || p.hostId === this.hostFilter)
      .sort((a, b) => a.name.localeCompare(b.name)),
  );

  agentList = $derived(
    Object.values(this.agents)
      .filter((a) => !this.hostFilter || a.hostId === this.hostFilter)
      .sort((a, b) => b.lastActivityAt - a.lastActivityAt),
  );

  /** Everything that waits for the user on the shown hosts; `needs.ts` puts it in order. */
  needsItems = $derived.by(() => {
    const out: NeedsItem[] = [];
    // The copies of a dialog passed on to other chats, by the original's id: listed once.
    const copies = new Map<string, NeedsItem['note'] & object>();
    for (const [k, list] of Object.entries(this.requests)) {
      for (const r of list) if (r.relay) copies.set(r.relay.requestId, { text: r.relay.note ?? '', from: this.agents[k] });
    }
    for (const a of this.agentList) {
      const reqs = this.requests[key(a.hostId, a.id)] ?? [];
      const later = this.needsLater[a.hostId] ?? {};
      const offline = !this.hosts[a.hostId]?.online;
      for (const r of reqs) {
        if (r.relay && this.requests[key(r.relay.hostId ?? a.hostId, r.relay.agentId)]?.some((o) => o.id === r.relay?.requestId)) continue;
        const note = r.relay ? { text: r.relay.note ?? '', from: a } : copies.get(r.id);
        out.push({ key: `r:${r.id}`, kind: 'question', host: a.hostId, ts: r.createdAt, request: r, agent: a, note, until: later[`request:${r.id}`], offline });
      }
      if (!reqs.length && agentState(a) === 'error') {
        out.push({ key: `a:${a.hostId}:${a.id}`, kind: 'stopped', host: a.hostId, ts: a.lastActivityAt, agent: a, until: later[`agent:${a.id}`], offline });
      }
    }
    for (const [k, need] of Object.entries(this.needs)) {
      const host = splitKey(k)[0];
      if (need.closed || (this.hostFilter && host !== this.hostFilter)) continue;
      out.push({ key: `n:${k}`, kind: need.kind, host, ts: need.createdAt, need, agent: this.agents[key(host, need.author.id)], until: need.snoozedUntil, offline: !this.hosts[host]?.online });
    }
    return out;
  });

  /** Entries closed today, the latest first. */
  needsDone = $derived.by(() => {
    const today = dayStart(now.value);
    return Object.values(this.needs)
      .filter((n) => n.closed && n.closed.at >= today && (!this.hostFilter || n.hostId === this.hostFilter))
      .sort((a, b) => b.closed!.at - a.closed!.at);
  });

  /** Agents that finished a turn nobody has read yet. */
  finished = $derived(this.agentList.filter((a) => agentState(a) === 'review'));

  needsCount = $derived(this.needsItems.length);
  needsUrgent = $derived(this.needsItems.some(isUrgent));

  #timelines = new Map<string, Timeline>();
  #statsWatchers = 0;
  #watchingStats = new Set<string>();
  #detailTimers = new Map<string, number>();

  start(wsUrl: string, token: string, native: boolean) {
    this.native = native;
    this.api = { base: wsUrl.replace(/^ws/, 'http').replace(/\/ws(\?.*)?$/, ''), token };
    const c = new Client(wsUrl, token);
    this.client = c;
    c.onState((s) => {
      this.conn = s;
      if (s !== 'open') this.#watchingStats.clear();
    });
    c.onOpen(() => void this.#hello());
    document.addEventListener('visibilitychange', () => this.#syncStatsWatch());
    this.#wire(c);
    c.connect();
  }

  call<M extends Method>(method: M, params?: ParamsOf<M>, host?: string, timeout?: number): Promise<ResultOf<M>> {
    const answer = this.#ask(method, params, host, timeout);
    this.#pulse.watch(host || this.homeId, answer);
    return answer;
  }

  #ask<M extends Method>(method: M, params?: ParamsOf<M>, host?: string, timeout?: number): Promise<ResultOf<M>> {
    if (!this.client) return Promise.reject(new Error('not connected'));
    return this.client.call(method, params, { host: host && host !== this.homeId ? host : undefined, timeout });
  }

  /** What to say about slow answers; those of linked hosts come over the home daemon. */
  slowNotices = $derived.by(() => {
    const hosts = this.slow[this.homeId] ? [this.homeId] : Object.keys(this.slow).filter((h) => this.hosts[h]?.online);
    return hosts.map((h) =>
      slowNotice(this.hosts[h]?.name ?? 'Coocoo', h === this.homeId ? undefined : this.hosts[this.homeId]?.name, this.slow[h].stats, (k) => (k === 'daemon' ? 'Coocoo' : k.startsWith('browser:') ? 'browser' : this.agents[key(h, k)] && this.nameOf(this.agents[key(h, k)]))),
    );
  });

  /** Fire-and-forget call (high-rate input forwarding); failures are ignored. */
  send<M extends Method>(method: M, params: ParamsOf<M>, host?: string): void {
    this.call(method, params, host).catch(() => {});
  }

  /** Answers a pending request and takes it off the list at once (`agent.requestResolved` follows). */
  async respond(host: string, request: UiRequest, response: UiResponse): Promise<void> {
    await this.call('agents.respond', { id: request.agentId, requestId: request.id, response }, host);
    this.dropRequest(host, request);
  }

  dropRequest(host: string, request: UiRequest): void {
    const list = this.requests[key(host, request.agentId)];
    const i = list?.findIndex((r) => r.id === request.id) ?? -1;
    if (list && i >= 0) list.splice(i, 1);
  }

  // ─── Needs you ──────────────────────────────────────────────────────────────────────────────

  /** Whether the host's daemon keeps entries and what was put off (older ones do not). */
  needsSupported(host: string): boolean {
    return !!this.needsLater[host];
  }

  /** Whether the host has answered what it knows since it was last seen. */
  hostLoaded(host: string): boolean {
    return !!this.#loaded[host];
  }

  #putNeed(host: string, need: Need) {
    this.needs[key(host, need.id)] = need;
  }

  async answerNeed(need: Need, answer: string): Promise<void> {
    this.#putNeed(need.hostId, await this.call('needs.answer', { id: need.id, answer }, need.hostId));
  }

  /** The entry stays open; the agent answers by changing it. */
  async askAboutNeed(need: Need, what: 'doIt' | 'how' | 'text', text?: string): Promise<void> {
    this.#putNeed(need.hostId, await this.call('needs.ask', { id: need.id, what, text }, need.hostId));
  }

  async closeNeed(need: Need): Promise<void> {
    this.#putNeed(need.hostId, await this.call('needs.close', { id: need.id }, need.hostId));
  }

  async reopenNeed(need: Need): Promise<void> {
    this.#putNeed(need.hostId, await this.call('needs.reopen', { id: need.id }, need.hostId));
  }

  /** `calm`: not urgent any more; else it is still relevant. */
  async touchNeed(need: Need, calm = false): Promise<void> {
    this.#putNeed(need.hostId, await this.call('needs.update', { id: need.id, ...(calm ? { urgent: '' } : {}) }, need.hostId));
  }

  /** Puts `item` off until then, or (without) back. */
  async snooze(item: NeedsItem, until?: number): Promise<void> {
    const id = item.need ? { id: item.need.id } : item.request ? { requestId: item.request.id } : { agentId: item.agent?.id };
    await this.call('needs.snooze', { ...id, until }, item.host);
  }

  /** Somebody looks at the list: every host looks for merged pull requests. */
  checkNeeds() {
    for (const host of Object.keys(this.needsLater)) if (this.hosts[host]?.online) this.send('needs.check', {}, host);
  }

  // ─── Lookups ────────────────────────────────────────────────────────────────────────────────

  host(id: string): HostInfo | undefined {
    return this.hosts[id];
  }

  project(host: string, id: string | undefined): Project | undefined {
    return id ? this.projects[key(host, id)] : undefined;
  }

  agent(host: string, id: string): AgentSummary | undefined {
    return this.agents[key(host, id)];
  }

  /** What `a` is called wherever one name has to do. */
  nameOf(a: AgentSummary): string {
    return namedRole(a, this.project(a.hostId, a.projectId)?.name).name;
  }

  /** A project's agents, latest activity first; its coordinator leads. */
  agentsOf(host: string, projectId: string): AgentSummary[] {
    return coordinatorFirst(this.agentList.filter((a) => a.hostId === host && a.projectId === projectId));
  }

  /** The project's coordinator record, also while it is switched off. */
  coordinator(host: string, projectId: string | undefined): Coordinator | undefined {
    return projectId ? this.coordinators[key(host, projectId)] : undefined;
  }

  /** Whether the host's daemon has coordinators (older ones do not). */
  coordinatorsSupported(host: string): boolean {
    return !!this.#coordinatorHosts[host];
  }

  /** The run of project action `actionId` started for directory `base` on `host`, if any. */
  actionRun(host: string, projectId: string, actionId: string, base: string): TerminalInfo | undefined {
    let found: TerminalInfo | undefined;
    for (const [k, t] of Object.entries(this.terminals)) {
      const a = t.action;
      if (!a || a.projectId !== projectId || a.actionId !== actionId || a.base !== base || !k.startsWith(`${host}:`)) continue;
      if (!found || t.createdAt > found.createdAt) found = t;
    }
    return found;
  }

  childrenOf(host: string, id: string): AgentSummary[] {
    return Object.values(this.agents).filter((a) => a.hostId === host && a.parentId === id);
  }

  /** The agents working for `a`: those it handed work to and is owed a report by. */
  delegation(a: AgentSummary): Delegation | undefined {
    const passedOn = new Set((this.requests[key(a.hostId, a.id)] ?? []).flatMap((r) => (r.relay ? [r.relay.agentId] : [])));
    return delegation(a, (id) => this.agents[key(a.hostId, id)] ?? Object.values(this.agents).find((x) => x.id === id), passedOn);
  }

  /** The Coocoo agent an agent of `host` waits for. */
  awaited(host: string | undefined, t: WaitTarget): AgentSummary | undefined {
    return t.kind === 'agent' ? this.agents[key(t.host ?? host ?? '', t.id)] : undefined;
  }

  awaitedName(host: string | undefined, t: WaitTarget): string | undefined {
    const a = this.awaited(host, t);
    return a && this.nameOf(a);
  }

  /** "Waiting for cargo test · 2:14" (ticking) while `a` works and waits for something. */
  waitLine(a: AgentSummary): string | undefined {
    if (!a.wait || agentState(a) !== 'working') return undefined;
    return waitLine(a.wait, (t) => this.awaitedName(a.hostId, t), seconds.value);
  }

  /** The state of an agent in words: "Paused until 01:30". */
  stateLabel(a: AgentSummary): string {
    const state = agentState(a);
    if (state === 'error' && a.refused) return 'Refused';
    return state === 'paused' ? `Paused until ${limitEnd(a.paused!.until, now.value)}` : STATE_LABEL[state];
  }

  /** The Coocoo agents an agent started (`parentId`) and those it handed work to (`awaiting`). */
  delegatesOf(host: string, id: string): AgentSummary[] {
    const awaiting = new Set(this.agents[key(host, id)]?.awaiting ?? []);
    return Object.values(this.agents).filter((a) => (a.hostId === host && a.parentId === id) || awaiting.has(a.id));
  }

  /** Timeline for an agent; created and loaded on first access, LRU-evicted beyond a few. */
  timeline(host: string, id: string): Timeline {
    const k = key(host, id);
    let tl = this.#timelines.get(k);
    if (tl) {
      this.#timelines.delete(k);
      this.#timelines.set(k, tl);
      return tl;
    }
    tl = new Timeline(this, host, id);
    this.#timelines.set(k, tl);
    if (this.#timelines.size > TIMELINE_CACHE) {
      const oldest = this.#timelines.keys().next().value;
      if (oldest !== undefined) this.#timelines.delete(oldest);
    }
    // Deferred: callers may be inside a `$derived`, where state writes are not allowed.
    queueMicrotask(() => void tl.load());
    return tl;
  }

  /** Fetches (or refreshes) the full agent detail: todos, queued messages, requests. */
  async loadDetail(host: string, id: string): Promise<void> {
    try {
      const d = await this.call('agents.get', { id }, host);
      const k = key(host, id);
      this.details[k] = d;
      this.agents[k] = d.summary;
      this.requests[k] = d.requests;
      this.#settleQueued(k, d);
    } catch (err) {
      console.warn('agents.get failed', err);
    }
  }

  /** Fetches (or refreshes) the items of an agent's timeline that carry images. */
  loadImages(host: string, id: string): Promise<void> {
    return this.#loadList('images', key(host, id), () => this.call('agents.images', { id }, host));
  }

  /** Fetches (or refreshes) the tool items of an agent's timeline that started subagents. */
  loadSubagents(host: string, id: string): Promise<void> {
    return this.#loadList('subagents', key(host, id), () => this.call('agents.subagents', { id }, host));
  }

  /** Loads a list (`images`, `subagents`); the newest load wins. Items that arrive while it is in
   *  flight are kept: the host may have read its list before them. */
  async #loadList(list: 'images' | 'subagents', k: string, fetch: () => Promise<TimelineItem[]>) {
    const lk = `${list}:${k}`;
    const backlog: TimelineItem[] = [];
    this.#listBacklog.set(lk, backlog);
    try {
      const items = await fetch();
      if (this.#listBacklog.get(lk) !== backlog) return;
      for (const item of backlog) upsertInto(items, item);
      this[list][k] = items;
    } finally {
      if (this.#listBacklog.get(lk) === backlog) this.#listBacklog.delete(lk);
    }
  }

  /** Keeps a loaded (or loading) list current with an upserted item it holds. */
  #upsertInto(list: 'images' | 'subagents', k: string, item: TimelineItem) {
    this.#listBacklog.get(`${list}:${k}`)?.push(item);
    const items = this[list][k];
    if (items) upsertInto(items, item);
  }

  /** Reloads the lists of a host's agents loaded so far: events may have been missed while offline. */
  #reloadLists(host: string) {
    for (const list of ['images', 'subagents'] as const) {
      for (const k of Object.keys(this[list])) {
        if (!k.startsWith(`${host}:`)) continue;
        if (!this.agents[k]) {
          delete this[list][k];
          continue;
        }
        const [, id] = splitKey(k);
        (list === 'images' ? this.loadImages(host, id) : this.loadSubagents(host, id)).catch(() => {});
      }
    }
  }

  /** Keeps a loaded image list current and announces pictures the agent (or its subagents) produced. */
  #noteImages(k: string, item: TimelineItem) {
    // A running task call gains its subagents' images while it is still partial.
    const n = item.images?.length ?? 0;
    if (n) this.#upsertInto('images', k, item);
    const tool = item.tool;
    if (!tool || (item.partial && !n)) return;
    // A refinement counts when it attaches mocks (its arguments may be cut off before them).
    const mocks = tool.name === 'kanban_refine' && tool.status === 'ok' && /"attachments"\s*:\s*\[\s*"/.test(tool.args);
    const id = `${k}:${item.id}`;
    const seen = this.#announced.get(id);
    if (n ? n <= (seen ?? 0) : !mocks || seen !== undefined) return;
    this.#announced.set(id, n);
    this.imageArrived = { key: k, name: item.images?.at(-1)?.name ?? '', n: (this.imageArrived?.n ?? 0) + 1 };
  }

  // ─── Outbox (optimistic prompts) ────────────────────────────────────────────────────────────

  /** Sends a prompt, shown provisionally until omp confirms it; failures stay for Retry/Edit. */
  sendPrompt(host: string, agentId: string, out: { message: string; images: ImageInput[]; draft: Draft; context?: PromptContext }, mode: PromptMode) {
    const entry = this.#addOutgoing(key(host, agentId), { ...out, mode, state: 'sending' });
    void this.#deliver(host, agentId, entry);
  }

  /** Records the first prompt of an agent `agents.create` started (already accepted). */
  noteSent(host: string, agentId: string, message: string, images: ImageChip[] = []) {
    const k = key(host, agentId);
    const draft = { text: message, images, elements: [], files: [] };
    this.#addOutgoing(k, { message, images: images.map((i) => i.image), draft, mode: 'auto', state: 'sent' });
    this.#sweepSoon(k);
  }

  retry(agentKey: string, id: number) {
    const e = this.outbox[agentKey]?.find((x) => x.id === id);
    if (!e || e.state !== 'failed') return;
    e.state = 'sending';
    e.error = undefined;
    e.sentAt = Date.now();
    const [host, agentId] = splitKey(agentKey);
    void this.#deliver(host, agentId, id);
  }

  discard(agentKey: string, id: number) {
    this.#dropWhere(agentKey, (e) => e.id === id);
  }

  #addOutgoing(k: string, e: Omit<Outgoing, 'id' | 'text' | 'target' | 'sentAt'>): number {
    const id = outgoingSeq++;
    const n = e.images.length;
    const text = [e.message.trim(), n ? `[${n} image${n === 1 ? '' : 's'}]` : ''].filter(Boolean).join('\n');
    // Through the store, so the push hits the reactive proxy rather than a raw literal.
    if (!this.outbox[k]) this.outbox[k] = [];
    this.outbox[k].push({ ...e, id, text, target: e.mode === 'auto' ? 'transcript' : 'queue', sentAt: Date.now() });
    return id;
  }

  async #deliver(host: string, agentId: string, id: number) {
    const k = key(host, agentId);
    const e = this.outbox[k]?.find((x) => x.id === id);
    if (!e) return;
    const params = { id: agentId, message: e.message, mode: e.mode, images: e.images.length ? $state.snapshot(e.images) : undefined, context: e.context };
    const queue = e.target === 'queue';
    try {
      await this.call('agents.prompt', params, host, 60_000);
      // Already confirmed, discarded or failed (the agent errored) meanwhile: nothing to do.
      const cur = this.outbox[k]?.find((x) => x.id === id);
      if (cur?.state === 'sending') {
        cur.state = 'sent';
        cur.sentAt = Date.now();
        this.#sweepSoon(k);
      }
      if (queue) this.#scheduleDetail(host, agentId);
    } catch (err) {
      const cur = this.outbox[k]?.find((x) => x.id === id);
      if (cur?.state !== 'sending') return;
      cur.state = 'failed';
      cur.error = `Not sent: ${err instanceof Error ? err.message : String(err)}`;
    }
  }

  /** Confirms a provisional prompt with a `user` item omp just produced. */
  #settleItem(k: string, item: TimelineItem) {
    if (item.kind !== 'user') return;
    // Ids, not seqs: the echo of a slash command has a seq below the output it precedes.
    let seen = this.#seenUser.get(k);
    if (!seen) this.#seenUser.set(k, (seen = new Set()));
    if (seen.has(item.id)) return;
    seen.add(item.id);
    const list = this.outbox[k];
    if (!list?.length) return;
    // The same text first (also a failed entry: its call timed out, but the daemon took it);
    // else the oldest open turn prompt (omp may have expanded a skill or template).
    const n = item.images?.length ?? 0;
    const text = [(item.text ?? '').trim(), n ? `[${n} image${n === 1 ? '' : 's'}]` : ''].filter(Boolean).join('\n');
    let i = list.findIndex((e) => e.text === text);
    if (i < 0) i = list.findIndex((e) => e.target === 'transcript' && e.state !== 'failed');
    if (i < 0) return;
    list.splice(i, 1);
    if (!list.length) delete this.outbox[k];
  }

  /** Drops provisional prompts the agent's queue now shows. */
  #settleQueued(k: string, d: AgentDetail) {
    if (!this.outbox[k]?.length) return;
    const queued = new Set([...d.queuedSteering, ...d.queuedFollowUp].map((t) => t.trim()));
    if (queued.size) this.#dropWhere(k, (e) => queued.has(e.text) || (!!e.message && queued.has(e.message.trim())));
  }

  #dropWhere(k: string, pred: (e: Outgoing) => boolean) {
    const list = this.outbox[k];
    if (!list) return;
    const keep = list.filter((e) => !pred(e));
    if (keep.length === list.length) return;
    if (keep.length) this.outbox[k] = keep;
    else delete this.outbox[k];
  }

  /** Safety net: accepted prompts still unconfirmed once the agent idled for a grace period go. */
  #sweepSoon(k: string) {
    clearTimeout(this.#outboxTimers.get(k));
    if (!this.outbox[k]?.some((e) => e.state === 'sent')) return;
    this.#outboxTimers.set(
      k,
      setTimeout(() => {
        this.#outboxTimers.delete(k);
        const status = this.agents[k]?.status;
        if (status !== 'idle' && status !== 'hibernated') return;
        const cutoff = Date.now() - OUTBOX_GRACE;
        this.#dropWhere(k, (e) => e.state === 'sent' && e.sentAt <= cutoff);
        this.#sweepSoon(k);
      }, OUTBOX_GRACE),
    );
  }

  /** The agent failed before confirming: open prompts become failed (Retry/Edit/Discard). */
  #failOpen(k: string, error: string | undefined) {
    for (const e of this.outbox[k] ?? []) {
      if (e.state === 'failed') continue;
      e.state = 'failed';
      e.error = `Agent failed${error ? `: ${parseError(error).title}` : ''}`;
    }
  }

  /** An agent's slash commands, fetched once; updates arrive as `agent.commands` events. */
  async loadCommands(host: string, agentId: string): Promise<SlashCommand[]> {
    const k = key(host, agentId);
    const cached = this.commands[k];
    if (cached) return cached;
    const list = await this.call('agents.commands', { id: agentId }, host, 30_000);
    this.commands[k] = list;
    return list;
  }

  /** Load a project's board; later changes arrive as `project.board` events. */
  async loadBoard(host: string, projectId: string): Promise<Board> {
    const k = key(host, projectId);
    const board = await this.call('boards.get', { projectId }, host);
    this.boards[k] = board;
    return board;
  }

  /** Load a project's schedules; later changes arrive as `project.schedules` events. */
  async loadSchedules(host: string, projectId: string): Promise<Schedule[]> {
    const list = await this.call('schedules.list', { projectId }, host);
    this.schedules[key(host, projectId)] = list;
    return list;
  }

  /** Load a project's secrets (without values); later changes arrive as `project.secrets` events. */
  async loadSecrets(host: string, projectId: string): Promise<SecretInfo[]> {
    const list = await this.call('secrets.list', { projectId }, host);
    this.secrets[key(host, projectId)] = list;
    return list;
  }

  /** Sets up, switches or changes a project's coordinator (`coordinators.set`). */
  async setCoordinator(host: string, params: ParamsOf<'coordinators.set'>): Promise<Coordinator> {
    return this.#putCoordinator(host, await this.call('coordinators.set', params, host, 60_000));
  }

  /** Starts a round of the project's coordinator now. */
  async runCoordinator(host: string, projectId: string): Promise<Coordinator> {
    return this.#putCoordinator(host, await this.call('coordinators.run', { projectId }, host, 60_000));
  }

  /** The project's rules file for its coordinator. */
  coordinatorRules(host: string, projectId: string): Promise<CoordinatorRules> {
    return this.call('coordinators.rules', { projectId }, host);
  }

  saveCoordinatorRules(host: string, projectId: string, text: string): Promise<CoordinatorRules> {
    return this.call('coordinators.rulesSave', { projectId, text }, host);
  }

  /** Makes a project's coordinator the Fleet Coordinator, or an ordinary one again. */
  async setFleetRole(host: string, projectId: string, enabled: boolean): Promise<void> {
    this.fleets[host] = await this.call('fleet.set', { projectId, enabled }, host, 90_000);
  }

  /** Switches a Fleet Coordinator off; one out of reach is released by the hosts that follow it. */
  async endFleetRole(role: FleetRole): Promise<void> {
    if (this.hosts[role.hostId]?.online) return this.setFleetRole(role.hostId, role.projectId, false);
    for (const [host, s] of Object.entries(this.fleets)) {
      if (s.role?.agentId === role.agentId && this.hosts[host]?.online) this.fleets[host] = await this.call('fleet.release', undefined, host);
    }
  }

  /** Where the Improver runs, ran last, or would run: the daemon this client talks to. */
  get improverHost(): string {
    const ran = Object.keys(this.improvers).find((host) => this.improvers[host].home);
    return this.improverRoles[0]?.hostId ?? ran ?? this.homeId;
  }

  /** The host whose feed to read: the Improver's own, else one with a copy. */
  get improverFeedHost(): string | undefined {
    const there = (host?: string) => !!host && !!this.hosts[host]?.online && !!this.improvers[host];
    const owner = this.improverRoles[0]?.hostId;
    if (there(owner)) return owner;
    const hosts = Object.keys(this.improvers).filter(there);
    const latest = (a: string, b: string) => (this.improvers[b].copyAt ?? 0) - (this.improvers[a].copyAt ?? 0);
    return hosts.find((h) => this.improvers[h].home) ?? hosts.filter((h) => this.improvers[h].copyAt).sort(latest)[0];
  }

  /** The feed is worth a place in the navigation: the Improver is on, or has written something. */
  get improverShown(): boolean {
    return this.improverRoles.length > 0 || Object.values(this.improvers).some((s) => s.posts || s.moving);
  }

  get improverUnseen(): number {
    const host = this.improverFeedHost;
    return (host && this.improvers[host].unseen) || 0;
  }

  /** Switches the Improver on or off, or changes its settings. */
  async setImprover(host: string, params: ParamsOf<'improver.set'>): Promise<void> {
    this.improvers[host] = await this.call('improver.set', params, host, 120_000);
  }

  /** `host` has the Improver go on although its present host cannot be reached. */
  async takeImprover(host: string): Promise<void> {
    this.improvers[host] = await this.call('improver.take', undefined, host, 120_000);
  }

  /** Known costs, at once; `refreshing`: newer ones are being added up. */
  improverCosts(host: string): Promise<ImproverCosts> {
    return this.call('improver.costs', { today: new Date().setHours(0, 0, 0, 0) }, host);
  }

  /** Switches an Improver off; one out of reach is released by the hosts that follow it. */
  async endImprover(role: FleetRole): Promise<void> {
    if (this.hosts[role.hostId]?.online) return this.setImprover(role.hostId, { enabled: false });
    for (const [host, s] of Object.entries(this.improvers)) {
      if (s.role?.agentId === role.agentId && this.hosts[host]?.online) this.improvers[host] = await this.call('improver.release', undefined, host);
    }
  }

  #putCoordinator(host: string, c: Coordinator): Coordinator {
    this.coordinators[key(host, c.projectId)] = c;
    this.#coordinatorHosts[host] = true;
    return c;
  }

  /** Puts a schedule a call returned into its project's list (the `project.schedules` event follows). */
  putSchedule(host: string, s: Schedule) {
    const list = this.schedules[key(host, s.projectId)];
    if (!list) return;
    const i = list.findIndex((x) => x.id === s.id);
    if (i >= 0) list[i] = s;
    else list.push(s);
  }

  /**
   * Fetches the host's model list into `models[host]`, which pickers show (the cached list stays
   * until the fresh one arrives). Called when a picker opens and when a host whose list was
   * loaded (re)connects, so models added by an omp update appear without a reload.
   */
  refreshModels(host: string): Promise<ModelInfo[]> {
    let load = this.#modelLoads.get(host);
    if (!load) {
      load = this.call('agents.models', undefined, host)
        .then((list) => {
          // An unchanged list keeps its identity: an open picker does not re-render.
          const cached = this.models[host];
          if (!cached || JSON.stringify(cached) !== JSON.stringify(list)) this.models[host] = list;
          return list;
        })
        .finally(() => this.#modelLoads.delete(host));
      this.#modelLoads.set(host, load);
    }
    return load;
  }

  /**
   * Data URL of a project's icon, fetched once per icon file version; `undefined` until loaded or
   * when it cannot be read. Safe to call while rendering (state is only written asynchronously).
   */
  projectIcon(p: Project): string | undefined {
    if (!p.icon) return undefined;
    const k = `${key(p.hostId, p.id)}:${p.path}/${p.icon.path}:${p.icon.modified}`;
    const cached = this.projectIcons[k];
    if (cached === undefined && !this.#iconLoads.has(k)) {
      this.#iconLoads.add(k);
      this.call('projects.icon', { id: p.id }, p.hostId)
        .then(({ mime, data }) => (this.projectIcons[k] = `data:${mime};base64,${data}`))
        .catch(() => {});
    }
    return cached;
  }

  /**
   * Data URL of a project's persona avatar, fetched once per persona version (any change of
   * `persona.toml`); `undefined` without one, until loaded or when it cannot be read.
   */
  personaAvatar(p: Project): string | undefined {
    if (!p.persona?.hasAvatar) return undefined;
    const k = `persona:${key(p.hostId, p.id)}:${p.path}:${JSON.stringify(p.persona)}`;
    const cached = this.projectIcons[k];
    if (cached === undefined && !this.#iconLoads.has(k)) {
      this.#iconLoads.add(k);
      this.call('projects.personaAvatar', { id: p.id }, p.hostId)
        .then(({ mime, data }) => (this.projectIcons[k] = `data:${mime};base64,${data}`))
        .catch(() => {});
    }
    return cached;
  }

  /**
   * A provider's quota on `host` with the windows `model` (id within the provider) draws from
   * marked `gating`; refetched once older than `maxAge` (the daemon caches 60 s per provider).
   */
  loadUsage(host: string, provider: string, model: string, maxAge = 60_000): Promise<ProviderUsage> {
    const k = key(host, `${provider}/${model}`);
    const cached = this.usage[k];
    if (cached && Date.now() - (this.#usageAt.get(k) ?? 0) < maxAge) return Promise.resolve(cached);
    let load = this.#usageLoads.get(k);
    if (!load) {
      load = this.call('agents.usage', { provider, model }, host, 40_000)
        .then((u) => {
          this.usage[k] = u;
          this.#usageAt.set(k, Date.now());
          return u;
        })
        .finally(() => this.#usageLoads.delete(k));
      this.#usageLoads.set(k, load);
    }
    return load;
  }

  /** How the providers in use on `host` stand. A host up to 0.27 does not say. */
  loadQuota(host: string) {
    this.call('quota.usage', undefined, host, 60_000).then(
      (q) => (this.quota[host] = q),
      () => {},
    );
  }

  /** Ref-counted `stats.watch`; views showing live stats hold a watch while visible. */
  watchStats(): () => void {
    this.#statsWatchers++;
    this.#syncStatsWatch();
    return () => {
      this.#statsWatchers--;
      this.#syncStatsWatch();
    };
  }

  // ─── Loading ────────────────────────────────────────────────────────────────────────────────

  async #hello() {
    try {
      const hello = await this.call('system.hello', { client: { id: clientId(), device: device() } });
      this.protocol = hello.protocol;
      this.homeId = hello.host.id;
      const hosts: Record<string, HostInfo> = {};
      for (const h of hello.hosts) hosts[h.id] = h;
      hosts[hello.host.id] = hello.host;
      this.hosts = hosts;
      for (const id of Object.keys(this.stats)) if (!hosts[id]) delete this.stats[id];
      await this.call('system.subscribe', { scope: 'all' }).catch(() => {});
      // A linked host that is slow does not keep the others from the screen.
      const linked = hello.hosts.filter((h) => h.online && h.id !== this.homeId).map((h) => this.#loadHost(h.id));
      await this.#loadHost(this.homeId);
      await Promise.race([Promise.all(linked), new Promise((done) => setTimeout(done, LINKED_MS))]);
      this.#pruneHosts();
      for (const tl of this.#timelines.values()) if (tl.loaded || tl.error) void tl.load();
      for (const k of Object.keys(this.details)) {
        const [host, id] = splitKey(k);
        void this.loadDetail(host, id);
      }
      this.ready = true;
      this.#syncStatsWatch();
    } catch (err) {
      console.error('hello failed', err);
      // Too busy to answer; a connection that broke says hello again by itself.
      if (this.conn === 'open') setTimeout(() => this.conn === 'open' && void this.#hello(), RELOAD_MS);
    }
  }

  async #loadHost(host: string) {
    if (this.models[host]) this.refreshModels(host).catch(() => {});
    let missed = false;
    // Each answer is shown as it comes. `null`: the host's daemon is too old to know. No answer: what
    // is known stays, and the host is asked again.
    const load = <M extends Method>(method: M, params: ParamsOf<M> | undefined, show: (result: ResultOf<M> | null) => unknown) =>
      this.call(method, params, host).then(show, (err) => {
        if (err instanceof RpcError && (err.code === 'timeout' || err.code === 'unavailable')) missed = true;
        else return show(null);
      });
    await Promise.all([
      load('projects.list', undefined, (projects) => projects && this.#replace(this.projects, host, projects, (p) => p.id)),
      load('agents.list', undefined, (agents) => agents && this.#showAgents(host, agents)),
      load('browser.profiles', undefined, (profiles) => profiles && this.#replace(this.profiles, host, profiles, (p) => p.id)),
      load('terminal.list', undefined, (terminals) => terminals && this.#replace(this.terminals, host, terminals, (t) => t.id)),
      load('coordinators.list', {}, (coordinators) => {
        this.#coordinatorHosts[host] = !!coordinators;
        this.#replace(this.coordinators, host, coordinators ?? [], (c) => c.projectId);
      }),
      load('fleet.get', undefined, (state) => {
        if (state) this.fleets[host] = state;
        else delete this.fleets[host];
      }),
      load('improver.get', undefined, (state) => {
        if (state) this.improvers[host] = state;
        else delete this.improvers[host];
      }),
      load('needs.list', { closedSince: dayStart(Date.now()) }, (needs) => {
        if (needs) this.needsLater[host] = needs.later;
        else delete this.needsLater[host];
        this.needsAsks[host] = !!needs?.asks;
        this.#replace(this.needs, host, needs?.needs ?? [], (n) => n.id);
      }),
    ]);
    this.call('feed.list', { limit: 1 }, host)
      .then((f) => (this.feedNew[host] = f.unseen + (f.replies ?? 0)))
      .catch(() => delete this.feedNew[host]);
    this.call('stats.get', undefined, host)
      .then((s) => (this.stats[host] = s))
      .catch(() => {});
    clearTimeout(this.#reloads.get(host));
    this.#reloads.delete(host);
    if (missed) this.#reloads.set(host, setTimeout(() => this.conn === 'open' && this.hosts[host]?.online && void this.#loadHost(host), RELOAD_MS));
  }

  async #showAgents(host: string, agents: AgentSummary[]) {
    this.#replace(this.agents, host, agents, (a) => a.id);
    this.#loaded[host] = true;
    for (const k of Object.keys(this.requests)) if (k.startsWith(`${host}:`) && !this.agents[k]) delete this.requests[k];
    const waiting = agents.filter((a) => a.pendingRequests > 0);
    await Promise.all(waiting.map((a) => this.loadDetail(host, a.id)));
    for (const a of agents) if (a.pendingRequests === 0) delete this.requests[key(host, a.id)];
    // Confirmations may have been missed while disconnected.
    for (const k of Object.keys(this.outbox)) if (k.startsWith(`${host}:`)) this.#sweepSoon(k);
    // So may pictures and subagents of the lists the side panel shows.
    this.#reloadLists(host);
  }

  #replace<T>(store: Record<string, T>, host: string, list: T[], id: (v: T) => string) {
    const prefix = `${host}:`;
    const keep = new Set<string>();
    for (const v of list) {
      const k = prefix + id(v);
      keep.add(k);
      store[k] = v;
    }
    for (const k of Object.keys(store)) if (k.startsWith(prefix) && !keep.has(k)) delete store[k];
  }

  /** Drops data of hosts that are gone from the fleet. */
  #pruneHosts() {
    for (const known of [this.fleets, this.improvers, this.needsLater]) for (const host of Object.keys(known)) if (!this.hosts[host]) delete known[host];
    for (const store of [this.projects, this.agents, this.profiles, this.requests, this.details, this.terminals, this.outbox, this.coordinators, this.needs] as Record<string, unknown>[]) {
      for (const k of Object.keys(store)) if (!this.hosts[splitKey(k)[0]]) delete store[k];
    }
  }

  #syncStatsWatch() {
    if (this.conn !== 'open') return;
    // Nobody looks at a hidden tab: let every daemon stop sampling.
    const want = this.#statsWatchers > 0 && document.visibilityState === 'visible';
    for (const h of Object.values(this.hosts)) {
      const on = this.#watchingStats.has(h.id);
      if (want && h.online && !on) {
        this.#watchingStats.add(h.id);
        this.call('stats.watch', { enabled: true }, h.id).catch(() => this.#watchingStats.delete(h.id));
      } else if ((!want || !h.online) && on) {
        this.#watchingStats.delete(h.id);
        if (h.online) this.call('stats.watch', { enabled: false }, h.id).catch(() => {});
      }
    }
  }

  #scheduleDetail(host: string, id: string) {
    const k = key(host, id);
    if (!this.details[k]) return;
    clearTimeout(this.#detailTimers.get(k));
    this.#detailTimers.set(
      k,
      setTimeout(() => {
        this.#detailTimers.delete(k);
        void this.loadDetail(host, id);
      }, 400),
    );
  }

  // ─── Events ─────────────────────────────────────────────────────────────────────────────────

  #wire(c: Client) {
    c.on('host.updated', (h) => {
      const prev = this.hosts[h.id];
      this.hosts[h.id] = h;
      if (h.online && !prev?.online) void this.#loadHost(h.id);
      if (!h.online) delete this.stats[h.id];
      this.#syncStatsWatch();
    });
    c.on('host.removed', ({ id }) => {
      delete this.hosts[id];
      delete this.stats[id];
      this.#watchingStats.delete(id);
      if (this.hostFilter === id) this.hostFilter = null;
      this.#pruneHosts();
    });
    c.on('host.stats', (s, host) => {
      this.stats[s.hostId || host] = s;
    });
    c.on('project.updated', (p, host) => {
      this.projects[key(p.hostId || host, p.id)] = p;
    });
    c.on('project.removed', ({ id }, host) => {
      delete this.projects[key(host, id)];
    });
    c.on('agent.updated', (a, host) => {
      const h = a.hostId || host;
      const k = key(h, a.id);
      const prev = this.agents[k];
      this.agents[k] = a;
      const ended = prev && (prev.status === 'running' || prev.status === 'starting') && a.status !== 'error' && a.unread && !prev.unread;
      // Also when it never got to work: its omp did not start.
      const failed = prev && prev.status !== 'error' && a.status === 'error' && a.unread;
      if (ended || failed) {
        const [text, route] = [`${this.nameOf(a)}${a.preview ? ` — ${a.preview}` : ''}`, href({ name: 'agent', host: h, id: a.id })];
        if (failed) notify('Agent failed', text, route, k);
        else notifyFinished('Ready for review', text, route, k, h);
      }
      if (a.pendingRequests === 0 && this.requests[k]?.length) delete this.requests[k];
      if (a.status === 'error' && prev?.status !== 'error') this.#failOpen(k, a.error);
      else if (a.status === 'idle' || a.status === 'hibernated') this.#sweepSoon(k);
      this.#scheduleDetail(h, a.id);
    });
    c.on('quota.changed', (_, host) => this.loadQuota(host));
    c.on('quota.updated', (said, host) => {
      this.loadQuota(host);
      const news = this.#quotaNews.heard(host, said);
      if (!news) return;
      const { provider, until, agents, over, low, pool } = news.event;
      if (low) return notify(`${provider}: less than 10 % left${pool ? ` for ${pool}` : ''} until ${limitEnd(until)}`, 'Of a window of days. Nothing is held back; work pauses when it is used up.', '#/', `quota:${provider}:low`);
      const who = `${agents.length} agent${agents.length === 1 ? '' : 's'}`;
      if (over) notifySilently(`${provider}: work goes on`, who, '#/', `quota:${provider}`);
      else (news.loud ? notify : notifySilently)(`${provider}: limit reached until ${limitEnd(until)}`, `${who} paused. Coocoo has the work go on by itself then.`, '#/', `quota:${provider}`);
    });
    c.on('agent.removed', ({ id }, host) => {
      const k = key(host, id);
      delete this.agents[k];
      delete this.requests[k];
      delete this.details[k];
      delete this.outbox[k];
      this.#seenUser.delete(k);
      this.#timelines.delete(k);
      delete this.images[k];
      delete this.subagents[k];
    });
    c.on('agent.timeline', ({ agentId, item }, host) => {
      const k = key(host, agentId);
      this.#timelines.get(k)?.upsert(item);
      this.#settleItem(k, item);
      this.#noteImages(k, item);
      if (item.tool?.subagents?.length) this.#upsertInto('subagents', k, item);
    });
    c.on('agent.delta', ({ agentId, itemId, text }, host) => {
      this.#timelines.get(key(host, agentId))?.delta(itemId, text);
    });
    c.on('agent.request', (r, host) => {
      const k = key(host, r.agentId);
      const list = this.requests[k];
      if (!list) this.requests[k] = [r];
      else if (!list.some((x) => x.id === r.id)) list.push(r);
      const a = this.agents[k];
      // A copy of a dialog of this host was announced with the original.
      if (r.relay && !r.relay.hostId) return;
      notify('Agent needs you', a ? this.nameOf(a) : 'An agent is waiting for input', href({ name: 'agent', host, id: r.agentId }), `req:${r.id}`);
    });
    c.on('agent.requestResolved', ({ agentId, requestId }, host) => {
      const k = key(host, agentId);
      const list = this.requests[k];
      if (!list) return;
      const i = list.findIndex((r) => r.id === requestId);
      if (i >= 0) list.splice(i, 1);
      if (!list.length) delete this.requests[k];
    });
    c.on('browser.updated', (p, host) => {
      this.profiles[key(host, p.id)] = p;
    });
    c.on('project.board', ({ projectId, board }, host) => {
      this.boards[key(host, projectId)] = board;
    });
    c.on('project.schedules', ({ projectId, schedules }, host) => {
      this.schedules[key(host, projectId)] = schedules;
    });
    c.on('project.coordinator', (co, host) => {
      this.#putCoordinator(host, co);
    });
    c.on('fleet.updated', (s, host) => {
      this.fleets[host] = s;
    });
    c.on('improver.updated', (s, host) => {
      this.improvers[host] = s;
      this.improverChanges++;
    });
    for (const event of ['improver.post', 'improver.order'] as const) c.on(event, () => this.improverChanges++);
    c.on('feed.changed', ({ unseen, replies }, host) => {
      this.feedNew[host] = unseen + (replies ?? 0);
      this.feedChanges++;
    });
    c.on('pages.changed', (_, host) => (this.pagesChanges[host] = (this.pagesChanges[host] ?? 0) + 1));
    c.on('needs.updated', ({ need, alert, remind, later }, host) => {
      if (later) this.needsLater[host] = later;
      if (!need) return;
      this.#putNeed(host, need);
      if (remind && need.dueAt) {
        this.reminder = need;
        notify(dueTitle(need.dueAt, Date.now()), need.projectName ?? '', '#/', `due:${need.id}`);
      } else if (alert) notify('Urgent: needs you now', need.projectName ?? '', '#/', `urgent:${need.id}`);
    });
    for (const event of ['forum.thread', 'forum.removed', 'forum.settings'] as const) {
      c.on(event, (_, host) => {
        this.forumChanges[host] = (this.forumChanges[host] ?? 0) + 1;
      });
    }
    c.on('project.secrets', ({ projectId, secrets }, host) => {
      this.secrets[key(host, projectId)] = secrets;
    });
    c.on('agent.commands', ({ agentId, commands }, host) => {
      this.commands[key(host, agentId)] = commands;
    });
    c.on('terminal.updated', (t, host) => {
      this.terminals[key(host, t.id)] = t;
    });
    c.on('terminal.removed', ({ id }, host) => {
      delete this.terminals[key(host, id)];
    });
    c.on('system.resync', () => void this.#hello());
  }
}

export function splitKey(k: string): [string, string] {
  const i = k.indexOf(':');
  return [k.slice(0, i), k.slice(i + 1)];
}

/** Whom the hosts name in a role that one agent has at most: each once. */
function namedRoles(states: Record<string, { role?: FleetRole }>): FleetRole[] {
  const roles = new Map<string, FleetRole>();
  for (const [host, { role }] of Object.entries(states)) {
    // Its own host knows best.
    if (role && (role.hostId === host || !roles.has(key(role.hostId, role.agentId)))) roles.set(key(role.hostId, role.agentId), role);
  }
  return [...roles.values()];
}

/** Without records of an Improver that went on on another host since (an offline host's last one). */
function latest(roles: FleetRole[]): FleetRole[] {
  const outdated = (r: FleetRole) => roles.some((o) => r.seat && o.seat?.line === r.seat.line && o.seat.term > r.seat.term);
  return roles.filter((r) => !outdated(r));
}

/** `agents` with coordinators moved to the front, the order otherwise kept. */
export function coordinatorFirst(agents: AgentSummary[]): AgentSummary[] {
  if (!agents.some((a) => a.role === 'coordinator')) return agents;
  return [...agents.filter((a) => a.role === 'coordinator'), ...agents.filter((a) => a.role !== 'coordinator')];
}

/** Replaces the item with `item`'s id in `list`, or appends it. */
function upsertInto(list: TimelineItem[], item: TimelineItem) {
  const i = list.findIndex((x) => x.id === item.id);
  if (i >= 0) list[i] = item;
  else list.push(item);
}

export const fleet = new Fleet();
