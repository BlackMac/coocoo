// Maps raw agent status to the attention-oriented display states used across the UI.

import type { AgentSummary } from './protocol';

/** Display state, in triage order. */
export type AgentState = 'needs' | 'error' | 'working' | 'review' | 'idle' | 'hibernated' | 'archived';

export function agentState(a: AgentSummary): AgentState {
  if (a.status === 'waiting' || a.pendingRequests > 0) return 'needs';
  if (a.status === 'error') return 'error';
  if (a.status === 'running' || a.status === 'starting') return 'working';
  if (a.status === 'stopped') return 'archived';
  if (a.unread) return 'review';
  return a.status === 'hibernated' ? 'hibernated' : 'idle';
}

/**
 * What an agent is called, and its role when the name does not say it: a coordinator without a
 * name of its own is called by its role alone.
 */
export function namedRole(a: Pick<AgentSummary, 'title' | 'role' | 'fleet' | 'improver'>): { name: string; role?: string } {
  if (a.role !== 'coordinator') return { name: a.title };
  const role = a.fleet ? 'Fleet Coordinator' : a.improver ? 'Improver' : 'Coordinator';
  const title = a.title.trim().toLowerCase();
  return title === 'coordinator' || title === role.toLowerCase() ? { name: role } : { name: a.title, role };
}

/** `namedRole` as one text: "Ada · Coordinator". */
export function fullName(a: Parameters<typeof namedRole>[0]): string {
  const { name, role } = namedRole(a);
  return role ? `${name} · ${role}` : name;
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
  review: 'Ready for review',
  idle: 'Idle',
  hibernated: 'Hibernated',
  archived: 'Archived',
};

export const STATE_RANK: Record<AgentState, number> = {
  needs: 0,
  error: 1,
  working: 2,
  review: 3,
  idle: 4,
  hibernated: 5,
  archived: 6,
};

/** Overview groups: errors sit with "Needs you", archived with "Hibernated". */
export const GROUPS: { id: string; label: string; states: AgentState[] }[] = [
  { id: 'needs', label: 'Needs you', states: ['needs', 'error'] },
  { id: 'working', label: 'Working', states: ['working'] },
  { id: 'review', label: 'Ready for review', states: ['review'] },
  { id: 'idle', label: 'Idle', states: ['idle'] },
  { id: 'hibernated', label: 'Hibernated & archived', states: ['hibernated', 'archived'] },
];
