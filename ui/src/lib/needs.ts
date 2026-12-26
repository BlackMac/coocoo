// “Needs you”: what waits for the user on all hosts, in a fixed order. Pure functions over what the
// fleet store holds (`npm test`); agents cannot push an entry ahead of others, except by a reason
// why it is urgent, which the user can take back.

import type { AgentSummary, Need, UiRequest } from './protocol';

export type NeedsKind = 'question' | 'decision' | 'todo' | 'stopped';

/** One thing that waits for the user: a dialog, an entry agents added, or an agent that stopped. */
export interface NeedsItem {
  /** Stable while it is open. */
  key: string;
  kind: NeedsKind;
  host: string;
  /** Since when. */
  ts: number;
  need?: Need;
  /** The dialog, with the agent that opened it. */
  request?: UiRequest;
  /** What an agent that passed the dialog on wrote, and who that is. */
  note?: { text: string; from?: AgentSummary };
  agent?: AgentSummary;
  /** The user put it off until then. */
  until?: number;
  /** Its host is offline: shown as it was, without buttons. */
  offline?: boolean;
}

export interface Arranged {
  urgent: NeedsItem[];
  /** At most `NOW`. */
  now: NeedsItem[];
  /** Entries for a later day, the next one first. */
  dated: NeedsItem[];
  /** The rest in its order, then what was put off. */
  later: NeedsItem[];
}

/** So many at once; the next one moves up when one is settled. */
export const NOW = 3;
/** Without a coordinator to look after it, an entry this old is asked about. */
export const STALE_MS = 14 * 86_400_000;

const two = (n: number) => String(n).padStart(2, '0');

/** The local calendar day of `ms`, like `Need.due`. */
export function dayOf(ms: number): string {
  const d = new Date(ms);
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
}

/** Local midnight before `ms`. */
export const dayStart = (ms: number) => new Date(ms).setHours(0, 0, 0, 0);

/** Tomorrow at eight, when what was put off comes back. */
export function tomorrow(now: number): number {
  const d = new Date(now);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() + 1, 8).getTime();
}

/** `Fri, 8 Jan` for a `Need.due`. */
export function dueLabel(due: string, now: number): string {
  if (due === dayOf(now)) return 'today';
  const [y, m, d] = due.split('-').map(Number);
  const date = new Date(y, m - 1, d);
  const year = y === new Date(now).getFullYear() || date.getTime() - now < 180 * 86_400_000 ? undefined : 'numeric';
  return date.toLocaleDateString('en-GB', { weekday: 'short', day: 'numeric', month: 'short', year });
}

export const isUrgent = (i: NeedsItem) => !!i.need?.urgent;
export const putOff = (i: NeedsItem, now: number) => !isUrgent(i) && !!i.until && i.until > now;
/** An agent does nothing until this is settled. */
export const blocks = (i: NeedsItem) => i.kind === 'question' || i.kind === 'stopped';

/** 0: due today or earlier, 1: an agent waits or stopped, 2: the rest. */
function rank(i: NeedsItem, today: string): number {
  if (i.need?.due && i.need.due <= today) return 0;
  return blocks(i) ? 1 : 2;
}

/** The fixed order: urgent, due, an agent waits, the rest; the oldest first within each. */
export function arrange(items: NeedsItem[], now: number): Arranged {
  const today = dayOf(now);
  const oldest = (a: NeedsItem, b: NeedsItem) => a.ts - b.ts || a.key.localeCompare(b.key);
  const out: Arranged = { urgent: [], now: [], dated: [], later: [] };
  const open: NeedsItem[] = [];
  const off: NeedsItem[] = [];
  for (const i of unique(items)) {
    if (isUrgent(i)) out.urgent.push(i);
    else if (putOff(i, now)) off.push(i);
    else if (i.need?.due && i.need.due > today) out.dated.push(i);
    else open.push(i);
  }
  out.urgent.sort(oldest);
  open.sort((a, b) => rank(a, today) - rank(b, today) || oldest(a, b));
  out.now = open.slice(0, NOW);
  out.dated.sort((a, b) => a.need!.due!.localeCompare(b.need!.due!) || oldest(a, b));
  out.later = [...open.slice(NOW), ...off.sort((a, b) => a.until! - b.until! || oldest(a, b))];
  return out;
}

/** Hosts refuse two entries about one pull request each for itself; over all hosts the oldest
 *  stands for them, an urgent one first. */
function unique(items: NeedsItem[]): NeedsItem[] {
  const byPr = new Map<string, NeedsItem>();
  for (const i of items) {
    const pr = i.need?.pr;
    if (!pr) continue;
    const other = byPr.get(pr);
    if (!other || Number(isUrgent(i)) - Number(isUrgent(other)) > 0 || (isUrgent(i) === isUrgent(other) && i.ts < other.ts)) byPr.set(pr, i);
  }
  return items.filter((i) => !i.need?.pr || byPr.get(i.need.pr) === i);
}

/** What the folded “Later” says about itself. */
export function laterLine(later: NeedsItem[], now: number, age: (ts: number) => string): { title: string; detail: string } {
  const n = later.length;
  const oldest = Math.min(...later.map((i) => i.ts));
  const waiting = later.filter(blocks).length;
  const back = later.filter((i) => putOff(i, now) && i.until! <= tomorrow(now)).length;
  const parts = [waiting ? `${waiting} agent${waiting === 1 ? ' is' : 's are'} waiting` : 'No agent is waiting'];
  if (back) parts.push(`${back} back tomorrow`);
  return { title: `${n} more, oldest ${age(oldest)}`, detail: parts.join(', ') };
}

const BY_ITSELF = new Set(['merged', 'prClosed', 'cardDone', 'cardGone', 'agentGone']);
/** Closed without the user's doing here. */
export const closedItself = (n: Need) => !!n.closed && BY_ITSELF.has(n.closed.why);

/** How an entry was settled, for “Done today”. */
export function outcome(n: Need): string {
  const c = n.closed;
  switch (c?.why) {
    case 'answered':
      return `You answered “${c.answer}”`;
    case 'done':
      return n.kind === 'todo' ? 'You ticked it off' : 'You closed it without an answer';
    case 'agent':
      return c.note ? `${n.author.title}: ${c.note}` : `Closed by ${n.author.title}`;
    case 'merged':
      return 'Pull request merged';
    case 'prClosed':
      return 'Pull request closed without a merge';
    case 'cardDone':
      return 'Card done';
    case 'cardGone':
      return 'Card deleted';
    case 'agentGone':
      return 'The agent that asked is gone';
    default:
      return '';
  }
}

/** `#128` of a pull request's address. */
export const prNumber = (url: string) => `#${url.split('/').pop()}`;
/** Where a link leads, shown with it. */
export function linkHost(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}
