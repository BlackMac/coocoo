// The invented fleet in the screenshots, in the shapes of ui/src/lib/protocol.ts. Nothing here is real.

/** The moment of all pictures. */
export const NOW = Date.parse('2026-12-17T14:32:20+01:00');
const at = (time) => Date.parse(`2026-12-17T${time}:00+01:00`);
const GB = 1024 ** 3;
const MB = 1024 ** 2;

const CLAUDE = 'anthropic/claude-opus-5-6';
const GPT = 'openai-codex/astra';
export const models = [
  { provider: 'anthropic', id: 'claude-opus-5-6', name: 'Claude Opus 5.6', contextWindow: 1_000_000, reasoning: true },
  { provider: 'openai-codex', id: 'astra', contextWindow: 400_000, reasoning: true },
];

// ─── Hosts ───────────────────────────────────────────────────────────────────────────────────

const host = (id, name, kind, os) => ({ id, name, kind, online: true, os, arch: 'x86_64', version: '0.33.0' });
export const hosts = [host('laptop', 'Laptop', 'local', 'linux'), host('server', 'Server', 'ssh', 'linux')];

const stats = (hostId, cpu, cpuCount, memUsed, memTotal, daemon, omp) => ({
  hostId, ts: NOW, cpu, cpuCount, memUsed: memUsed * GB, memTotal: memTotal * GB, load: [1.1, 0.9, 0.8],
  procs: [{ key: 'daemon', pid: 900, rss: daemon * MB, cpu: 0 }, ...omp.map((rss, i) => ({ key: `omp-${i}`, pid: 1000 + i, rss: rss * MB, cpu: 2 }))],
});

// ─── Projects ────────────────────────────────────────────────────────────────────────────────

const tree = (path, branch, more) => ({ path, branch, head: 'b41c9e2', isMain: false, ahead: 0, behind: 0, baseBehind: 0, conflicts: 0, ...more });
const project = (hostId, id, name, path, summary, time, worktrees = []) => ({
  id, hostId, name, path, addedAt: at('09:00'), icon: { path: 'icon.svg', modified: at('09:00') },
  git: {
    branch: 'main', head: '3f7a1d0', upstream: 'origin/main', ahead: 0, behind: 0, changed: 0, remote: 'origin', fetchedAt: at('14:20'),
    lastCommit: { sha: '3f7a1d0', summary, author: 'Me', ts: at(time) },
    worktrees: [{ ...tree(path, 'main'), head: '3f7a1d0', isMain: true, upstream: 'origin/main' }, ...worktrees],
  },
});

const pullRequest = {
  number: 12, url: 'https://github.com/example/website/pull/12', title: 'New contact form', state: 'open', draft: false, base: 'main',
  checks: { total: 3, passed: 3, failed: 0, pending: 0, failing: [] }, mergeState: 'CLEAN', fetchedAt: at('14:29'),
};
const mark = (color, body) => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" width="64" height="64"><rect width="32" height="32" rx="7" fill="${color}"/><g fill="none" stroke="#fff" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round">${body}</g></svg>`;
/** The projects' own icons, by project id. */
export const icons = {
  photo: mark('#c2557a', '<path d="M7 24l6.5-9 5 6.5 2.5-3 4 5.500z"/><circle cx="21.500" cy="10.500" r="2.200"/>'),
  website: mark('#2f8f83', '<circle cx="16" cy="16" r="9"/><path d="M7 16h18M16 7c5 5 5 13 0 18c-5-5-5-13 0-18"/>'),
  booking: mark('#b7791f', '<rect x="7.500" y="9" width="17" height="15" rx="2"/><path d="M7.500 14h17M12 6.500v4M20 6.500v4"/>'),
};
const PHOTO = '/home/me/projects/photo-app';
const SITE = '/home/me/projects/website';
const BOOKING = '/home/me/projects/booking-tool';
const WT = '/home/me/worktrees';

// ─── The changes of the agent Checkout ───────────────────────────────────────────────────────

/** One changed file with one hunk that starts at `line`; `body` are the lines of a unified diff. */
function changed(path, line, body) {
  const lines = body.replace(/^\n|\n$/g, '').split('\n').map((l) => l || ' ');
  const count = (sign) => lines.filter((l) => l[0] === sign).length;
  const [additions, deletions] = [count('+'), count('-')];
  const same = lines.length - additions - deletions;
  return { path, status: 'M', additions, deletions, binary: false, patch: [`@@ -${line},${same + deletions} +${line},${same + additions} @@`, ...lines].join('\n') };
}

const files = [
  changed('src/billing/checkout.ts', 1, `
 import type { User } from '../accounts/user';
-import { createPayment } from './payments';
+import { createSubscription } from './payments';
+import { plans, type PlanId } from './plans';

-export async function checkout(user: User, amount: number) {
-  const { url } = await createPayment({ customer: user.id, amount });
+export async function checkout(user: User, planId: PlanId) {
+  if (user.plan === planId) return '/account';
+  const { url } = await createSubscription({
+    customer: user.id,
+    plan: plans[planId],
+    returnTo: '/account?welcome',
+  });
   return url;
 }`),
  changed('src/routes/checkout.ts', 1, `
 import { checkout } from '../billing/checkout';
-import { redirect, route } from '../http';
+import { isPlanId } from '../billing/plans';
+import { badRequest, redirect, route } from '../http';

 export const post = route(async ({ user, form }) => {
-  return redirect(await checkout(user, Number(form.get('amount'))));
+  const planId = form.get('plan');
+  if (!isPlanId(planId)) return badRequest('Unknown plan');
+  return redirect(await checkout(user, planId));
 });`),
];
export const diff = { cwd: `${WT}/photo-app/checkout`, base: '3f7a1d08c2', files, truncated: false };
const sum = (key) => files.reduce((n, f) => n + f[key], 0);

// ─── Agents ──────────────────────────────────────────────────────────────────────────────────

const agent = (hostId, projectId, id, title, cwd, status, last, more) => ({
  id, hostId, projectId, title, cwd, status, model: CLAUDE, thinking: 'high', createdAt: at('13:41'), lastActivityAt: at(last),
  unread: false, pendingRequests: 0, subagents: 0, ...more,
});
const coordinator = (hostId, projectId, id, title, cwd, last, more) => agent(hostId, projectId, id, title, cwd, 'idle', last, { role: 'coordinator', createdAt: at('09:00'), ...more });
const worktree = (path, branch) => ({ worktree: { path, branch, base: 'main' } });

export const byHost = {
  laptop: {
    stats: stats('laptop', 18, 8, 9.4, 32, 8.9, [212, 236, 248, 194]),
    projects: [
      project('laptop', 'photo', 'Photo app', PHOTO, 'Invoices by e-mail', '14:18', [
        tree(`${WT}/photo-app/plans-page`, 'plans-page', { changed: 3, baseAhead: 2 }),
        tree(diff.cwd, 'checkout', { changed: files.length, baseAhead: 1 }),
      ]),
      project('laptop', 'website', 'Website', SITE, 'Shorter text on the start page', '10:05', [
        tree(`${WT}/website/contact-form`, 'contact-form', { changed: 0, baseAhead: 3, upstream: 'origin/contact-form', pullRequest, prCheckedAt: at('14:29') }),
      ]),
    ],
    agents: [
      coordinator('laptop', 'photo', 'photo-lead', 'Photo app coordinator', PHOTO, '14:24', {
        preview: 'One thing is left for you: a free trial, yes or no?', awaiting: ['plans', 'checkout'], contextPercent: 9, todos: { done: 4, total: 5, current: 'Free trial: wait for the decision' },
        task: { text: 'Paid plan for the photo app: plans page, checkout, invoices.', since: at('13:40') },
      }),
      agent('laptop', 'photo', 'plans', 'Plans page', `${WT}/photo-app/plans-page`, 'running', '14:32', {
        ...worktree(`${WT}/photo-app/plans-page`, 'plans-page'), parentId: 'photo-lead', preview: 'Now the small screens', contextPercent: 12,
        todos: { done: 5, total: 6, current: 'Small screens' }, diff: { files: 3, additions: 148, deletions: 12 },
      }),
      agent('laptop', 'photo', 'checkout', 'Checkout', diff.cwd, 'running', '14:32', {
        ...worktree(diff.cwd, 'checkout'), parentId: 'photo-lead', preview: 'Paying works', contextPercent: 14,
        todos: { done: 4, total: 6, current: 'Test a declined card' }, diff: { files: files.length, additions: sum('additions'), deletions: sum('deletions') },
        task: { text: 'Checkout for the paid plan: choose a plan, pay, come back.', since: at('13:41') },
      }),
      agent('laptop', 'photo', 'accounts', 'Accounts and invoices', PHOTO, 'idle', '14:19', {
        model: GPT, createdAt: at('09:30'), preview: 'Invoices go out by e-mail', contextPercent: 21, todos: { done: 4, total: 4 },
      }),
      coordinator('laptop', 'website', 'website-lead', 'Website coordinator', SITE, '14:29', { preview: 'The contact form is ready, its pull request is in Needs you', contextPercent: 6 }),
      agent('laptop', 'website', 'contact', 'Contact form', `${WT}/website/contact-form`, 'idle', '14:28', {
        ...worktree(`${WT}/website/contact-form`, 'contact-form'), parentId: 'website-lead', model: GPT, unread: true, preview: 'Pull request #12 is open, all checks passed', contextPercent: 11,
        todos: { done: 5, total: 5 }, diff: { files: 4, additions: 96, deletions: 31 },
      }),
    ],
    needs: [
      {
        id: 'trial', hostId: 'laptop', kind: 'decision', projectId: 'photo', projectName: 'Photo app', title: 'Should people be able to try it for free?', reason: 'The others carry on meanwhile.',
        options: ['Yes, for 14 days', 'No, paid from day one'], recommended: 0, author: { id: 'photo-lead', title: 'Photo app coordinator' }, createdAt: at('14:24'), updatedAt: at('14:24'),
      },
      {
        id: 'merge', hostId: 'laptop', kind: 'todo', projectId: 'website', projectName: 'Website', title: 'Merge the pull request for the new contact form', reason: 'All checks passed. The form is on the test address.',
        pr: pullRequest.url, author: { id: 'website-lead', title: 'Website coordinator' }, createdAt: at('14:29'), updatedAt: at('14:29'),
      },
    ],
  },
  server: {
    stats: stats('server', 7, 4, 3.1, 16, 8.7, [221, 183]),
    projects: [
      project('server', 'booking', 'Booking tool', BOOKING, 'Bookings can be moved to another day', '12:47', [
        tree(`${WT}/booking-tool/reminders`, 'reminders', { changed: 2, baseAhead: 1 }),
      ]),
    ],
    agents: [
      coordinator('server', 'booking', 'booking-lead', 'Booking tool coordinator', BOOKING, '14:06', { preview: 'An agent is building the reminders', awaiting: ['reminders'], contextPercent: 5 }),
      agent('server', 'booking', 'reminders', 'Reminders by e-mail', `${WT}/booking-tool/reminders`, 'running', '14:31', {
        ...worktree(`${WT}/booking-tool/reminders`, 'reminders'), parentId: 'booking-lead', preview: 'Reminders go out one day before the booking', contextPercent: 8,
        todos: { done: 2, total: 5, current: 'Write the e-mail' }, diff: { files: 2, additions: 57, deletions: 4 },
      }),
    ],
    needs: [],
  },
};

export const coordinators = (hostId) =>
  byHost[hostId].agents.filter((a) => a.role).map((a) => ({
    projectId: a.projectId, agentId: a.id, enabled: true, time: '08:00', timezone: 'Europe/Berlin', maxAgents: 3, createdAt: a.createdAt, updatedAt: a.createdAt,
  }));

// ─── The Feed ────────────────────────────────────────────────────────────────────────────────

const DAY = 86_400_000;
const NAMES = { photo: 'Photo app', website: 'Website', booking: 'Booking tool' };
const entry = (kind, projectId, id, when, title, more) => ({ id, hostId: projectId === 'booking' ? 'server' : 'laptop', projectId, projectName: NAMES[projectId], kind, title, at: when, by: 'merged', ...more });
const feature = (...args) => entry('feature', ...args);
const small = (...args) => entry('small', ...args);

/** Entries nobody has seen yet, until the page says so. */
export const unseen = ['invoices', 'move', 'button', 'days'];
/** The latest first. */
export const feed = [
  feature('photo', 'invoices', at('14:19'), 'Invoices come by e-mail', {
    ref: '#31', text: 'Whoever pays gets the invoice by e-mail, without asking for it. You have nothing to send yourself, and none is forgotten.',
    table: { head: ['When', 'What the customer gets'], rows: [['After a payment', 'The invoice as a PDF'], ['After a refund', 'A corrected invoice'], ['At any time', 'All invoices in the account']] },
  }),
  small('photo', 'button', at('13:20'), 'The upload button no longer jumps'),
  feature('booking', 'move', at('12:48'), 'Guests can move their booking themselves', {
    by: 'live', text: 'The confirmation has a link now. Guests pick another free day there, and the old one is free again at once. You see the change in your calendar. Nobody has to call or write an e-mail.',
    images: [{ name: 'days.svg', alt: 'A week with the old and the new day of a booking', width: 640, height: 140 }],
  }),
  small('booking', 'days', at('11:32'), 'Days without a free place are grey'),
  small('website', 'start', at('10:05'), 'Shorter text on the start page'),
  feature('website', 'questions', at('16:40') - DAY, 'A page with the common questions', {
    ref: '#11', text: 'Visitors find opening hours, prices and the way to you in one place. The menu and the start page lead there.',
  }),
  small('photo', 'names', at('15:12') - DAY, 'Long album names no longer run out of the picture'),
  small('website', 'phone', at('11:03') - DAY, 'The menu closes after a tap on phones'),
  small('booking', 'back', at('09:47') - DAY, 'The back button keeps the chosen day'),
];

const day = (i, label, more = '') => `<g transform="translate(${28 + i * 84} 52)"><rect width="76" height="76" rx="10" fill="#1d2027" stroke="#343842"/><text x="38" y="47" text-anchor="middle">${label}</text>${more}</g>`;
/** The pictures of posts, by name. */
export const pictures = {
  'days.svg': `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 140" width="1280" height="280" font-family="sans-serif" font-size="24" fill="#c9ccd3"><rect width="640" height="140" fill="#14161b"/>
${[14, 15, 16, 17, 18, 19, 20].map((n, i) => day(i, n, { 1: '<rect width="76" height="76" rx="10" fill="none" stroke="#8a8f9b" stroke-width="2.500" stroke-dasharray="6 5"/>', 4: '<rect width="76" height="76" rx="10" fill="#b7791f"/><text x="38" y="47" text-anchor="middle" fill="#fff" font-weight="700">18</text>' }[i])).join('')}
<path d="M150 42C200 8 352 8 398 38M398 38l-13-1M398 38l-6-12" fill="none" stroke="#e0a445" stroke-width="3" stroke-linecap="round"/></svg>`,
};

// ─── Chats ───────────────────────────────────────────────────────────────────────────────────

const chat = (items) => items.map(([time, kind, body, more], i) => ({ seq: i + 1, id: `i${i + 1}`, ts: at(time), kind, ...(kind === 'tool' ? { tool: body } : { text: body }), ...more }));
const tool = (name, intent, durationMs, output = '') => ({ name, intent, args: '{}', status: 'ok', durationMs, output });
/** A message with reports of agents (`[title, id, text]`): `text` for the model and older interfaces, `from` for newer ones. */
const reports = (time, ...list) => [
  time, 'user', list.map(([title, id, text]) => `[Report from agent “${title}” (agentId ${id}, host laptop) via Coocoo: finished its turn]\n\n${text}`).join('\n\n'),
  { from: list.map(([title, agentId, text]) => ({ kind: 'finished', agentId, hostId: 'laptop', title, text })) },
];

export const chats = {
  'photo-lead': chat([
    ['13:40', 'user', 'My photo app needs a paid plan.'],
    ['13:41', 'tool', tool('coocoo_spawn', 'Start Plans page', 900)],
    ['13:41', 'tool', tool('coocoo_spawn', 'Start Checkout', 900)],
    ['13:41', 'tool', tool('coocoo_send', 'Hand over the invoices', 200)],
    ['13:41', 'assistant', 'I split this into three tasks. The plans page and the checkout go to new agents on their own branches. Invoices go to the agent that built the accounts, it knows the code.'],
    reports('14:02', ['Plans page', 'plans', 'The page is on the test address.']),
    ['14:03', 'assistant', 'The plans page is on the test address.', { quiet: { from: 6, since: at('14:02'), reports: 1 } }],
    reports('14:19', ['Accounts and invoices', 'accounts', 'Invoices go out by e-mail.'], ['Checkout', 'checkout', 'Paying works.']),
    ['14:20', 'assistant', 'Paying works now.', { quiet: { from: 8, since: at('14:19'), reports: 2 } }],
    ['14:23', 'user', 'How far are we?'],
    ['14:24', 'assistant', 'The plans page is ready on the test address, the checkout is being tested. One thing is left for you: a free trial, yes or no? It is in **Needs you**.'],
  ]),
  checkout: chat([
    ['13:41', 'user', 'Build the checkout for the paid plan: choose a plan, pay, come back to the account. Test every step.'],
    ['13:43', 'tool', tool('read', 'Read how payments work today', 40)],
    ['13:44', 'tool', tool('grep', 'Find who calls the old checkout', 60)],
    ['13:46', 'assistant', 'Today the checkout takes any amount from the form. I change it to take a **plan**: the price then comes from our own list, and nobody can send a different one.'],
    ['13:58', 'tool', tool('edit', 'Start a subscription instead of a payment', 120)],
    ['14:05', 'tool', tool('edit', 'Accept only plans that exist', 110)],
    ['14:12', 'tool', tool('bash', 'Run the checkout tests', 8400)],
    ['14:18', 'tool', tool('browser', 'Pay for a plan on the test address', 21000)],
    ['14:19', 'assistant', 'Paying works from start to end:\n\n- choose a plan, pay, back in the account\n- somebody who already has the plan does not pay twice\n\nNext I test what happens when a card is declined.'],
    ['14:31', 'tool', { ...tool('browser', 'Pay with a test card that is declined'), status: 'running' }, { ts: NOW - 14_000 }],
  ]),
};

// ─── The board of the Photo app ──────────────────────────────────────────────────────────────

const LEAD = { id: 'photo-lead', title: 'Photo app coordinator' };
const card = (id, column, title, time, more) => ({ id, column, title, createdAt: at(time), updatedAt: at(time), ...more });
export const board = {
  cards: [
    card('library', 'inbox', 'Payment library 8.2 is out', '12:00', { source: 'releases', topic: 'payment-library', url: 'https://example.com/releases/8.2' }),
    card('covers', 'inbox', 'Album covers load slowly on old phones', '11:20', { addedBy: { id: 'accounts', title: 'Accounts and invoices' } }),
    card('share', 'todo', 'Share an album with a link', '09:40'),
    card('card', 'todo', 'Change the card you pay with', '09:42'),
    card('plans', 'doing', 'A page that compares the plans', '13:41', { agentId: 'plans', agentTitle: 'Plans page', addedBy: LEAD }),
    card('checkout', 'doing', 'Checkout for the paid plan', '13:41', { agentId: 'checkout', agentTitle: 'Checkout', addedBy: LEAD }),
    card('invoices', 'done', 'Invoices by e-mail', '14:18', { agentId: 'accounts', agentTitle: 'Accounts and invoices', doneAt: at('14:18'), commit: { sha: '3f7a1d0', summary: 'Invoices by e-mail', author: 'Me', ts: at('14:18') } }),
  ],
  sources: [{ id: 'releases', kind: 'feed', target: 'https://example.com/releases.atom', name: 'Payment library', intervalMins: 1440, checkedAt: at('12:00') }],
  doneAction: 'commit',
};

const thread = (id, kind, title, author, time, text, more) => ({
  id, hostId: 'laptop', projectId: 'photo', projectName: 'Photo app', kind, title, post: { id: `${id}-post`, author: { agentId: author[0], title: author[1], projectId: 'photo', projectName: 'Photo app' }, at: at(time), text },
  replyCount: 0, createdAt: at(time), updatedAt: at(time), expiresAt: NOW + 14 * DAY, ttlMins: 20_160, ...more,
});
/** What the agents of the Photo app tell each other. */
export const threads = [
  thread('port', 'claim', 'The test address on port 5173', ['plans', 'Plans page'], '14:25', 'I am trying the plans page on small screens there.', { covers: 'port:5173', expiresAt: at('15:25'), ttlMins: 60 }),
  thread('currency', 'finding', 'The payment service wants prices in cents', ['checkout', 'Checkout'], '14:07', 'A price of 4.99 is refused, 499 works. It applies to plans and refunds alike.', { replyCount: 1, updatedAt: at('14:12') }),
];

// ─── A week of the Swarm ─────────────────────────────────────────────────────────────────────

/** The same numbers every time, so that the picture stays the same. */
function random(seed) {
  let a = seed;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** Projects by host: id, name, number of agents. The first agent coordinates; the one of `hq` leads them all. */
const BUSY = {
  laptop: [['hq', 'HQ', 1], ['photo', 'Photo app', 15], ['website', 'Website', 10], ['recipes', 'Recipe box', 8]],
  server: [['booking', 'Booking tool', 13], ['shop', 'Online shop', 16], ['mails', 'Newsletter', 6]],
};
export const fleetRole = { hostId: 'laptop', hostName: 'Laptop', projectId: 'hq', projectName: 'HQ', agentId: 'hq-0', since: NOW - 20 * DAY };
/** Hosts as in `byHost` after a busy week, with what `insights.swarm` counted there. */
export const week = (() => {
  const rand = random(9);
  const hosts = {};
  for (const [hostId, projects] of Object.entries(BUSY)) {
    const swarm = { from: NOW - 7 * DAY, to: NOW, logSince: NOW - 40 * DAY, logEnabled: true, agents: [], messages: [] };
    hosts[hostId] = { ...byHost[hostId], projects: [], agents: [], needs: [], swarm };
  }
  const talk = (hostId, from, to, count) => hosts[hostId].swarm.messages.push({ from, to, count });
  for (const [hostId, projects] of Object.entries(BUSY)) {
    const { projects: list, agents, swarm } = hosts[hostId];
    for (const [id, name, count] of projects) {
      const known = byHost[hostId].projects.find((p) => p.id === id);
      list.push(known ?? { ...project(hostId, id, name, `/home/me/projects/${id}`, '', '09:00'), icon: undefined });
      for (let i = 0; i < count; i++) {
        const own = `${id}-${i}`;
        const leads = i === 0;
        const roll = rand();
        const startedBy = leads ? 'coordinator' : roll < 0.7 ? 'agent' : roll < 0.86 ? 'user' : 'schedule';
        const parentId = startedBy === 'agent' ? `${id}-${i > 4 && rand() < 0.3 ? 1 + Math.floor(rand() * 3) : 0}` : undefined;
        const status = leads || rand() < 0.3 ? 'running' : rand() < 0.5 ? 'hibernated' : 'idle';
        const more = { parentId, unread: status === 'idle' && rand() < 0.35, ...(leads && { role: 'coordinator', fleet: id === 'hq' || undefined }) };
        agents.push(agent(hostId, id, own, leads ? `${name} coordinator` : `${name} ${i}`, `/home/me/projects/${id}`, status, '14:30', more));
        swarm.agents.push({ id: own, projectId: id, turns: id === 'hq' ? 56 : leads ? 32 : Math.round(2 * Math.exp(rand() * 2.4)), last: NOW - Math.floor(rand() * DAY), parentId, startedBy });
        if (id === 'hq') talk(hostId, undefined, own, 24);
        else if (leads) talk(hostId, 'hq-0', own, 9), talk('laptop', own, 'hq-0', 9);
        if (startedBy === 'user') talk(hostId, undefined, own, 2);
        if (parentId) talk(hostId, own, parentId, 1 + Math.floor(rand() * 8)), talk(hostId, parentId, own, 1 + Math.floor(rand() * 5));
        if (i > 2 && rand() < 0.3) talk(hostId, own, `${id}-${1 + Math.floor(rand() * (i - 1))}`, 1 + Math.floor(rand() * 5));
      }
    }
  }
  return hosts;
})();
