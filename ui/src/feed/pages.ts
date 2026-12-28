// What the Feed's list of running pages shows, without the page around it.

import type { RunningPage } from '../lib/protocol';

/** This device: the host whose Coocoo it uses, if it is that computer itself. */
export type OwnHost = string | undefined;

/** The host this device is: the desktop app's own, or the one whose page came from `localhost`. */
export function ownHost(home: string, native: boolean, hostname: string): OwnHost {
  return native || /^(localhost|127(\.\d+){3}|\[::1\])$/.test(hostname) ? home : undefined;
}

/** Whether the address leads there from this device. In the home network nobody can say before. */
export function opens(p: RunningPage, own: OwnHost): boolean {
  return p.reach !== 'host' || p.hostId === own;
}

export function reachText(p: RunningPage, own: OwnHost, hostName: string): string {
  if (p.reach === 'host') return opens(p, own) ? 'This computer' : `Only on ${hostName}`;
  return p.reach === 'home' ? 'Home network' : 'Everywhere';
}

export function address(p: RunningPage): string {
  return p.url.replace(/^https?:\/\//, '').replace(/\/$/, '');
}

/** The hosts' pages as one list, the latest first. A page on a server elsewhere, in the settings of
 *  a project on several hosts, is one. */
export function listed(pages: RunningPage[]): RunningPage[] {
  const elsewhere = new Set<string>();
  return [...pages]
    .sort((a, b) => b.since - a.since || a.id.localeCompare(b.id))
    .filter((p) => {
      if (p.reach !== 'anywhere') return true;
      const twice = elsewhere.has(p.url);
      elsewhere.add(p.url);
      return !twice;
    });
}

/** What the agent reads when the user asks for it. */
export function stopMessage(p: RunningPage): string {
  return `Please stop “${p.name}” (${p.url}): I do not need it any more. Withdraw it with \`coocoo_page\` if you reported it. If something else still needs it, leave it running and tell me what.`;
}
