// What an agent waits for in a running `wait` or `coocoo_wait` call, in plain words.

import type { AgentSummary, ToolWait, WaitKind, WaitTarget } from './protocol';
import { clock } from './format';

const NOUN: Record<WaitKind, string> = {
  command: 'command',
  service: 'service',
  subagent: 'subagent',
  agent: 'agent',
  reply: 'reply',
  job: 'job',
};

/** Resolves an awaited Coocoo agent (its title may be newer than the one in the target, and
 *  the daemon does not know the titles of another host's agents). */
export type AgentLookup = (t: WaitTarget) => AgentSummary | undefined;

export const targetLabel = (t: WaitTarget, lookup: AgentLookup): string =>
  t.kind === 'agent' ? `“${lookup(t)?.title ?? t.label}”` : (t.title ?? t.label).replace(/\s+/g, ' ');

/** Only services are left: they normally never end by themselves, so nothing may come of it. */
export const onlyServices = (w: ToolWait): boolean => !!w.targets?.length && w.targets.every((t) => t.kind === 'service');

/** `lead` ("Waiting for"), what follows it, and a `note` on that; `code`: it is a command;
 *  `keep`: the note must not be cut off. */
export interface WaitWords {
  lead: string;
  what: string;
  code: boolean;
  note?: string;
  keep?: boolean;
}

/** Why the agent waits in its own words, else what for. */
export function describeWait(w: ToolWait, lookup: AgentLookup, done = false): WaitWords {
  if (!w.reason) return describeTargets(w, lookup, done);
  return { lead: done ? 'Waited:' : 'Waiting:', what: w.reason, code: false, note: !done && onlyServices(w) ? 'only services left' : undefined, keep: true };
}

function describeTargets(w: ToolWait, lookup: AgentLookup, done: boolean): WaitWords {
  const verb = done ? 'Waited' : 'Waiting';
  // Services often keep running for the whole session: the jobs are what matters.
  const jobs = (w.targets ?? []).filter((t) => t.kind !== 'service');
  const targets = jobs.length ? jobs : (w.targets ?? []);
  if (!targets.length) return { lead: `${verb} for background work`, what: '', code: false };
  if (onlyServices(w)) {
    const one = targets.length === 1;
    return {
      lead: `${verb} for ${one ? 'service' : 'services'}`,
      what: targets.map((t) => t.label).join(', '),
      code: false,
      note: done ? undefined : one ? '(it keeps running until stopped)' : '(they keep running until stopped)',
    };
  }
  const kind = targets[0].kind;
  if (targets.length === 1) {
    const lead = kind === 'command' || kind === 'job' ? `${verb} for` : kind === 'reply' ? `${verb} for a reply from` : `${verb} for ${NOUN[kind]}`;
    return { lead, what: targetLabel(targets[0], lookup), code: kind === 'command' && !targets[0].title };
  }
  const noun = targets.every((t) => t.kind === kind) ? NOUN[kind] : 'job';
  const plural = noun === 'reply' ? 'replies' : `${noun}s`;
  return { lead: `${verb} for ${targets.length} ${plural}:`, what: targets.map((t) => targetLabel(t, lookup)).join(', '), code: false };
}

/** "Waiting for cargo test · 2:14", for tooltips; with a reason what it waits for is a second line. */
export function waitLine(w: ToolWait, lookup: AgentLookup, now: number): string {
  const line = (d: WaitWords): string => `${d.lead}${d.what ? ` ${d.code ? `\`${d.what}\`` : d.what}` : ''}${d.note ? ` ${d.keep ? `(${d.note})` : d.note}` : ''}`;
  const facts = w.reason && w.targets?.length ? `\n${line(describeTargets(w, lookup, false))}` : '';
  return `${line(describeWait(w, lookup))} · ${clock(now - w.since)}${facts}`;
}
