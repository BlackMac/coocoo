// Maps raw agent status to the attention-oriented display states used across the UI.

import type { AgentSummary } from './protocol';

/** Display state, in triage order. */
export type AgentState = 'needs' | 'error' | 'working' | 'paused' | 'review' | 'idle' | 'hibernated' | 'archived';

export function agentState(a: AgentSummary): AgentState {
  if (a.status === 'waiting' || a.pendingRequests > 0) return 'needs';
  if (a.status === 'error') return 'error';
  if (a.paused) return 'paused';
  if (a.status === 'running' || a.status === 'starting') return 'working';
  if (a.status === 'stopped') return 'archived';
  if (a.unread) return 'review';
  return a.status === 'hibernated' ? 'hibernated' : 'idle';
}

/** "01:30", or "31 Dec, 01:30" when that is more than half a day off. */
export function limitEnd(until: number, now = Date.now()): string {
  const day = until - now < 12 * 3_600_000 ? {} : ({ day: 'numeric', month: 'short' } as const);
  return new Date(until).toLocaleString(undefined, { ...day, hour: '2-digit', minute: '2-digit' });
}

type Named = Pick<AgentSummary, 'title' | 'role' | 'fleet' | 'improver'>;

/** Whether a coordinator has no name of its own: it is called after its project then, or, by
 *  hosts up to 0.25, "Coordinator". */
export function unnamed(a: Named, project?: string): boolean {
  if (a.role !== 'coordinator' || a.improver) return false;
  const title = a.title.trim().toLowerCase();
  return title === 'coordinator' || (!!project && title === `${project} coordinator`.toLowerCase());
}

/**
 * What an agent is called, and its role when the name is not just that. `project` is its
 * project's name.
 */
export function namedRole(a: Named, project?: string): { name: string; role?: string } {
  if (a.role !== 'coordinator') return { name: a.title };
  const role = a.fleet ? 'Fleet Coordinator' : a.improver ? 'Improver' : 'Coordinator';
  if (project && unnamed(a, project)) return { name: `${project} coordinator`, role };
  const title = a.title.trim().toLowerCase();
  return title === 'coordinator' || title === role.toLowerCase() ? { name: role } : { name: a.title, role };
}

/** `namedRole` as one text: "Ada · Coordinator", "Webshop coordinator". */
export function fullName(a: Named, project?: string): string {
  const { name, role } = namedRole(a, project);
  return role && !(role === 'Coordinator' && unnamed(a, project)) ? `${name} · ${role}` : name;
}

/** Agents an agent handed work to and is still owed a report by (`awaiting`), e.g. a coordinator's. */
export interface Delegation {
  /** How they stand, most urgent first: one waits for the user, one failed, else they work. */
  state: 'needs' | 'error' | 'working';
  agents: AgentSummary[];
  /** "2 agents working for it: A, B · 1 needs you" */
  label: string;
}

/**
 * `a`'s delegation; `lookup` resolves an agent id of its host. Unknown or archived agents do not
 * count. `passedOn`: ids of agents whose request `a` passed on to the user in its own chat.
 */
export function delegation(
  a: AgentSummary,
  lookup: (id: string) => AgentSummary | undefined,
  passedOn: ReadonlySet<string> = new Set(),
): Delegation | undefined {
  if (!a.awaiting?.length) return undefined;
  const agents: AgentSummary[] = [];
  let needs = 0;
  let here = 0;
  let error = 0;
  for (const id of a.awaiting) {
    const d = lookup(id);
    if (!d || d.status === 'stopped') continue;
    agents.push(d);
    const s = agentState(d);
    if (s === 'needs') {
      needs++;
      if (passedOn.has(d.id)) here++;
    } else if (s === 'error') error++;
  }
  if (!agents.length) return undefined;
  const n = agents.length;
  const parts = [`${n} agent${n === 1 ? '' : 's'} working for it: ${agents.map((d) => d.title).join(', ')}`];
  if (needs) {
    const where = !here ? '' : here === needs ? ' (passed on to this chat)' : ` (${here} passed on to this chat)`;
    parts.push(`${needs} need${needs === 1 ? 's' : ''} you${where}`);
  }
  if (error) parts.push(`${error} failed`);
  return { state: needs ? 'needs' : error ? 'error' : 'working', agents, label: parts.join(' · ') };
}

export const STATE_LABEL: Record<AgentState, string> = {
  needs: 'Needs you',
  error: 'Error',
  working: 'Working',
  paused: 'Paused',
  review: 'Ready for review',
  idle: 'Idle',
  hibernated: 'Hibernated',
  archived: 'Archived',
};

export const STATE_RANK: Record<AgentState, number> = {
  needs: 0,
  error: 1,
  working: 2,
  paused: 3,
  review: 4,
  idle: 5,
  hibernated: 6,
  archived: 7,
};

/** Overview groups: errors sit with "Needs you", archived with "Hibernated". */
export const GROUPS: { id: string; label: string; states: AgentState[] }[] = [
  { id: 'needs', label: 'Needs you', states: ['needs', 'error'] },
  { id: 'working', label: 'Working', states: ['working'] },
  { id: 'paused', label: 'Paused at a limit', states: ['paused'] },
  { id: 'review', label: 'Ready for review', states: ['review'] },
  { id: 'idle', label: 'Idle', states: ['idle'] },
  { id: 'hibernated', label: 'Hibernated & archived', states: ['hibernated', 'archived'] },
];
