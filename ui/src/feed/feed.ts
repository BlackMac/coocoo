// What the Feed shows of the entries of all hosts, without the page around it.

import type { FeedEntry, Project } from '../lib/protocol';

/** A project as the user knows it: its checkouts on several hosts are one. */
export interface FeedSource {
  key: string;
  name: string;
  project?: Project;
}

export function sourceKey(e: Pick<FeedEntry, 'projectName'>, p: Project | undefined): string {
  return (p?.git?.github?.repo ?? p?.name ?? e.projectName).toLowerCase();
}

/** The hosts' entries as one list, the latest first. Checkouts of one repository on several hosts may
 *  each tell the same change: of posts about it the first one is shown, of lines the same words once. */
export function merged(entries: FeedEntry[], key: (e: FeedEntry) => string): FeedEntry[] {
  const told = new Map<string, string>();
  const ids = (e: FeedEntry) => [`${key(e)} ${e.kind} ${e.title.toLowerCase()}`, ...(e.change && e.kind === 'feature' ? [`${key(e)} ${e.change}`] : [])];
  return [...entries]
    .sort((a, b) => a.at - b.at || a.id.localeCompare(b.id))
    .filter((e) => {
      // Entries of one host are different things: its daemon sees to that.
      const twice = ids(e).some((id) => told.has(id) && told.get(id) !== e.hostId);
      if (!twice) for (const id of ids(e)) told.set(id, e.hostId);
      return !twice;
    })
    .reverse();
}
