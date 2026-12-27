// Draws a swarm on a canvas and makes it usable: tap, drag, pinch, wheel. It knows neither the
// daemon nor the page: nodes and edges come in, `onSelect(id | null)` goes out.
//
// Speed: drawing a thousand curves takes a phone longer than a frame. So everything but the texts
// is painted once onto a sheet somewhat larger than the canvas, and while the picture moves only
// that sheet is shifted and scaled, with a sheet of the whole swarm below it for the edges. At rest
// a new, sharp one is painted. The rings of agents at work are on a canvas of their own above it.
// Nothing is drawn while nothing moves.

import { hash, layout, type AgentPlace, type HostPlace, type PersonPlace, type Plan } from './layout';
import { PERSON, type AgentNode, type Edge, type HostNode, type PersonNode, type Role, type Swarm } from './model';
import { SHAPES } from './shapes';

const MORPH_MS = 450;
const PULSE_MS = 2400;
const PULSE_FRAME_MS = 66; // 15 frames a second do for a calm pulse
const REST_MS = 160; // after the last gesture: then a sharp picture is painted
const FINGER = 24; // how far beside a node a finger may land (px)
const MAX_ZOOM = 12;
const TEXT_ABOVE = 28; // the user's name over the picture, a host's under it (px)
const TEXT_BELOW = 42;
const ARROWS = 60;
const LINE = 22; // of printed text, with its base line at BASE
const BASE = 16;
const PATH_SIZE = 12;
const MARGIN = 0.25; // of a sheet around the canvas, on each side
const SHEET_PIXELS = 6_000_000;

export interface GraphOptions {
  onSelect: (id: string | null) => void;
  /** After panning and zooming: whether the whole swarm is in view. */
  onView: (whole: boolean) => void;
  agentName: (node: AgentNode) => string;
  /** Lines under the name of a host, and above the user's bar. */
  hostNote: (node: HostNode) => string;
  personLabel: (node: PersonNode) => string;
}

/** What is covered at the edges of the canvas (px). */
export interface Inset {
  right: number;
  bottom: number;
}

interface View {
  x: number;
  y: number;
  k: number;
}

/** What a later visit needs to show the same picture. */
export interface Saved {
  plan: Plan;
  view: View;
  whole: boolean;
}

interface Spot {
  x: number;
  y: number;
  r: number;
}

type End = AgentPlace | PersonPlace;

/** All messages, or the start, between two nodes. */
interface Link {
  a: End;
  b: End;
  kind: Edge['kind'];
  /** Messages from a to b and back. */
  there: number;
  back: number;
  strong: boolean;
  side: number;
}

interface Label {
  text: string;
  /** In the coordinates of the layout, and pixels to add. */
  x: number;
  y: number;
  dy: number;
  size: number;
  weight: number;
  color: string;
  /** Kept within the canvas. */
  hold: boolean;
  /** Where it is printed on the sheet of texts. */
  at?: { x: number; y: number; width: number };
}

/** What one is painted on ahead, for a part of the layout. */
interface Sheet {
  canvas: HTMLCanvasElement;
  context: CanvasRenderingContext2D;
  view: View;
  width: number;
  height: number;
  /** It shows how things are now. */
  current: boolean;
}

/** Lines or shapes of one look, in the coordinates of the layout; widths in pixels. */
interface Batch {
  /** Several: one path with very many curves is slow on graphics chips. */
  paths: Path2D[];
  /** Curves or shapes in the last path. */
  size: number;
  color: string;
  alpha: number;
  width: number;
  fill?: number;
  dash?: number;
}

const lerp = (a: number, b: number, t: number) => a + (b - a) * t;
const ease = (t: number) => 1 - (1 - t) ** 3;
const between = (value: number, low: number, high: number) => Math.min(Math.max(value, low), high);
const shorten = (text: string, length: number) => (text.length > length ? `${text.slice(0, length - 1).trimEnd()}…` : text);

const COLORS = {
  page: '--bg',
  ink: '--text',
  soft: '--text-2',
  faint: '--text-3',
  outline: '--border-strong',
  line: '--sw-line',
  strong: '--sw-strong',
  person: '--sw-person',
  needs: '--amber',
  error: '--red',
  review: '--green',
  agent: '--sw-agent',
  user: '--sw-user',
  schedule: '--sw-schedule',
  coordinator: '--sw-coordinator',
  api: '--sw-api',
  unknown: '--sw-unknown',
} as const;

export class Graph {
  readonly #canvas: HTMLCanvasElement;
  readonly #overlay: HTMLCanvasElement;
  readonly #context: CanvasRenderingContext2D;
  /** What is drawn on at the moment: the canvas or a sheet. */
  #on: CanvasRenderingContext2D;
  /** The surroundings of the view, and the whole swarm. */
  #sheet = newSheet();
  #backdrop = newSheet();
  /** The chosen texts, printed once: outlined text is slow to draw. */
  readonly #print = document.createElement('canvas').getContext('2d')!;
  readonly #rings: CanvasRenderingContext2D;
  readonly #options: GraphOptions;
  readonly #calm = matchMedia('(prefers-reduced-motion: reduce)');
  readonly #observer: ResizeObserver;
  #colors = {} as Record<keyof typeof COLORS, string>;
  #font = 'sans-serif';
  #width = 0;
  #height = 0;
  #ratio = 1;
  #inset: Inset = { right: 0, bottom: 0 };

  #swarm: Swarm | null = null;
  #plan: Plan | null = null;
  #agents: AgentPlace[] = []; // large ones first
  #links: Link[] = [];
  #hostLinks: { a: HostPlace; b: HostPlace; there: number; back: number }[] = [];
  #neighbours = new Map<string, number>();
  #selected: string | null = null;

  /** Where everything is drawn right now; differs from the plan only while it moves there. */
  #spots = new Map<string, Spot>();
  #morph: { start: number; from: Map<string, Spot> } | null = null;
  #lines: Batch[] = [];
  #shapes: Batch[] = [];
  #stale = true; // #lines and #shapes
  #labels: Label[] | null = null;
  #widths = new Map<string, number>();

  #view: View = { x: 0, y: 0, k: 1 };
  #flight: { start: number; from: View; to: View } | null = null;
  #whole = true;
  /** The user moved the picture or selected something. */
  touched = false;

  #visible = true;
  #frame = 0;
  #timer: number | undefined;
  #gestureAt = -Infinity;
  /** The picture was moved by hand since the last frame. */
  #handled = false;
  #dirty = true;
  #ringsShown = false;

  constructor(canvas: HTMLCanvasElement, overlay: HTMLCanvasElement, options: GraphOptions, saved?: Saved) {
    this.#canvas = canvas;
    this.#overlay = overlay;
    this.#context = canvas.getContext('2d')!;
    this.#on = this.#context;
    this.#rings = overlay.getContext('2d')!;
    this.#options = options;
    if (saved) {
      this.#plan = saved.plan;
      this.#view = saved.view;
      this.#whole = saved.whole;
      this.touched = !saved.whole;
    }
    canvas.addEventListener('pointerdown', this.#onDown);
    canvas.addEventListener('pointermove', this.#onMove);
    canvas.addEventListener('pointerup', this.#onUp);
    canvas.addEventListener('pointercancel', this.#onUp);
    canvas.addEventListener('wheel', this.#onWheel, { passive: false });
    this.#calm.addEventListener('change', this.#redraw);
    this.#observer = new ResizeObserver(this.#onResize);
    this.#observer.observe(canvas);
    this.#onResize();
  }

  // ─── From outside ───────────────────────────────────────────────────────────────────────────

  /** New data. `fresh` arranges everything anew (another period), else each node keeps its place. */
  setData(swarm: Swarm, fresh: boolean) {
    const before = this.#swarm;
    this.#swarm = swarm;
    if (fresh || !before || !this.#plan || !sameShape(before, swarm)) return this.#arrange(fresh);
    const same = sameLook(before, swarm);
    // Only states, names and counts of messages changed.
    for (const node of swarm.agents) this.#plan.agents.get(node.id)!.node = node;
    for (const node of swarm.hosts) this.#plan.hosts.get(node.id)!.node = node;
    for (const node of swarm.groups) this.#plan.groups.get(node.id)!.node = node;
    this.#plan.person.node = swarm.person;
    if (same) return;
    this.#prepare();
    this.#restyle();
  }

  /** `jump` brings the node into the middle; else the picture moves only if it were covered. */
  select(id: string | null, jump = false) {
    const changed = this.#selected !== id;
    this.#selected = id;
    if (changed) {
      if (id) this.touched = true;
      this.#prepare();
      this.#options.onSelect(id); // may set the inset
    }
    this.#uncover(jump);
    this.#restyle();
  }

  get selected(): string | null {
    return this.#selected;
  }

  /** Moves the selected node into sight, with `always` into the middle. */
  #uncover(always = false) {
    const place = this.#end(this.#selected);
    if (!place) return;
    const view = this.#flight?.to ?? this.#view;
    const x = (place.x - view.x) * view.k + this.#width / 2;
    const y = (place.y - view.y) * view.k + this.#height / 2;
    const { right, bottom } = this.#inset;
    if (!always && x >= 24 && x <= this.#width - right - 24 && y >= 12 && y <= this.#height - bottom - 40) return;
    const k = always && place.id !== PERSON ? between(view.k, 9 / place.r, MAX_ZOOM) : view.k;
    this.#moveTo({ k, x: place.x + right / 2 / k, y: place.y + bottom / 2 / k }, false);
  }

  /** The whole swarm again. */
  reset() {
    this.#moveTo(this.#fit(), true);
  }

  zoom(factor: number) {
    const [x, y] = [(this.#width - this.#inset.right) / 2, (this.#height - this.#inset.bottom) / 2];
    const [wx, wy] = this.#toWorld(x, y);
    const k = this.#clamp({ ...this.#view, k: (this.#flight?.to.k ?? this.#view.k) * factor }).k;
    this.touched = true;
    this.#moveTo(this.#clamp({ k, x: wx - (x - this.#width / 2) / k, y: wy - (y - this.#height / 2) / k }), false);
  }

  setInset(inset: Inset) {
    if (inset.right === this.#inset.right && inset.bottom === this.#inset.bottom) return;
    this.#inset = inset;
    if (!this.#plan || !this.#swarm) return;
    if (this.#whole) this.#moveTo(this.#fit(), true);
    else this.#uncover();
  }

  /** Colours and font as the page has them now. */
  setTheme() {
    const style = getComputedStyle(this.#canvas);
    for (const [name, variable] of Object.entries(COLORS)) this.#colors[name as keyof typeof COLORS] = style.getPropertyValue(variable).trim();
    this.#font = style.fontFamily;
    this.#widths.clear();
    this.#restyle();
  }

  /** Off: nothing moves and nothing is drawn. */
  setVisible(visible: boolean) {
    this.#visible = visible;
    clearTimeout(this.#timer);
    if (visible) this.#redraw();
  }

  save(): Saved | undefined {
    return this.#plan && this.#swarm ? { plan: this.#plan, view: this.#flight?.to ?? this.#view, whole: this.#whole } : undefined;
  }

  destroy() {
    this.#visible = false;
    clearTimeout(this.#timer);
    cancelAnimationFrame(this.#frame);
    this.#observer.disconnect();
    this.#calm.removeEventListener('change', this.#redraw);
  }

  // ─── View ───────────────────────────────────────────────────────────────────────────────────

  #fit(): View {
    if (!this.#plan) return { x: 0, y: 0, k: 1 };
    const { left, right, top, bottom } = this.#plan.bounds;
    const width = Math.max(this.#width - this.#inset.right, 80);
    const height = Math.max(this.#height - this.#inset.bottom - TEXT_ABOVE - TEXT_BELOW, 80);
    const k = Math.min(width / (right - left), height / (bottom - top), 3);
    const below = this.#inset.bottom + TEXT_BELOW - TEXT_ABOVE;
    return { x: (left + right) / 2 + this.#inset.right / 2 / k, y: (top + bottom) / 2 + below / 2 / k, k };
  }

  #toScreen(x: number, y: number): [number, number] {
    const { x: cx, y: cy, k } = this.#view;
    return [(x - cx) * k + this.#width / 2, (y - cy) * k + this.#height / 2];
  }

  #toWorld(x: number, y: number): [number, number] {
    const { x: cx, y: cy, k } = this.#view;
    return [(x - this.#width / 2) / k + cx, (y - this.#height / 2) / k + cy];
  }

  #clamp(view: View): View {
    if (!this.#plan) return view;
    const { left, right, top, bottom } = this.#plan.bounds;
    return { k: between(view.k, this.#fit().k * 0.7, MAX_ZOOM), x: between(view.x, left, right), y: between(view.y, top, bottom) };
  }

  #setWhole(whole: boolean) {
    if (this.#whole === whole) return;
    this.#whole = whole;
    this.#options.onView(whole);
  }

  #moveTo(to: View, whole: boolean) {
    this.#setWhole(whole);
    this.#labels = null;
    this.#flight = this.#calm.matches ? null : { start: performance.now(), from: this.#view, to };
    if (!this.#flight) this.#view = to;
    this.#redraw();
  }

  #zoomAt(x: number, y: number, factor: number) {
    const [wx, wy] = this.#toWorld(x, y);
    const { k } = this.#clamp({ ...this.#view, k: this.#view.k * factor });
    this.#gesture({ k, x: wx - (x - this.#width / 2) / k, y: wy - (y - this.#height / 2) / k });
  }

  #gesture(view: View) {
    this.#flight = null;
    this.#view = this.#clamp(view);
    this.touched = true;
    this.#setWhole(false);
    this.#gestureAt = performance.now();
    this.#handled = true;
    this.#redraw();
  }

  // ─── Data ───────────────────────────────────────────────────────────────────────────────────

  #end(id: string | null): End | undefined {
    if (!id || !this.#plan) return undefined;
    return id === PERSON ? this.#plan.person : this.#plan.agents.get(id);
  }

  #arrange(fresh: boolean) {
    const swarm = this.#swarm;
    if (!this.#width || !swarm) return;
    const before = this.#spots;
    const plan = layout(swarm, fresh ? null : this.#plan, { width: this.#width, height: this.#height });
    this.#plan = plan;
    if (this.#selected && !this.#end(this.#selected)) this.select(null);
    this.#prepare();
    this.#spots = new Map();
    const from = new Map<string, Spot>();
    let moves = false;
    for (const places of [plan.agents, plan.groups, plan.hosts, new Map([[PERSON, plan.person]])]) {
      for (const { id, x, y, r } of places.values()) {
        const start = before.get(id) ?? { x, y, r: 0 };
        moves ||= !!before.size && (Math.hypot(start.x - x, start.y - y) + Math.abs(start.r - r)) * this.#view.k > 2;
        from.set(id, start);
        this.#spots.set(id, { x, y, r });
      }
    }
    this.#morph = moves && !this.#calm.matches ? { start: performance.now(), from } : null;
    if (this.#whole) {
      const to = this.#fit();
      if (!before.size) this.#view = to;
      // A turn more somewhere does not shift the whole picture.
      else if (fresh || this.#outgrown(to)) this.#moveTo(to, true);
    }
    this.#restyle();
  }

  /** The view of the whole cuts something off, or is clearly too small or beside it. */
  #outgrown(to: View): boolean {
    const { k, x, y } = this.#flight?.to ?? this.#view;
    return k > to.k * 1.01 || k < to.k * 0.92 || Math.abs(x - to.x) * k > 12 || Math.abs(y - to.y) * k > 12;
  }

  /** Links, neighbours and the order of drawing. */
  #prepare() {
    const plan = this.#plan;
    if (!plan || !this.#swarm) return;
    this.#agents = [...plan.agents.values()].sort((a, b) => b.r - a.r);
    this.#neighbours = new Map();
    const links = new Map<string, Link>();
    const hosts = new Map<string, { a: HostPlace; b: HostPlace; there: number; back: number }>();
    for (const { source, target, kind, count } of this.#swarm.edges) {
      const from = this.#end(source);
      const to = this.#end(target);
      if (!from || !to) continue;
      if (this.#selected === source || this.#selected === target) {
        const other = this.#selected === source ? target : source;
        this.#neighbours.set(other, (this.#neighbours.get(other) ?? 0) + (kind === 'message' ? count : 0));
      }
      const ahead = source < target;
      const key = ahead ? `${kind} ${source} ${target}` : `${kind} ${target} ${source}`;
      let link = links.get(key);
      if (!link) {
        const [a, b] = ahead ? [from, to] : [to, from];
        links.set(key, (link = { a, b, kind, there: 0, back: 0, strong: false, side: hash(a.id + b.id) < 0.5 ? -1 : 1 }));
      }
      link[ahead ? 'there' : 'back'] += count;
      if (kind === 'message' && 'host' in from && 'host' in to && from.host !== to.host) {
        const first = from.host.id < to.host.id;
        const pair = first ? `${from.host.id} ${to.host.id}` : `${to.host.id} ${from.host.id}`;
        let sum = hosts.get(pair);
        if (!sum) hosts.set(pair, (sum = first ? { a: from.host, b: to.host, there: 0, back: 0 } : { a: to.host, b: from.host, there: 0, back: 0 }));
        sum[first ? 'there' : 'back'] += count;
      }
    }
    this.#links = [...links.values()];
    this.#hostLinks = [...hosts.values()];
    // Bold are the busiest six percent, but only from five messages on.
    const talk = this.#links.filter((l) => l.kind === 'message' && !isPerson(l.a) && !isPerson(l.b));
    const counts = talk.map((l) => l.there + l.back).sort((a, b) => b - a);
    const least = Math.max(counts[Math.floor(counts.length * 0.06)] ?? Infinity, 5);
    for (const link of talk) link.strong = link.there + link.back >= least;
  }

  // ─── Paths ──────────────────────────────────────────────────────────────────────────────────

  #spot(place: { id: string }): Spot {
    return this.#spots.get(place.id)!;
  }

  #mine(link: Link): boolean {
    return this.#selected !== null && (link.a.id === this.#selected || link.b.id === this.#selected);
  }

  /** Collects lines and shapes by look; needed after every change except of the view. */
  #collect() {
    const colors = this.#colors;
    const focus = this.#selected !== null;
    const weak = new Map<string, Batch>();
    const strong = new Map<string, Batch>();
    const batch = (into: Map<string, Batch>, look: Omit<Batch, 'paths' | 'size'>): Path2D => {
      const key = `${look.color} ${look.alpha} ${look.width} ${look.fill} ${look.dash}`;
      let found = into.get(key);
      if (!found) into.set(key, (found = { ...look, paths: [], size: PATH_SIZE }));
      if (found.size++ >= PATH_SIZE) {
        found.paths.push(new Path2D());
        found.size = 1;
      }
      return found.paths.at(-1)!;
    };
    const step = (width: number) => Math.round(width * 2.5) / 2.5; // few widths, few batches

    // Hundreds of lines from the user would make one solid shape.
    const thin = Math.min(1, Math.sqrt(150 / Math.max(this.#links.filter((l) => isPerson(l.a) || isPerson(l.b)).length, 1)));
    // While everything moves to its place there are no lines yet.
    for (const link of this.#morph ? [] : this.#links) {
      const mine = this.#mine(link);
      const person = isPerson(link.a) || isPerson(link.b);
      const count = link.there + link.back;
      const fade = focus && !mine ? 0.2 : 1;
      if (person) {
        const alpha = (!mine ? 0.32 * thin : this.#selected === PERSON ? 0.5 : 0.85) * fade;
        const path = batch(mine ? strong : weak, { color: colors.person, alpha, width: step((mine ? 1.2 : 0.8) + Math.log2(count) * 0.45) });
        this.#personCurve(path, (isPerson(link.a) ? link.b : link.a) as AgentPlace);
        continue;
      }
      const a = link.a as AgentPlace;
      const b = link.b as AgentPlace;
      // Between hosts one line per pair of hosts stands for all, unless they are asked for.
      if (a.host !== b.host && !mine) continue;
      const bold = link.strong || mine;
      const look = bold
        ? { color: colors.strong, alpha: fade * (link.strong ? 0.85 : 0.6), width: link.kind === 'started' ? 1 : step(Math.min(1 + Math.log2(count) * 0.6, 5.5)) }
        : { color: colors.line, alpha: fade * (link.kind === 'started' ? 0.45 : 0.75), width: link.kind === 'started' ? 0.6 : step(0.7 + Math.log2(count) * 0.2) };
      const [p, q] = [this.#spot(a), this.#spot(b)];
      const [cx, cy] = bent(p, q, bendOf(link, bold));
      const path = batch(bold ? strong : weak, link.kind === 'started' && mine ? { ...look, dash: 4 } : look);
      path.moveTo(p.x, p.y);
      path.quadraticCurveTo(cx, cy, q.x, q.y);
    }
    this.#lines = [...weak.values(), ...strong.values()];

    const shapes = new Map<string, Batch>();
    const least = 1.1 / Math.min(this.#fit().k, 1); // never less than a dot
    for (const place of this.#agents) {
      const { role, state } = place.node;
      const spot = this.#spot(place);
      const faded = focus && place.id !== this.#selected && !this.#neighbours.has(place.id);
      const look = LOOKS[state] ?? LOOKS.idle!;
      const path = batch(shapes, { color: colors[role], alpha: (look.alpha ?? 1) * (faded ? 0.14 : 1), fill: look.fill, width: look.fill < 1 ? 1.2 : 0, dash: look.dash });
      shape(path, role, spot.x, spot.y, spot.r && Math.max(spot.r, least));
    }
    this.#shapes = [...shapes.values()];
    this.#stale = false;
  }

  /** From the user's bar to an agent, around the hosts in between. */
  #personCurve(path: Path2D, target: AgentPlace) {
    const plan = this.#plan!;
    const person = plan.person;
    const bar = this.#spot(person);
    const { x, y } = this.#spot(target);
    const host = this.#spot(target.host);
    const first = this.#topHost;
    const top = this.#spot(first);
    const drop = top.y - top.r - bar.y;
    const lean = between((x - bar.x) / (person.half * 2), -1, 1);
    path.moveTo(bar.x + lean * person.half, bar.y + bar.r);
    if (plan.portrait && target.host !== first) {
      const side = (x < host.x ? -1 : 1) * Math.max(top.r, host.r) * 1.5;
      path.bezierCurveTo(host.x + side, bar.y + drop, host.x + side, y - host.r * 0.4, x, y);
    } else {
      path.bezierCurveTo(bar.x + lean * person.half, bar.y + drop, lerp(host.x, x, 0.5), Math.min(host.y - host.r, y - 30), x, y);
    }
  }

  get #topHost(): HostPlace {
    let top: HostPlace | undefined;
    for (const host of this.#plan!.hosts.values()) if (!host.empty && (!top || host.y < top.y)) top = host;
    return top ?? this.#plan!.hosts.values().next().value!;
  }

  // ─── Drawing ────────────────────────────────────────────────────────────────────────────────

  #drawScene(moving: boolean) {
    const c = this.#context;
    if (this.#stale && (!moving || this.#morph)) {
      this.#collect();
      this.#sheet.current = this.#backdrop.current = false;
    }
    const view = this.#view;
    if (this.#morph) {
      this.#paint(this.#sheet, view, this.#width, this.#height, this.#ratio);
    } else if (!moving || !this.#sheet.width) {
      const margin = this.#whole ? 0 : MARGIN;
      const [width, height] = [this.#width * (1 + 2 * margin), this.#height * (1 + 2 * margin)];
      const { x, y, k } = this.#sheet.view;
      if (!this.#sheet.current || x !== view.x || y !== view.y || k !== view.k || this.#sheet.width !== width) {
        this.#paint(this.#sheet, view, width, height, Math.min(this.#ratio, Math.sqrt(SHEET_PIXELS / (width * height))));
      }
    }
    c.setTransform(this.#ratio, 0, 0, this.#ratio, 0, 0);
    c.globalAlpha = 1;
    if (!this.#covers(this.#sheet)) {
      if (!this.#backdrop.current) this.#paint(this.#backdrop, this.#fit(), this.#width, this.#height, Math.min(this.#ratio, 1.5));
      c.fillStyle = this.#colors.page;
      c.fillRect(0, 0, this.#width, this.#height);
      this.#show(this.#backdrop);
    }
    this.#show(this.#sheet);
    // While the picture moves the same texts move along; which ones fit is decided at rest.
    if (this.#morph) return;
    if (!moving || !this.#labels) this.#printLabels((this.#labels = this.#chooseLabels()));
    this.#drawLabels(this.#labels);
  }

  #covers({ view, width, height }: Sheet): boolean {
    const { x, y, k } = this.#view;
    const room = (size: number, sheet: number) => sheet / 2 / view.k - size / 2 / k + 0.001;
    return Math.abs(x - view.x) <= room(this.#width, width) && Math.abs(y - view.y) <= room(this.#height, height);
  }

  /** Puts a sheet where its part of the layout is in the view. */
  #show({ canvas, view, width, height }: Sheet) {
    const scale = this.#view.k / view.k;
    const [x, y] = this.#toScreen(view.x, view.y);
    this.#context.drawImage(canvas, x - (width / 2) * scale, y - (height / 2) * scale, width * scale, height * scale);
  }

  /** Paints everything but the texts. */
  #paint(sheet: Sheet, view: View, width: number, height: number, ratio: number) {
    const [w, h] = [Math.round(width * ratio), Math.round(height * ratio)];
    if (sheet.canvas.width !== w || sheet.canvas.height !== h) Object.assign(sheet.canvas, { width: w, height: h });
    Object.assign(sheet, { view, width, height, current: true });
    // For this long the sheet is the canvas.
    const own = { view: this.#view, width: this.#width, height: this.#height, ratio: this.#ratio };
    [this.#view, this.#width, this.#height, this.#ratio, this.#on] = [view, width, height, ratio, sheet.context];
    this.#drawAll();
    [this.#view, this.#width, this.#height, this.#ratio, this.#on] = [own.view, own.width, own.height, own.ratio, this.#context];
  }

  #drawAll() {
    const c = this.#on;
    const { x, y, k } = this.#view;
    const ratio = this.#ratio;
    c.setTransform(1, 0, 0, 1, 0, 0);
    c.globalAlpha = 1;
    c.fillStyle = this.#colors.page;
    c.fillRect(0, 0, c.canvas.width, c.canvas.height);
    c.setTransform(ratio * k, 0, 0, ratio * k, ratio * (this.#width / 2 - x * k), ratio * (this.#height / 2 - y * k));
    this.#drawHosts(k);
    c.lineCap = 'round';
    for (const { paths, color, alpha, width, dash } of this.#lines) {
      c.globalAlpha = alpha;
      c.strokeStyle = color;
      c.lineWidth = width / k;
      if (dash) c.setLineDash([dash / k, dash / k]);
      for (const path of paths) c.stroke(path);
      if (dash) c.setLineDash([]);
    }
    for (const { paths, color, alpha, width, fill, dash } of this.#shapes) {
      if (fill! < 1) {
        // Lines end at a shape one can look into, too.
        c.fillStyle = this.#colors.page;
        c.globalAlpha = alpha;
        for (const path of paths) c.fill(path, 'evenodd');
      }
      c.fillStyle = color;
      c.globalAlpha = alpha * fill!;
      for (const path of paths) c.fill(path, 'evenodd');
      if (!width) continue;
      c.globalAlpha = alpha;
      c.strokeStyle = color;
      c.lineWidth = width / k;
      if (dash) c.setLineDash([dash / k, dash / k]);
      for (const path of paths) c.stroke(path);
      if (dash) c.setLineDash([]);
    }
    c.globalAlpha = 1;
    c.setTransform(ratio, 0, 0, ratio, 0, 0);
    this.#drawBetween();
    this.#drawArrows();
    this.#drawMarks();
    this.#drawPerson();
  }

  #drawHosts(k: number) {
    const c = this.#on;
    c.strokeStyle = this.#colors.outline;
    c.lineWidth = 1 / k;
    for (const host of this.#plan!.hosts.values()) {
      const { x, y, r } = this.#spot(host);
      c.setLineDash(host.node.status === 'ok' ? [] : [5 / k, 5 / k]);
      c.beginPath();
      c.arc(x, y, r, 0, Math.PI * 2);
      c.stroke();
    }
    c.setLineDash([]);
  }

  #drawBetween() {
    const c = this.#on;
    for (const { a, b, there, back } of this.#hostLinks) {
      const from = this.#spot(a);
      const to = this.#spot(b);
      const angle = Math.atan2(to.y - from.y, to.x - from.x);
      // Beside the middle, where the name of the host is.
      const [x1, y1] = this.#toScreen(from.x + Math.cos(angle + 0.75) * from.r, from.y + Math.sin(angle + 0.75) * from.r);
      const [x2, y2] = this.#toScreen(to.x - Math.cos(angle - 0.75) * to.r, to.y - Math.sin(angle - 0.75) * to.r);
      const [p, q] = [{ x: x1, y: y1 }, { x: x2, y: y2 }];
      const [cx, cy] = bent(p, q, -0.12);
      const width = Math.min(1 + Math.log2(there + back) * 0.7, 6) * between(this.#view.k + 0.3, 0.5, 1);
      c.globalAlpha = this.#selected ? 0.12 : 0.85;
      c.strokeStyle = c.fillStyle = this.#colors.strong;
      c.lineWidth = width;
      c.lineCap = 'butt';
      c.beginPath();
      c.moveTo(x1, y1);
      c.quadraticCurveTo(cx, cy, x2, y2);
      c.stroke();
      if (there) arrow(c, cx, cy, x2, y2, 0, width);
      if (back) arrow(c, cx, cy, x1, y1, 0, width);
    }
    c.globalAlpha = 1;
  }

  /** Who writes to whom: at the bold lines, and at all of the selected node. */
  #drawArrows() {
    const c = this.#on;
    const { k } = this.#view;
    c.fillStyle = this.#colors.strong;
    let left = ARROWS;
    for (const link of this.#links) {
      const mine = this.#mine(link);
      if (link.kind !== 'message' || isPerson(link.a) || isPerson(link.b) || !(mine || (link.strong && !this.#selected))) continue;
      if (link.a.host !== link.b.host && !mine) continue;
      const [p, q] = [this.#spot(link.a), this.#spot(link.b)];
      // At small shapes a head would hide more than it says.
      if (Math.max(p.r, q.r) * k < 7) continue;
      if (!left--) return;
      const [x1, y1] = this.#toScreen(p.x, p.y);
      const [x2, y2] = this.#toScreen(q.x, q.y);
      const [cx, cy] = bent({ x: x1, y: y1 }, { x: x2, y: y2 }, bendOf(link, true));
      const width = Math.min(1 + Math.log2(link.there + link.back) * 0.6, 5.5);
      if (link.there) arrow(c, cx, cy, x2, y2, q.r * k, width);
      if (link.back) arrow(c, cx, cy, x1, y1, p.r * k, width);
    }
  }

  /** States that ask for a look, and the selection. */
  #drawMarks() {
    const c = this.#on;
    const { k } = this.#view;
    for (const place of this.#agents) {
      const { state } = place.node;
      const chosen = place.id === this.#selected;
      const mark = MARKS[state];
      if (!mark && !chosen) continue;
      const spot = this.#spot(place);
      const [x, y] = this.#toScreen(spot.x, spot.y);
      const r = spot.r * k;
      if (x < -r - 12 || x > this.#width + r + 12 || y < -r - 12 || y > this.#height + r + 12) continue;
      c.globalAlpha = this.#selected && !chosen && !this.#neighbours.has(place.id) ? 0.2 : 1;
      if (chosen) ring(c, x, y, r * 1.1 + 3, this.#colors.ink, 2);
      if (!mark) continue;
      const color = this.#colors[mark.color];
      const m = between(0.45 + r / 14, 0.6, 1); // smaller at a small shape
      if (mark.ring) ring(c, x, y, r * 1.1 + 4.5 * m, color, mark.ring * m);
      if (!mark.always && r < 7) continue;
      const [mx, my] = [x + r * 0.75 + 4 * m, y - r * 0.75 - 4 * m];
      c.fillStyle = color;
      c.beginPath();
      c.arc(mx, my, 6.5 * m, 0, Math.PI * 2);
      c.fill();
      c.strokeStyle = this.#colors.page;
      c.lineWidth = 1.7 * m;
      c.lineCap = 'round';
      c.beginPath();
      for (const [x1, y1, x2, y2] of mark.lines) {
        c.moveTo(mx + x1 * m, my + y1 * m);
        c.lineTo(mx + x2 * m, my + y2 * m);
      }
      c.stroke();
    }
    c.globalAlpha = 1;
  }

  #drawPerson() {
    const c = this.#on;
    const { half } = this.#plan!.person;
    const { x, y, r } = this.#spot(this.#plan!.person);
    const [x1, y1] = this.#toScreen(x - half, y);
    const [x2] = this.#toScreen(x + half, y);
    c.strokeStyle = this.#colors.person;
    c.lineWidth = between(r * 2 * this.#view.k, 6, 14);
    c.lineCap = 'butt';
    c.beginPath();
    c.moveTo(x1, y1);
    c.lineTo(x2, y1);
    c.stroke();
  }

  #textWidth(text: string, size: number, weight: number): number {
    const key = `${weight} ${size} ${text}`;
    let width = this.#widths.get(key);
    if (width === undefined) {
      if (this.#widths.size > 5000) this.#widths.clear();
      this.#context.font = `${weight} ${size}px ${this.#font}`;
      this.#widths.set(key, (width = this.#context.measureText(text).width));
    }
    return width;
  }

  /** The texts there is room for, the important ones first. */
  #chooseLabels(): Label[] {
    const plan = this.#plan!;
    const { k } = this.#view;
    const { ink, soft, needs } = this.#colors;
    const labels: Label[] = [];
    const taken: [number, number, number, number][] = [];
    /** Writes only where nothing is yet; `hold`: always, and within the canvas. */
    const write = (text: string, x: number, y: number, dy: number, size: number, color: string, weight = 400, hold = false, circles?: [number, number, number][]): boolean => {
      let [sx, sy] = this.#toScreen(x, y);
      sy += dy;
      if (sx < -60 || sx > this.#width + 60 || sy < -20 || sy > this.#height + 20) return false;
      const half = this.#textWidth(text, size, weight) / 2 + 3;
      if (hold && sx > 0 && sx < this.#width) sx = Math.max(half, Math.min(this.#width - half, sx));
      const area: [number, number, number, number] = [sx - half, sy - size, sx + half, sy + 4];
      if (!hold && taken.some((o) => area[0] < o[2] && area[2] > o[0] && area[1] < o[3] && area[3] > o[1])) return false;
      if (circles?.some(([cx, cy, r]) => Math.hypot(cx - between(cx, area[0], area[2]), cy - between(cy, area[1], area[3])) < r)) return false;
      taken.push(area);
      labels.push({ text, x, y, dy, size, weight, color, hold });
      return true;
    };

    const person = plan.person;
    write(this.#options.personLabel(person.node), person.x, person.y, -between(person.r * k, 3, 7) - 6, 13, ink, 600, true);
    for (const host of plan.hosts.values()) {
      const bottom = host.y + host.r;
      write(host.node.label, host.x, bottom, 18, 14, ink, 600, true);
      write(this.#options.hostNote(host.node), host.x, bottom, 33, 12, soft, 400, !host.empty);
    }
    const name = (place: AgentPlace, hold: boolean, color = ink) => {
      const [x, y] = this.#toScreen(place.x, place.y);
      if (x < 0 || x > this.#width || y < 0 || y > this.#height) return;
      write(shorten(this.#options.agentName(place.node), hold ? 40 : 26), place.x, place.y, place.r * k * 1.1 + 16, 12, color, hold ? 600 : 400, hold);
    };
    if (this.#selected) {
      const main = plan.agents.get(this.#selected);
      if (main) name(main, true);
      const near = [...this.#neighbours].sort((a, b) => b[1] - a[1]).slice(0, 8);
      for (const [id] of near) if (plan.agents.has(id)) name(plan.agents.get(id)!, false);
      return labels;
    }
    for (const place of this.#agents) if (place.node.state === 'needs') name(place, false, needs);
    const groups = [...plan.groups.values()].sort((a, b) => b.r - a.r);
    const circles = groups.map((g): [number, number, number] => [...this.#toScreen(g.x, g.y), (g.r - 4) * k]);
    for (const [i, group] of groups.entries()) {
      const [x, y] = [circles[i][0], circles[i][1]];
      const r = group.r * k;
      if (x < -r || x > this.#width + r || y < -r - 20 || y > this.#height + r + 20) continue;
      const label = shorten(group.node.label, 24);
      const others = circles.filter((_, j) => j !== i);
      // Above or below the project, if possible without covering a neighbour.
      if (write(label, group.x, group.y - group.r, -1, 12, soft, 600, false, others)) continue;
      if (write(label, group.x, group.y + group.r, 12, 12, soft, 600, false, others)) continue;
      write(label, group.x, group.y - group.r, -1, 12, soft, 600);
    }
    // Single agents only once zoomed in.
    if (k > this.#fit().k * 1.5) {
      for (const place of this.#agents) {
        if (place.r * k < 15) break;
        name(place, false);
      }
    }
    return labels;
  }

  #printLabels(labels: Label[]) {
    const c = this.#print;
    const width = 1024;
    let [x, y] = [0, 0];
    for (const label of labels) {
      const own = Math.ceil(this.#textWidth(label.text, label.size, label.weight)) + 6;
      if (x + own > width) [x, y] = [0, y + LINE];
      label.at = { x, y, width: own };
      x += own;
    }
    const ratio = this.#ratio;
    c.canvas.width = width * ratio; // also clears it
    c.canvas.height = (y + LINE) * ratio;
    c.setTransform(ratio, 0, 0, ratio, 0, 0);
    c.lineJoin = 'round';
    c.strokeStyle = this.#colors.page;
    c.lineWidth = 3.5;
    for (const { text, size, weight, color, at } of labels) {
      c.font = `${weight} ${size}px ${this.#font}`;
      c.strokeText(text, at!.x + 3, at!.y + BASE);
      c.fillStyle = color;
      c.fillText(text, at!.x + 3, at!.y + BASE);
    }
  }

  #drawLabels(labels: Label[]) {
    const ratio = this.#ratio;
    const sharp = (v: number) => Math.round(v * ratio) / ratio;
    for (const { x, y, dy, hold, at } of labels) {
      let [sx, sy] = this.#toScreen(x, y);
      sy += dy;
      const { x: px, y: py, width } = at!;
      if (sx < -width || sx > this.#width + width || sy < -LINE || sy > this.#height + LINE) continue;
      if (hold && sx > 0 && sx < this.#width) sx = Math.max(width / 2, Math.min(this.#width - width / 2, sx));
      this.#context.drawImage(this.#print.canvas, px * ratio, py * ratio, width * ratio, LINE * ratio, sharp(sx - width / 2), sharp(sy - BASE), width, LINE);
    }
  }

  /** Rings of the agents at work, on the canvas above. */
  #drawRings(now: number, show: boolean) {
    const c = this.#rings;
    if (this.#ringsShown) {
      c.setTransform(1, 0, 0, 1, 0, 0);
      c.clearRect(0, 0, this.#overlay.width, this.#overlay.height);
      this.#ringsShown = false;
    }
    if (!show) return;
    c.setTransform(this.#ratio, 0, 0, this.#ratio, 0, 0);
    const phase = this.#calm.matches ? 0.35 : (now % PULSE_MS) / PULSE_MS;
    for (const place of this.#agents) {
      if (place.node.state !== 'working') continue;
      const spot = this.#spot(place);
      const [x, y] = this.#toScreen(spot.x, spot.y);
      const near = !this.#selected || place.id === this.#selected || this.#neighbours.has(place.id);
      c.globalAlpha = (1 - phase) * (near ? 0.9 : 0.15);
      ring(c, x, y, spot.r * this.#view.k * 1.1 + 2 + phase * 11, this.#colors[place.node.role], 2);
      this.#ringsShown = true;
    }
  }

  // ─── Frames ─────────────────────────────────────────────────────────────────────────────────

  #step = (now: number) => {
    this.#frame = 0;
    if (!this.#visible || !this.#plan || !this.#swarm || !this.#width) return;
    if (this.#morph) {
      const t = between((now - this.#morph.start) / MORPH_MS, 0, 1);
      const e = ease(t);
      for (const places of [this.#plan.agents, this.#plan.groups, this.#plan.hosts, new Map([[PERSON, this.#plan.person]])]) {
        for (const target of places.values()) {
          const from = this.#morph.from.get(target.id)!;
          const spot = this.#spot(target);
          spot.x = lerp(from.x, target.x, e);
          spot.y = lerp(from.y, target.y, e);
          spot.r = lerp(from.r, target.r, e);
        }
      }
      if (t >= 1) this.#morph = null;
      this.#stale = this.#dirty = true;
    }
    if (this.#flight) {
      const { start, from, to } = this.#flight;
      const e = ease(between((now - start) / MORPH_MS, 0, 1));
      this.#view = { x: lerp(from.x, to.x, e), y: lerp(from.y, to.y, e), k: from.k * (to.k / from.k) ** e };
      if (e >= 1) this.#flight = null;
      this.#dirty = true;
    }
    const animated = !!(this.#morph || this.#flight);
    // Time alone does not tell: after a slow painting the next frame comes late, and a gesture that
    // goes on would meet one painting after the other.
    const pause = this.#pointers.size ? 2 * REST_MS : REST_MS;
    const resting = !this.#handled && now - this.#gestureAt >= pause && !animated;
    this.#handled = false;
    if (this.#dirty) this.#drawScene(!resting);
    this.#dirty = false;
    const working = resting && this.#agents.some((a) => a.node.state === 'working');
    this.#drawRings(now, working);
    clearTimeout(this.#timer);
    if (animated) this.#schedule();
    else if (!resting) this.#timer = window.setTimeout(this.#redraw, pause);
    else if (working && !this.#calm.matches) this.#timer = window.setTimeout(this.#schedule, PULSE_FRAME_MS);
  };

  #schedule = () => {
    if (!this.#frame && this.#visible) this.#frame = requestAnimationFrame(this.#step);
  };

  #redraw = () => {
    this.#dirty = true;
    this.#schedule();
  };

  /** Colours, states or the selection changed. */
  #restyle() {
    this.#stale = true;
    this.#labels = null;
    this.#redraw();
  }

  // ─── Pointers ───────────────────────────────────────────────────────────────────────────────

  #pointers = new Map<number, { x: number; y: number }>();
  /** Could become a tap. */
  #press: { x: number; y: number; time: number } | null = null;

  /** The nearest agent (or the user) under or beside a point. */
  #hit(x: number, y: number): string | null {
    if (!this.#plan || !this.#swarm) return null;
    const { k } = this.#view;
    let best: string | null = null;
    let nearest = FINGER;
    for (const place of this.#agents) {
      const spot = this.#spot(place);
      const [sx, sy] = this.#toScreen(spot.x, spot.y);
      const distance = Math.hypot(x - sx, y - sy) - spot.r * k;
      if (distance < nearest) {
        nearest = distance;
        best = place.id;
      }
    }
    if (nearest > 0) {
      const { person } = this.#plan;
      const [px, py] = this.#toScreen(person.x, person.y);
      if (Math.abs(x - px) < person.half * k + 10 && Math.abs(y - py) < Math.min(FINGER, nearest)) best = PERSON;
    }
    return best;
  }

  #onDown = (event: PointerEvent) => {
    if (event.button) return;
    this.#canvas.setPointerCapture(event.pointerId);
    const point = { x: event.offsetX, y: event.offsetY };
    this.#pointers.set(event.pointerId, point);
    this.#press = this.#pointers.size === 1 ? { ...point, time: event.timeStamp } : null;
    if (this.#flight) this.#setWhole(false);
    this.#flight = null;
  };

  #onMove = (event: PointerEvent) => {
    const before = this.#pointers.get(event.pointerId);
    const point = { x: event.offsetX, y: event.offsetY };
    if (!before) {
      if (event.pointerType === 'mouse') this.#canvas.style.cursor = this.#hit(point.x, point.y) ? 'pointer' : 'grab';
      return;
    }
    if (this.#press && Math.hypot(point.x - this.#press.x, point.y - this.#press.y) < 8) return;
    this.#press = null;
    this.#pointers.set(event.pointerId, point);
    const other = [...this.#pointers].find(([id]) => id !== event.pointerId)?.[1];
    const { x, y, k } = this.#view;
    if (!other) return this.#gesture({ k, x: x - (point.x - before.x) / k, y: y - (point.y - before.y) / k });
    const spread = (p: { x: number; y: number }) => Math.max(Math.hypot(p.x - other.x, p.y - other.y), 1);
    this.#view = { k, x: x - (point.x - before.x) / 2 / k, y: y - (point.y - before.y) / 2 / k };
    this.#zoomAt((point.x + other.x) / 2, (point.y + other.y) / 2, spread(point) / spread(before));
  };

  #onUp = (event: PointerEvent) => {
    this.#pointers.delete(event.pointerId);
    const press = this.#press;
    this.#press = null;
    if (press && event.type === 'pointerup' && event.timeStamp - press.time < 600) this.select(this.#hit(press.x, press.y));
  };

  #onWheel = (event: WheelEvent) => {
    event.preventDefault();
    const lines = event.deltaMode === 1 ? 16 : 1;
    this.#zoomAt(event.offsetX, event.offsetY, Math.exp(-event.deltaY * lines * (event.ctrlKey ? 0.01 : 0.0015)));
  };

  #onResize = () => {
    const { clientWidth: width, clientHeight: height } = this.#canvas;
    if (!width || !height || (width === this.#width && height === this.#height && this.#ratio === pixelRatio())) return;
    this.#width = width;
    this.#height = height;
    this.#ratio = pixelRatio();
    for (const canvas of [this.#canvas, this.#overlay]) {
      canvas.width = Math.round(width * this.#ratio);
      canvas.height = Math.round(height * this.#ratio);
    }
    this.#arrange(false);
  };
}

function newSheet(): Sheet {
  const canvas = document.createElement('canvas');
  return { canvas, context: canvas.getContext('2d', { alpha: false })!, view: { x: 0, y: 0, k: 1 }, width: 0, height: 0, current: false };
}

const pixelRatio = () => Math.min(devicePixelRatio || 1, 2);
const isPerson = (end: End): end is PersonPlace => end.id === PERSON;
const bendOf = (link: Link, bold: boolean) => link.side * (bold ? 0.2 : 0.07);

/** The state of an agent is how its shape is filled. */
const LOOKS: Partial<Record<AgentNode['state'], { fill: number; alpha?: number; dash?: number }>> = {
  idle: { fill: 1 },
  paused: { fill: 0.4 },
  hibernated: { fill: 0.4 },
  archived: { fill: 0.08, alpha: 0.8 },
  deleted: { fill: 0, alpha: 0.7, dash: 1.8 },
  unknown: { fill: 0.15, alpha: 0.6 },
};

/** A sign at the shape; `always`: also while the shape is small. */
const MARKS: Partial<Record<AgentNode['state'], { color: 'needs' | 'error' | 'review'; ring?: number; always?: boolean; lines: [number, number, number, number][] }>> = {
  needs: { color: 'needs', ring: 3, always: true, lines: [[0, -3, 0, 0.6], [0, 3, 0, 3]] },
  error: { color: 'error', ring: 1.5, always: true, lines: [[-2.2, -2.2, 2.2, 2.2], [-2.2, 2.2, 2.2, -2.2]] },
  review: { color: 'review', lines: [[-2.6, 0.2, -0.7, 2.2], [-0.7, 2.2, 2.7, -2]] },
};

/** The control point of a curve from p to q. */
const bent = (p: { x: number; y: number }, q: { x: number; y: number }, bend: number): [number, number] => [
  (p.x + q.x) / 2 - (q.y - p.y) * bend,
  (p.y + q.y) / 2 + (q.x - p.x) * bend,
];

function shape(path: Path2D, role: Role, x: number, y: number, r: number) {
  const { corners, hole } = SHAPES[role];
  if (!corners) {
    path.moveTo(x + r, y);
    path.arc(x, y, r, 0, Math.PI * 2);
    if (hole) {
      path.moveTo(x + r * 0.45, y);
      path.arc(x, y, r * 0.45, 0, Math.PI * 2);
    }
    return;
  }
  for (const [i, [cx, cy]] of corners.entries()) {
    if (i) path.lineTo(x + cx * r, y + cy * r);
    else path.moveTo(x + cx * r, y + cy * r);
  }
  path.closePath();
}

function ring(c: CanvasRenderingContext2D, x: number, y: number, r: number, color: string, width: number) {
  c.strokeStyle = color;
  c.lineWidth = width;
  c.beginPath();
  c.arc(x, y, r, 0, Math.PI * 2);
  c.stroke();
}

/** A head at the end (x, y) of a curve that comes from (cx, cy), `off` pixels before it. */
function arrow(c: CanvasRenderingContext2D, cx: number, cy: number, x: number, y: number, off: number, width: number) {
  const angle = Math.atan2(y - cy, x - cx);
  const size = 5 + width * 1.3;
  const [tx, ty] = [x - Math.cos(angle) * off, y - Math.sin(angle) * off];
  c.beginPath();
  c.moveTo(tx, ty);
  c.lineTo(tx - Math.cos(angle - 0.45) * size, ty - Math.sin(angle - 0.45) * size);
  c.lineTo(tx - Math.cos(angle + 0.45) * size, ty - Math.sin(angle + 0.45) * size);
  c.fill();
}

/** Whether two swarms of the same shape also look the same. */
function sameLook(a: Swarm, b: Swarm): boolean {
  return (
    a.person.weight === b.person.weight &&
    a.edges.length === b.edges.length &&
    a.agents.every((x, i) => x.state === b.agents[i].state && x.label === b.agents[i].label && x.role === b.agents[i].role) &&
    a.edges.every((x, i) => x.count === b.edges[i].count && x.source === b.edges[i].source && x.target === b.edges[i].target) &&
    a.groups.every((x, i) => x.label === b.groups[i].label) &&
    a.hosts.every((x, i) => x.status === b.hosts[i].status && x.label === b.hosts[i].label && x.counted === b.hosts[i].counted)
  );
}

/** Whether two swarms have the same nodes in the same places with the same sizes. */
function sameShape(a: Swarm, b: Swarm): boolean {
  if (a.agents.length !== b.agents.length || a.groups.length !== b.groups.length || a.hosts.length !== b.hosts.length) return false;
  return (
    a.agents.every((x, i) => x.id === b.agents[i].id && x.weight === b.agents[i].weight && x.parent === b.agents[i].parent) &&
    a.groups.every((x, i) => x.id === b.groups[i].id) &&
    a.hosts.every((x, i) => x.id === b.hosts[i].id)
  );
}
