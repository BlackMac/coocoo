// The swarm as nodes and edges: what every host counted (`insights.swarm`) put together with the
// agents it has now. Pure computation; ids and numbers come in, no message texts exist here.
//
// Hosts answer on their own time, so a host may be without numbers (still loading, offline, too
// old). Its agents are then drawn from the list of agents, marked as not counted.

import type { AgentState } from '../lib/status';
import type { SwarmPart, SwarmStarter } from '../lib/protocol';

export const PERSON = 'person';
const DAY = 86_400_000;

/** What an agent is in the swarm: how it came to be, or that it coordinates. */
export type Role = 'user' | 'agent' | 'coordinator' | 'schedule' | 'api' | 'unknown';
/** `deleted`: it exists only in the usage log. `unknown`: its host is offline. */
export type NodeState = AgentState | 'deleted' | 'unknown';

/** An agent that exists, as the swarm needs it. */
export interface LiveAgent {
  id: string;
  name: string;
  coordinator: boolean;
  projectId?: string;
  parentId?: string;
  state: AgentState;
  lastActivityAt: number;
}

/** `ok`: it answered; `old`: its Coocoo does not know `insights.swarm`; `failed`: no answer. */
export type HostStatus = 'ok' | 'loading' | 'offline' | 'old' | 'failed';

export interface HostInput {
  id: string;
  name: string;
  status: HostStatus;
  /** Its last answer, also from before it went offline. */
  part?: SwarmPart;
  /** When that answer (or, without one, the list of agents) was fetched. */
  at?: number;
  agents: LiveAgent[];
  /** Project names by id. */
  projects: Record<string, string>;
}

export interface PersonNode {
  type: 'person';
  id: typeof PERSON;
  /** Messages the user wrote. */
  weight: number;
  /** Messages that came through an interface. */
  api: number;
}

export interface HostNode {
  type: 'host';
  id: string;
  label: string;
  /** Agents drawn. */
  count: number;
  status: HostStatus;
  /** The numbers are from a real count (else: only its agents). */
  counted: boolean;
  at?: number;
  /** The usage log begins only here, within the period. */
  since?: number;
  /** The usage log is switched off. */
  logOff: boolean;
}

export interface GroupNode {
  type: 'group';
  /** One project of one host. */
  id: string;
  parent: string;
  label: string;
}

export interface AgentNode {
  type: 'agent';
  id: string;
  parent: string;
  host: string;
  /** Unset: deleted. */
  label?: string;
  role: Role;
  /** Turns. */
  weight: number;
  counted: boolean;
  state: NodeState;
  lastActivity?: number;
  api: number;
  /** Messages from agents no host in the picture knows. */
  strangers: number;
  startedBy?: { id: string; label?: string };
}

export type SwarmNode = PersonNode | HostNode | GroupNode | AgentNode;

/** `message`: `count` messages from `source` to `target`; `started`: `source` started `target`. */
export interface Edge {
  kind: 'message' | 'started';
  source: string;
  target: string;
  count: number;
}

export interface Swarm {
  days: number;
  person: PersonNode;
  hosts: HostNode[];
  groups: GroupNode[];
  agents: AgentNode[];
  edges: Edge[];
}

/** Everything of the last `days` days; `now` is this client's clock. */
export function build(hosts: HostInput[], days: number, now: number): Swarm {
  interface Known {
    host: HostInput;
    live?: LiveAgent;
    part?: SwarmPart['agents'][number];
  }
  const known = new Map<string, Known>();
  for (const host of hosts) {
    for (const live of host.agents) known.set(live.id, { host, live });
    for (const part of host.part?.agents ?? []) {
      const entry = known.get(part.id);
      if (entry) entry.part = part;
      else known.set(part.id, { host, part });
    }
  }

  const drawn = new Set<string>();
  const strangers = new Map<string, number>();
  const edges: Edge[] = [];
  let written = 0;
  let api = 0;
  for (const host of hosts) {
    for (const agent of host.part?.agents ?? []) {
      if (agent.turns || agent.api) drawn.add(agent.id);
      api += agent.api ?? 0;
    }
    for (const { from, to, count } of host.part?.messages ?? []) {
      drawn.add(to);
      if (from === undefined) written += count;
      else if (known.has(from)) drawn.add(from);
      else {
        strangers.set(to, (strangers.get(to) ?? 0) + count);
        continue;
      }
      edges.push({ kind: 'message', source: from ?? PERSON, target: to, count });
    }
    for (const agent of host.agents) {
      const busy = host.status !== 'offline' && (agent.state === 'working' || agent.state === 'needs');
      if (busy || (!host.part && agent.lastActivityAt >= now - days * DAY)) drawn.add(agent.id);
    }
  }

  const groups = new Map<string, GroupNode>();
  const agents: AgentNode[] = [];
  const count = new Map<string, number>();
  // By id, so that the same data make the same picture whichever host answered first.
  for (const id of [...drawn].sort()) {
    const { host, live, part } = known.get(id) ?? {};
    if (!host) continue;
    const projectId = live?.projectId ?? part?.projectId;
    const parent = `${host.id}/${projectId ?? ''}`;
    if (!groups.has(parent)) {
      const label = projectId ? (host.projects[projectId] ?? 'Removed project') : 'No project';
      groups.set(parent, { type: 'group', id: parent, parent: host.id, label });
    }
    count.set(host.id, (count.get(host.id) ?? 0) + 1);
    const starter = part?.parentId ?? live?.parentId;
    const role = roleOf(live, part?.startedBy, starter);
    agents.push({
      type: 'agent',
      id,
      parent,
      host: host.id,
      label: live?.name,
      role,
      weight: part?.turns ?? 0,
      counted: !!host.part,
      state: !live ? 'deleted' : host.status === 'offline' ? 'unknown' : live.state,
      lastActivity: Math.max(part?.last ?? 0, live?.lastActivityAt ?? 0) || undefined,
      api: part?.api ?? 0,
      strangers: strangers.get(id) ?? 0,
      startedBy: starter ? { id: starter, label: known.get(starter)?.live?.name } : undefined,
    });
    if (starter && drawn.has(starter)) edges.push({ kind: 'started', source: starter, target: id, count: 1 });
    else if (!starter && part?.startedBy === 'user') edges.push({ kind: 'started', source: PERSON, target: id, count: 1 });
  }

  return {
    days,
    person: { type: 'person', id: PERSON, weight: written, api },
    hosts: hosts.map((h) => ({
      type: 'host',
      id: h.id,
      label: h.name,
      count: count.get(h.id) ?? 0,
      status: h.status,
      counted: !!h.part,
      at: h.at,
      since: h.part?.logSince !== undefined && h.part.logSince > h.part.from ? h.part.logSince : undefined,
      logOff: h.part?.logEnabled === false,
    })),
    groups: [...groups.values()],
    agents,
    edges,
  };
}

function roleOf(live: LiveAgent | undefined, startedBy: SwarmStarter | undefined, parent: string | undefined): Role {
  if (live?.coordinator || startedBy === 'coordinator') return 'coordinator';
  return startedBy ?? (parent ? 'agent' : 'unknown');
}

/** Only one host, with the user's messages to it. */
export function onlyHost(swarm: Swarm, host: string): Swarm {
  const agents = swarm.agents.filter((a) => a.host === host);
  const ids = new Set<string>([PERSON, ...agents.map((a) => a.id)]);
  const edges = swarm.edges.filter((e) => ids.has(e.source) && ids.has(e.target));
  const weight = edges.reduce((n, e) => n + (e.kind === 'message' && e.source === PERSON ? e.count : 0), 0);
  return {
    days: swarm.days,
    person: { ...swarm.person, weight, api: agents.reduce((n, a) => n + a.api, 0) },
    hosts: swarm.hosts.filter((h) => h.id === host),
    groups: swarm.groups.filter((g) => g.parent === host),
    agents,
    edges,
  };
}

/** Whom a node exchanged messages with, the most first. */
export function talks(swarm: Swarm, id: string): { id: string; sent: number; received: number }[] {
  const found = new Map<string, { id: string; sent: number; received: number }>();
  for (const e of swarm.edges) {
    if (e.kind !== 'message' || (e.source !== id && e.target !== id)) continue;
    const other = e.source === id ? e.target : e.source;
    let talk = found.get(other);
    if (!talk) found.set(other, (talk = { id: other, sent: 0, received: 0 }));
    if (e.source === id) talk.sent += e.count;
    else talk.received += e.count;
  }
  return [...found.values()].sort((a, b) => b.sent + b.received - a.sent - a.received);
}
