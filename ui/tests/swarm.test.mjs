// The Swarm view's numbers and places: `npm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { layout } from '../src/swarm/layout.ts';
import { build, onlyHost, PERSON, talks } from '../src/swarm/model.ts';

const NOW = 1_798_000_000_000;
const HOUR = 3_600_000;
const SCREEN = { width: 1200, height: 800 };

const live = (id, more = {}) => ({ id, name: id.toUpperCase(), coordinator: false, projectId: 'p', state: 'idle', lastActivityAt: NOW - HOUR, ...more });
const part = (agents, messages = [], more = {}) => ({ from: NOW - 24 * HOUR, to: NOW, logSince: 1, logEnabled: true, agents, messages, ...more });
const host = (id, more = {}) => ({ id, name: id, status: 'ok', agents: [], projects: { p: 'Project' }, ...more });
const agent = (swarm, id) => swarm.agents.find((a) => a.id === id);
const messages = (swarm) => swarm.edges.filter((e) => e.kind === 'message').map((e) => [e.source, e.target, e.count]);

test('a message between hosts is one edge, from the sender on its own host', () => {
  const swarm = build(
    [
      host('one', { agents: [live('a')], part: part([{ id: 'a', projectId: 'p', turns: 2 }]) }),
      host('two', { agents: [live('b')], part: part([{ id: 'b', projectId: 'p', turns: 1 }], [{ from: 'a', to: 'b', count: 3 }]) }),
    ],
    1,
    NOW,
  );
  assert.deepEqual(messages(swarm), [['a', 'b', 3]]);
  assert.deepEqual([agent(swarm, 'a').host, agent(swarm, 'b').host], ['one', 'two']);
  assert.deepEqual(talks(swarm, 'a'), [{ id: 'b', sent: 3, received: 0 }]);
  assert.deepEqual(messages(onlyHost(swarm, 'two')), [], 'both ends have to be in the picture');
});

test("messages through the API are apart from the user's", () => {
  const swarm = build([host('one', { agents: [live('a')], part: part([{ id: 'a', turns: 0, api: 4 }], [{ to: 'a', count: 2 }]) })], 1, NOW);
  assert.deepEqual([swarm.person.weight, swarm.person.api, agent(swarm, 'a').api], [2, 4, 4]);
  assert.deepEqual(messages(swarm), [[PERSON, 'a', 2]]);
});

test('a deleted agent stays, without a name', () => {
  const swarm = build([host('one', { part: part([{ id: 'dead', projectId: 'gone', turns: 5, startedBy: 'user' }]) })], 1, NOW);
  assert.deepEqual([agent(swarm, 'dead').label, agent(swarm, 'dead').state, agent(swarm, 'dead').role], [undefined, 'deleted', 'user']);
  assert.equal(swarm.groups[0].label, 'Removed project');
  assert.deepEqual(swarm.edges, [{ kind: 'started', source: PERSON, target: 'dead', count: 1 }]);
});

test('an agent without activity in the period is not drawn, one at work is', () => {
  const agents = [live('quiet'), live('busy', { state: 'working' }), live('ended')];
  const swarm = build([host('one', { agents, part: part([{ id: 'busy', turns: 0 }, { id: 'ended', turns: 0 }]) })], 1, NOW);
  assert.deepEqual(swarm.agents.map((a) => a.id), ['busy']);
});

test('an older or silent host shows its agents of the period, marked as not counted', () => {
  for (const status of ['old', 'loading', 'failed']) {
    const agents = [live('a', { parentId: 'boss' }), live('before', { lastActivityAt: NOW - 25 * HOUR })];
    const swarm = build([host('one', { status, agents })], 1, NOW);
    assert.deepEqual(swarm.agents.map((a) => [a.id, a.counted, a.role]), [['a', false, 'agent']]);
    assert.deepEqual([swarm.hosts[0].status, swarm.hosts[0].counted, swarm.hosts[0].count], [status, false, 1]);
  }
});

test('a host that went offline keeps its last count, but no state', () => {
  const swarm = build([host('one', { status: 'offline', at: 7, agents: [live('a', { state: 'working' })], part: part([{ id: 'a', turns: 3 }]) }), host('two', { status: 'offline' })], 1, NOW);
  assert.deepEqual([agent(swarm, 'a').weight, agent(swarm, 'a').state], [3, 'unknown']);
  assert.deepEqual(swarm.hosts.map((h) => [h.status, h.counted, h.at]), [['offline', true, 7], ['offline', false, undefined]]);
});

test('a sender no host knows is counted at the receiver instead of vanishing', () => {
  const swarm = build([host('one', { agents: [live('a')], part: part([{ id: 'a', turns: 1 }], [{ from: 'nobody', to: 'a', count: 2 }]) }), host('far', { status: 'offline' })], 1, NOW);
  assert.equal(agent(swarm, 'a').strangers, 2);
  assert.deepEqual(swarm.edges, []);
});

test('a log that begins within the period is named', () => {
  const swarm = build([host('one', { part: part([], [], { logSince: NOW - HOUR, logEnabled: false }) }), host('two', { part: part([]) })], 1, NOW);
  assert.deepEqual(swarm.hosts.map((h) => [h.since, h.logOff]), [[NOW - HOUR, true], [undefined, false]]);
});

// ─── Layout ─────────────────────────────────────────────────────────────────────────────────

/** `n` agents in projects on two hosts, sizes and starts spread like real ones. */
function crowd(n, bump = () => 0) {
  const hosts = ['one', 'two'].map((id, h) => {
    const agents = [];
    for (let i = h; i < n; i += 2) {
      const projectId = `p${Math.floor(Math.sqrt(i * 3)) % 12}`;
      agents.push({ id: `a${i}`, projectId, turns: Math.floor(400 / (i + 4)) + bump(i), ...(i > 9 ? { parentId: `a${i % 10}` } : {}) });
    }
    return host(id, { part: part(agents), projects: {} });
  });
  return build(hosts, 7, NOW);
}

function assertApart(plan) {
  const circles = [...plan.agents.values()];
  for (const [i, a] of circles.entries()) {
    for (const b of circles.slice(i + 1)) assert.ok(Math.hypot(a.x - b.x, a.y - b.y) > a.r + b.r, `${a.id} and ${b.id} overlap`);
  }
  for (const a of circles) assert.ok(Math.hypot(a.x - a.host.x, a.y - a.host.y) + a.r <= a.host.r, `${a.id} is outside its host`);
}

const moved = (before, after, ids) =>
  ids.map((id) => Math.hypot(after.agents.get(id).x - before.agents.get(id).x, after.agents.get(id).y - before.agents.get(id).y));

test('nothing overlaps, and the same data make the same picture', () => {
  const plan = layout(crowd(300), null, SCREEN);
  assertApart(plan);
  assert.deepEqual(layout(crowd(300), null, SCREEN).local, plan.local);
});

test('new turns and new agents leave the others where they are', () => {
  const plan = layout(crowd(300), null, SCREEN);
  const grown = layout(crowd(306, (i) => (i % 7 ? 0 : 1)), plan, SCREEN);
  assertApart(grown);
  const way = moved(plan, grown, [...plan.agents.keys()]);
  assert.ok(way.filter((d) => d === 0).length > 290, `${way.filter((d) => d > 0).length} moved`);
  assert.ok(Math.max(...way) < 3, `one moved by ${Math.max(...way)}`);
});

test('an agent that leaves the period leaves a gap, nothing closes it', () => {
  const plan = layout(crowd(60), null, SCREEN);
  const fewer = crowd(60);
  fewer.agents = fewer.agents.filter((a) => a.id !== 'a4');
  const after = layout(fewer, plan, SCREEN);
  assert.ok(moved(plan, after, fewer.agents.map((a) => a.id)).every((d) => d === 0));
});

test('a host that answers later does not move the first', () => {
  const both = crowd(100);
  const plan = layout(onlyHost(both, 'two'), null, SCREEN);
  const after = layout(both, plan, SCREEN);
  assertApart(after);
  assert.ok(moved(plan, after, [...plan.agents.keys()]).every((d) => d === 0));
});

test('upright, hosts stand one below the other, and turning the phone keeps their insides', () => {
  const swarm = crowd(100);
  const wide = layout(swarm, null, SCREEN);
  const tall = layout(swarm, wide, { width: 390, height: 700 });
  const [one, two] = [...tall.hosts.values()];
  assert.ok(two.y - two.r > one.y + one.r && two.x === one.x);
  assert.deepEqual(tall.local, wide.local);
});
