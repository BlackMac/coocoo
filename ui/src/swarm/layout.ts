// Where everything in the swarm goes: agents are circles in their project, projects in their
// host. Pure computation. The same data make the same picture, and on an update everything keeps
// its place: new circles look for a gap, and only circles that touch each other move.

import type { AgentNode, GroupNode, HostNode, PersonNode, Swarm } from './model';

const AREA = 2.4; // radius at weight 1; the area grows with the weight
const DOT = 1.8; // radius at weight 0
const GOLDEN = Math.PI * (3 - Math.sqrt(5));
const AGENT_GAP = 2.6;
const GROUP_GAP = 16;
/** Placed circles may come this much closer before they give way. */
const SQUEEZE = 0.35;
// In pixels: room for the text under a host and for the user above.
const LABEL = 54;
const PERSON = 84;
/** Half the width of the text under a host without agents. */
const EMPTY_TEXT = 55;
const EMPTY_HOST = 32;
/** Angles at which hosts without agents sit beside the others. */
const CORNERS = [-0.5, Math.PI + 0.5, 0.5, Math.PI - 0.5];

interface Circle {
  id: string;
  x: number;
  y: number;
  r: number;
}

export interface HostPlace extends Circle {
  node: HostNode;
  empty: boolean;
}
export interface GroupPlace extends Circle {
  node: GroupNode;
  host: HostPlace;
}
export interface AgentPlace extends Circle {
  node: AgentNode;
  host: HostPlace;
}
/** The user is a bar, `half` as long to each side. */
export interface PersonPlace extends Circle {
  node: PersonNode;
  half: number;
}

export interface Plan {
  agents: Map<string, AgentPlace>;
  groups: Map<string, GroupPlace>;
  hosts: Map<string, HostPlace>;
  person: PersonPlace;
  portrait: boolean;
  screen: Screen;
  /** Without the texts above the user and under the lowest host. */
  bounds: { left: number; right: number; top: number; bottom: number };
  /** Places within their container, for the next update. */
  local: Map<string, { x: number; y: number }>;
}

export interface Screen {
  width: number;
  height: number;
}

export const radius = (weight: number): number => (weight > 0 ? AREA * Math.sqrt(weight) : DOT);

/** A fixed pseudo-random number in [0, 1) for an id. */
export function hash(text: string): number {
  let h = 2166136261;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 16777619);
  h ^= h >>> 15;
  return ((Math.imul(h, 2246822519) >>> 8) & 0xffffff) / 0x1000000;
}

/** Circles by where they are, to find those near a point without looking at all. */
class Grid {
  readonly #cells = new Map<number, Circle[]>();
  readonly #size: number;

  constructor(size: number) {
    this.#size = size;
  }

  add(circle: Circle) {
    const { x, y, r } = circle;
    const [left, right, top, bottom] = [x - r, x + r, y - r, y + r].map((v) => Math.floor(v / this.#size));
    for (let i = left; i <= right; i++) {
      for (let j = top; j <= bottom; j++) {
        const cell = this.#cells.get(i * 65536 + j);
        if (cell) cell.push(circle);
        else this.#cells.set(i * 65536 + j, [circle]);
      }
    }
  }

  /** A circle that comes closer than `gap` to one of radius `r` at (x, y). */
  hit(x: number, y: number, r: number, gap: number): Circle | undefined {
    const reach = r + gap;
    const right = Math.floor((x + reach) / this.#size);
    const bottom = Math.floor((y + reach) / this.#size);
    for (let i = Math.floor((x - reach) / this.#size); i <= right; i++) {
      for (let j = Math.floor((y - reach) / this.#size); j <= bottom; j++) {
        for (const other of this.#cells.get(i * 65536 + j) ?? []) if (touches(x, y, reach, other)) return other;
      }
    }
    return undefined;
  }
}

function touches(x: number, y: number, reach: number, other: Circle): boolean {
  const dx = x - other.x;
  const dy = y - other.y;
  const need = reach + other.r;
  return dx * dx + dy * dy < need * need;
}

/**
 * Puts `circle` on the free place nearest to (x, y), from the `first` try on; returns the number of
 * the try. `turn` is where the spiral of tries begins.
 */
function settle(circle: Circle, others: Grid, x: number, y: number, gap: number, step: number, turn: number, first: number): number {
  const reach = circle.r + gap;
  let blocker: Circle | undefined;
  for (let i = first; ; i++) {
    const distance = step * Math.sqrt(i);
    const px = x + Math.cos(turn + i * GOLDEN) * distance;
    const py = y + Math.sin(turn + i * GOLDEN) * distance;
    // What was in the way last time often still is.
    if (blocker && touches(px, py, reach, blocker)) continue;
    blocker = others.hit(px, py, circle.r, gap);
    if (!blocker) {
      circle.x = px;
      circle.y = py;
      return i;
    }
    // Deep inside a large circle no other try at this distance helps.
    if (blocker.x === x && blocker.y === y) i = Math.max(i, Math.floor(((reach + blocker.r) / step) ** 2) - 1);
  }
}

/** Pushes circles apart that grew into each other; the smaller one gives way. */
function separate(circles: Circle[], gap: number) {
  for (let round = 0; round < 80; round++) {
    let moved = false;
    for (let i = 0; i < circles.length; i++) {
      const a = circles[i];
      for (let j = i + 1; j < circles.length; j++) {
        const b = circles[j];
        const dx = b.x - a.x;
        const dy = b.y - a.y;
        const need = a.r + b.r + gap;
        if (dx * dx + dy * dy >= need * need) continue;
        const distance = Math.hypot(dx, dy);
        const push = need - distance;
        if (push <= 0.01) continue;
        const angle = distance > 0.01 ? Math.atan2(dy, dx) : hash(b.id) * Math.PI * 2;
        const share = (a.r * a.r) / (a.r * a.r + b.r * b.r);
        b.x += Math.cos(angle) * push * share;
        b.y += Math.sin(angle) * push * share;
        a.x -= Math.cos(angle) * push * (1 - share);
        a.y -= Math.sin(angle) * push * (1 - share);
        moved = true;
      }
    }
    if (!moved) return;
  }
}

function box(circles: Circle[]): [number, number, number, number] {
  const out: [number, number, number, number] = [Infinity, -Infinity, Infinity, -Infinity];
  for (const { x, y, r } of circles) {
    out[0] = Math.min(out[0], x - r);
    out[1] = Math.max(out[1], x + r);
    out[2] = Math.min(out[2], y - r);
    out[3] = Math.max(out[3], y + r);
  }
  return out;
}

/** Moves the circles so that their outline is around the origin. */
function center(circles: Circle[]) {
  const [left, right, top, bottom] = box(circles);
  for (const circle of circles) {
    circle.x -= (left + right) / 2;
    circle.y -= (top + bottom) / 2;
  }
}

const reach = (circles: Circle[]) => circles.reduce((most, { x, y, r }) => Math.max(most, Math.hypot(x, y) + r), 0);
const bySize = (a: Circle, b: Circle) => b.r - a.r || (a.id < b.id ? -1 : 1);

/** Places the circles of one container: those in `old` where they were, the others near `near`. */
function pack(circles: Circle[], old: Plan['local'] | undefined, gap: number, step: number, near?: (circle: Circle) => string | undefined) {
  const known: Circle[] = [];
  const fresh: Circle[] = [];
  for (const circle of circles) {
    const place = old?.get(circle.id);
    if (place) known.push(Object.assign(circle, place));
    else fresh.push(circle);
  }
  separate(known, gap * SQUEEZE);
  const byId = new Map(known.map((circle) => [circle.id, circle]));
  const placed = new Grid(step * 8);
  for (const circle of known) placed.add(circle);
  // Where a circle of the same size found no place before, there is none now.
  const tried = new Map<string, number>();
  for (const circle of fresh.sort(bySize)) {
    const start = byId.get(near?.(circle) ?? '');
    const key = `${start?.id ?? ''} ${circle.r}`;
    // A large circle needs no fine search.
    tried.set(key, settle(circle, placed, start?.x ?? 0, start?.y ?? 0, gap, Math.max(step, circle.r / 6), hash(start?.id ?? '') * Math.PI * 2, tried.get(key) ?? 0));
    placed.add(circle);
    byId.set(circle.id, circle);
  }
  if (circles.length && fresh.length === circles.length) center(circles);
}

/** `before` while it still fits, so that a container does not grow with every turn. */
const container = (content: number, margin: number, before = 0) =>
  before >= content + margin / 2 && before <= content * 1.25 + margin * 2 ? before : content + margin;

/**
 * Computes every place. `previous` is the last result, or null for a new picture. `screen` is the
 * canvas in pixels: upright, hosts stand one below the other, and the gaps for texts, which keep
 * their size on zooming, fit the view of the whole.
 */
export function layout(swarm: Swarm, previous: Plan | null, screen: Screen): Plan {
  const portrait = screen.width < screen.height;
  const old = previous?.local;
  const partner = new Map<string, string>();
  for (const edge of swarm.edges) if (edge.kind === 'started') partner.set(edge.target, edge.source);
  const members = new Map<string, (Circle & { node: AgentNode })[]>();
  for (const node of swarm.agents) {
    const circle = { id: node.id, node, x: 0, y: 0, r: radius(node.weight) };
    const list = members.get(node.parent);
    if (list) list.push(circle);
    else members.set(node.parent, [circle]);
  }
  const groupsOf = new Map<string, (Circle & { node: GroupNode })[]>();
  for (const node of swarm.groups) {
    const own = members.get(node.id) ?? [];
    pack(own, old, AGENT_GAP, 1.3, (circle) => partner.get(circle.id));
    const circle = { id: node.id, node, x: 0, y: 0, r: container(reach(own), 4, previous?.groups.get(node.id)?.r) };
    const list = groupsOf.get(node.parent);
    if (list) list.push(circle);
    else groupsOf.set(node.parent, [circle]);
  }
  const hosts = swarm.hosts.map((node): HostPlace => {
    const own = groupsOf.get(node.id) ?? [];
    pack(own, old, GROUP_GAP, 5);
    const before = previous?.hosts.get(node.id);
    const r = own.length ? Math.max(container(reach(own), 18, before?.empty ? 0 : before?.r), 60) : EMPTY_HOST;
    return { id: node.id, node, x: 0, y: 0, r, empty: !own.length };
  });

  // Hosts with agents in a row, the others small beside them.
  const full = hosts.some((host) => !host.empty) ? hosts.filter((host) => !host.empty) : hosts;
  const widest = full.reduce((most, host) => Math.max(most, host.r), 1);
  const sum = full.reduce((total, host) => total + host.r * 2, 1);
  const spare = screen.height - PERSON - (portrait ? full.length : 1) * LABEL;
  const scale = portrait
    ? Math.min(screen.width / (widest * 2.3), Math.max(spare, 100) / sum)
    : Math.min(screen.width / (sum * 1.1), Math.max(spare, 100) / (widest * 2));
  const gap = (portrait ? LABEL : 30) / Math.min(scale, 3);
  // Another shape of the screen makes another row; else each host stays where it was.
  const steady =
    previous?.portrait === portrait &&
    Math.abs(previous.screen.width - screen.width) < screen.width * 0.15 &&
    Math.abs(previous.screen.height - screen.height) < screen.height * 0.15;
  const axis = portrait ? 'y' : 'x';
  const before = (host: HostPlace) => {
    const place = steady ? previous.hosts.get(host.id) : undefined;
    return place && place.empty === host.empty ? place : undefined;
  };
  const row = [...full.filter(before).sort((a, b) => before(a)![axis] - before(b)![axis]), ...full.filter((host) => !before(host))];
  let end = -Infinity;
  for (const host of row) {
    const place = before(host);
    if (place) {
      host.x = place.x;
      host.y = place.y;
    }
    const least = end === -Infinity ? host.r : end + gap * (place ? 0.6 : 1) + host.r;
    host[axis] = place ? (end === -Infinity ? place[axis] : Math.max(place[axis], least)) : least;
    end = host[axis] + host.r;
  }
  const last = row.at(-1);
  hosts
    .filter((host) => !full.includes(host))
    .forEach((host, index) => {
      const place = before(host);
      const angle = CORNERS[index % CORNERS.length];
      const distance = last!.r + host.r + 8 + Math.floor(index / CORNERS.length) * EMPTY_HOST * 2.5;
      host.x = place?.x ?? last!.x + Math.cos(angle) * distance;
      host.y = place?.y ?? last!.y + Math.sin(angle) * distance;
    });

  const local: Plan['local'] = new Map();
  const groups: Plan['groups'] = new Map();
  const agents: Plan['agents'] = new Map();
  for (const host of hosts) {
    for (const group of groupsOf.get(host.id) ?? []) {
      local.set(group.id, { x: group.x, y: group.y });
      const x = host.x + group.x;
      const y = host.y + group.y;
      groups.set(group.id, { ...group, host, x, y });
      for (const agent of members.get(group.id) ?? []) {
        local.set(agent.id, { x: agent.x, y: agent.y });
        agents.set(agent.id, { ...agent, host, x: x + agent.x, y: y + agent.y });
      }
    }
  }

  const [left, right, top, bottom] = hosts.length ? box(hosts) : [-100, 100, 0, 100];
  const [rowLeft, rowRight] = full.length ? box(full) : [-100, 100];
  const pixel = 1 / Math.min(scale, 3);
  const person: PersonPlace = {
    id: swarm.person.id,
    node: swarm.person,
    x: (rowLeft + rowRight) / 2,
    y: top - 52 * pixel,
    half: Math.min(widest * 0.6, (portrait ? sum : rowRight - rowLeft) * 0.25),
    r: 5,
  };
  return {
    agents,
    groups,
    hosts: new Map(hosts.map((host) => [host.id, host])),
    person,
    portrait,
    screen,
    local,
    bounds: {
      left: Math.min(left - 10 * pixel, ...hosts.filter((host) => host.empty).map((host) => host.x - EMPTY_TEXT * pixel)),
      right: Math.max(right + 10 * pixel, ...hosts.filter((host) => host.empty).map((host) => host.x + EMPTY_TEXT * pixel)),
      top: person.y - person.r,
      bottom,
    },
  };
}
