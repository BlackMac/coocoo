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
  t.kind === 'agent' ? `“${lookup(t)?.title ?? t.label}”` : t.label.replace(/\s+/g, ' ');

/** Only services are left: they normally never end by themselves, so nothing may come of it. */
export const onlyServices = (w: ToolWait): boolean => !!w.targets?.length && w.targets.every((t) => t.kind === 'service');

/** `lead` ("Waiting for"), what follows it, and a `note` on that; `code`: it is a command. */
export function describeWait(w: ToolWait, lookup: AgentLookup, done = false): { lead: string; what: string; code: boolean; note?: string } {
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
    return { lead, what: targetLabel(targets[0], lookup), code: kind === 'command' };
  }
  const noun = targets.every((t) => t.kind === kind) ? NOUN[kind] : 'job';
  const plural = noun === 'reply' ? 'replies' : `${noun}s`;
  return { lead: `${verb} for ${targets.length} ${plural}:`, what: targets.map((t) => targetLabel(t, lookup)).join(', '), code: false };
}

/** "Waiting for cargo test · 2:14", for tooltips and one-line subtitles. */
export function waitLine(w: ToolWait, lookup: AgentLookup, now: number): string {
  const d = describeWait(w, lookup);
  const what = d.code ? `\`${d.what}\`` : d.what;
  return `${d.lead}${what ? ` ${what}` : ''}${d.note ? ` ${d.note}` : ''} · ${clock(now - w.since)}`;
}
