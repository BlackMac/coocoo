// What the Feed shows of the entries of all hosts, without the page around it.

import type { FeedComment, FeedEntry, Project } from '../lib/protocol';

/** A project as the user knows it: its checkouts on several hosts are one. */
export interface FeedSource {
  key: string;
  name: string;
  project?: Project;
}

export function sourceKey(e: Pick<FeedEntry, 'projectName'>, p: Project | undefined): string {
  return (p?.git?.github?.repo ?? p?.name ?? e.projectName).toLowerCase();
}

/** Its agents are of another host than the entry it is shown at. */
function from(hostId: string, c: FeedComment): FeedComment {
  return { ...c, to: { ...c.to, hostId }, replies: c.replies?.map((r) => ({ ...r, by: { ...r.by, hostId } })) };
}

/** The hosts' entries as one list, the latest first. Checkouts of one repository on several hosts may
 *  each tell the same change: of posts about it the first one is shown, of lines the same words once.
 *  What was said about another one (shown while the first one's host was away) is shown there too. */
export function merged(entries: FeedEntry[], key: (e: FeedEntry) => string): FeedEntry[] {
  const told = new Map<string, FeedEntry>();
  const comments = new Map<FeedEntry, FeedComment[]>();
  const ids = (e: FeedEntry) => {
    const words = `${e.kind} ${e.title.toLowerCase()}`;
    // The change says it also when the user moved one of them to another project.
    return [`${key(e)} ${words}`, ...(e.change ? [e.kind === 'feature' ? e.change : `${e.change} ${words}`] : [])];
  };
  return [...entries]
    .sort((a, b) => a.at - b.at || a.id.localeCompare(b.id))
    .filter((e) => {
      // Entries of one host are different things: its daemon sees to that.
      const first = ids(e).map((id) => told.get(id)).find((t) => t && t.hostId !== e.hostId);
      if (!first) for (const id of ids(e)) told.set(id, e);
      else if (e.comments?.length) comments.set(first, [...(comments.get(first) ?? []), ...e.comments.map((c) => from(e.hostId, c))]);
      return !first;
    })
    .map((e) => (comments.has(e) ? { ...e, comments: [...(e.comments ?? []), ...comments.get(e)!].sort((a, b) => a.at - b.at) } : e))
    .reverse();
}

/** What is typed about an entry and not sent. */
export interface Draft {
  text: string;
  /** Sent again after a lost connection, the host knows by it that it is the same comment. */
  key: string;
}

const draftKey = (entry: string) => `coocoo.feed.comment.${entry}`;

export function readDraft(entry: string): Draft | undefined {
  try {
    const d = JSON.parse(localStorage.getItem(draftKey(entry)) ?? 'null');
    return typeof d?.text === 'string' && typeof d.key === 'string' ? d : undefined;
  } catch {
    return undefined;
  }
}

export function keepDraft(entry: string, draft: Draft | undefined): void {
  try {
    if (draft?.text.trim()) localStorage.setItem(draftKey(entry), JSON.stringify(draft));
    else localStorage.removeItem(draftKey(entry));
  } catch {
    // No room or not allowed: it stays while the page is open.
  }
}

/** `randomUUID` exists only on https and localhost. */
export const newKey = () => Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, '0')).join('');
