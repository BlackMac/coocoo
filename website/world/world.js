// What stands and moves in the paper world. Everything is a function of the story's position `p` and the
// time, except the birds: they follow their places with a little inertia, which makes them fly.
//
// The picture follows what Coocoo does: the ring of the logo is a coordinator, a bird is an agent, a small
// table is its own branch, a big device is a host, amber is the user's word or a question for the user.

import { arc, bird, box, disc, plane, sphere } from './geometry.js';
import { KIND, LIGHTS } from './engine.js';
import { TAU, clamp, euler, fract, lerp, mix3, random, rgb, smooth } from './math.js';

const C = {
  blue: rgb('#3f55f5'), soft: rgb('#aab6ff'), amber: rgb('#ffae1f'), coral: rgb('#ff6a4d'), white: rgb('#f4f5fa'),
  paper: rgb('#e9ebf3'), grey: rgb('#b9bdc6'), dark: rgb('#8d929e'), ink: rgb('#1c2447'), green: rgb('#36c47e'),
  night: rgb('#0f1533'), kraft: rgb('#d9dce6'),
};
const ID = euler(0);
const AWAKE = { rest: 0, lie: 0, under: 0 };
const RING = { r: 2.92, dot: 2.04 }; // of the logo, at size 1
const LINE = { z: 15, y: 2.1, from: -20, to: 20, turn: 0.7 };
export const GATES = [-14, -7, 0, 7, 14];
const PROJECT = { r: 11.6 };
const TABLES = [168, 138, 108, 76, 46, 16].map((d, i) => {
  const a = (d * Math.PI) / 180, r = i % 2 ? 8.9 : 7.6;
  return [Math.cos(a) * r, Math.sin(a) * r];
});
const APP = { x: 7.3, z: -4.6, yaw: -0.42 };

// The other projects: device, place on it, radius, product; `rise`: how high the ways there go, and to
// the project of the near scenes: clear of the laptop's lid at every angle. Two layouts, the narrow one for upright screens.
const wide = {
  tower: [-57, -14], server: [58, -10],
  discs: [[-24, 0, 3, 7.4, 1], [24, 0, 4, 7.4, 2], [-57, 43, -10, 10, 3], [47.5, 18, -9, 8.4, 4], [68.5, 18, -11, 8.4, 5]],
  fleet: [-4, -3, 45, 2.3], rise: [13, 13, 13, 29, 29, 13],
};
const narrow = {
  tower: [-33, -64], server: [35, -60],
  discs: [[-24, 0, 3, 7.4, 1], [24, 0, 4, 7.4, 2], [-33, 43, -60, 10, 3], [25, 18, -59, 8.2, 4], [45, 18, -61, 8.2, 5]],
  fleet: [0, -3, 44, 2.5], rise: [13, 13, 20, 41, 41, 13],
};

export class World {
  constructor(engine, count) {
    this.e = engine;
    this.ground = engine.batch(plane(), KIND.plain, 1, { shadow: false });
    this.boxes = engine.batch(box(), KIND.box, 760);
    this.outer = engine.batch(arc(2.5, 0.84, 0.72, TAU / 8, (TAU * 7) / 8), KIND.plain, 12);
    this.inner = engine.batch(arc(1.3, 0.64, 0.72, TAU / 8, (TAU * 7) / 8, 48), KIND.plain, 26);
    this.discs = engine.batch(disc(), KIND.plain, 40);
    this.balls = engine.batch(sphere(), KIND.plain, 40);
    this.birds = engine.batch(bird(), KIND.bird, count);
    this.lights = Array.from({ length: LIGHTS }, () => ({ x: 0, y: 0, z: 0, r: 0, c: [0, 0, 0] }));
    this.spark = [0, 3, 0];
    this.answer = null; // { value, time }
    this.card = null;
    this.setTall(false);
    this.makeFlock(count);
  }

  setTall(tall) {
    this.map = tall ? narrow : wide;
    this.tall = tall;
  }

  makeFlock(count) {
    const rnd = random(7);
    this.n = count;
    this.flock = Array.from({ length: count }, (_, i) => {
      const c = rnd();
      return {
        i, a: rnd(), b: rnd(), c: rnd(), d: rnd(),
        col: i < 6 ? [C.blue, C.coral, C.blue, C.amber, C.soft, C.blue][i] : c < 0.62 ? C.blue : c < 0.78 ? C.soft : c < 0.9 ? C.coral : C.amber,
        x: 0, y: -60, z: 0, vx: 0, vy: 0, vz: 1, yaw: 0, roll: 0, pitch: 0, beat: rnd() * TAU, fold: 1, size: 0.6, started: false,
      };
    });
  }

  // ─── Shapes ────────────────────────────────────────────────────────────────────────────────

  ring(x, y, z, q, s, { glow = 0, outer = C.blue, inner = C.soft } = {}) {
    this.outer.add(x, y, z, q, s, s, s, 0, outer, 0, glow);
    this.inner.add(x, y, z, q, s, s, s, 0, inner, 0, glow * 0.8);
  }

  box(x, y, z, q, sx, sy, sz, col, glow = 0, bevel = 0.05) {
    if (sx > 0.002 && sy > 0.002 && sz > 0.002) this.boxes.add(x, y, z, q, sx, sy, sz, bevel, col, 0, glow);
  }

  // ─── The frame ─────────────────────────────────────────────────────────────────────────────

  /** Everything that is seen at `p`; `dt` moves the birds on. */
  update(p, time, dt, view) {
    this.p = p;
    this.time = time;
    // Scrolling drives the belt and the birds on (and back), on top of the time.
    const flow = time + p * 8;
    this.view = view;
    this.lamp = 1 - view.day;
    this.nLights = 0;
    this.evening(p);
    const open = view.open;
    this.ground.add(0, -3, 0, ID, 900, 1, 900, 0, C.white, 0, -2);
    // The laptop's deck is the ground of the near scenes.
    const deck = (1 - open) * 400;
    this.box(0, -1.5, 0, ID, 68 + deck, 3, 48 + deck, C.paper, -1, 0.5);
    this.wake = this.answer ? time - this.answer.time : -1;

    this.stepSpark(p, time, dt, view);
    if (p > 0.7 && p < 2.6) this.line(p, flow);
    this.project(p, time);
    if (open > 0.001 || p > 4.6 && p < 7.4) this.fleet(p, flow, open);
    this.fly(p, flow, dt);

    for (let i = 0; i < LIGHTS; i++) {
      const l = this.lights[i], on = i < this.nLights;
      view.lights.set([l.x, l.y, l.z, on ? l.r : 0], i * 4);
      view.lightCols.set(l.c, i * 3);
    }
  }

  /**
   * The laptop is closed for the night. A closed laptop does not work: first its birds land and its lights go out
   * (`rest`), then what stands on it lies down (`lie`), the lid comes down (`shut`), and out of sight under it
   * everything folds flat (`under`). The other computers work on. On the way to the next scene the lid becomes its
   * ground, and the project rises from it, still asleep (`again`).
   */
  evening(p) {
    this.shut = smooth(5.7, 6.32, p);
    this.again = smooth(6.8, 7.02, p);
    this.rest = smooth(5.58, 5.9, p);
    this.lie = smooth(5.72, 6, p);
    this.under = smooth(0.9, 0.975, this.shut);
    // The screen goes dark just before the lid hides it.
    this.screen = 1 - smooth(0.45, 0.85, this.shut);
    const k = 1 - this.again;
    this.near = { rest: this.rest * k, lie: this.lie * k, under: this.under * k }; // the project of the near scenes
  }

  /** How far a project has gone to rest: only those on the laptop do. `k` as in `home`. */
  asleep(k) {
    return k < 0 ? this.near : k < 2 ? this : AWAKE;
  }

  light(x, y, z, r, col, power) {
    if (this.nLights >= LIGHTS || power < 0.01) return;
    const l = this.lights[this.nLights++];
    l.x = x; l.y = y; l.z = z; l.r = r;
    l.c = [col[0] * power, col[1] * power, col[2] * power];
  }

  /** The user's sentence, and later the question for the user. */
  stepSpark(p, time, dt, view) {
    const rise = smooth(2.8, 3.15, p) * 0.5;
    const { rest, lie, under } = this.near;
    const dot = [RING.dot, lerp(RING.r, 0.4, lie) + 0.08 + rise, -RING.r * lie];
    const wait = [lerp(-17, -10.5, smooth(1.2, 1.8, p)), LINE.y + 1.1, LINE.z];
    const free = [Math.sin(time * 0.7) * 2, 9 + Math.sin(time) * 0.8, 13];
    let t = mix3(dot, wait, smooth(0.8, 1.15, p));
    t = mix3(t, free, smooth(1.74, 2.05, p));
    t = mix3(t, dot, smooth(2.72, 3.05, p));
    let rate = 9;
    if (p > 6.9 && p < 8.1 && this.card) {
      // The question flies to the phone, and the answer back into the project.
      const goes = smooth(7.02, 7.24, p), back = this.answer ? smooth(0, 1.1, this.wake) : smooth(7.86, 8.05, p);
      const phone = view.behind(this.card[0], this.card[1], view.dist * 0.6);
      const k = goes * (1 - back);
      t = mix3(dot, phone, k);
      t[1] += Math.sin(k * Math.PI) * 2.5;
      rate = 14;
    }
    const s = this.spark, k = dt > 0 ? 1 - Math.exp(-dt * rate) : 0;
    if (!this.sparkSet || Math.hypot(t[0] - s[0], t[1] - s[1], t[2] - s[2]) > 60) { this.spark = [...t]; this.sparkSet = true; } else for (let i = 0; i < 3; i++) s[i] += (t[i] - s[i]) * k;
    const [x, y, z] = this.spark;
    const dull = smooth(1, 1.25, p) * (1 - smooth(1.7, 1.85, p));
    const quiet = smooth(6.85, 7.1, p) * (1 - smooth(7.85, 8.1, p)), on = 1 - rest;
    const pulse = 1 + Math.sin(time * 3.2) * 0.12 * (1 - dull);
    const size = 0.8 * (1 + 0.25 * (1 - dull) * (pulse - 1) * 4) * (1 - under);
    const col = mix3(C.amber, C.white, 0.2);
    this.balls.add(x, y, z, ID, size, size, size, 0, col, 0, ((1 - dull) * 0.7 + this.lamp * 1.4) * on);
    this.e.addGlow(x, y, z, (2.6 + this.lamp * 1.6 + quiet) * pulse, C.amber, (1 - dull * 0.8) * (0.55 + 0.25 * this.lamp) * on, this.lamp > 0.5 ? 0 : 0.75);
    this.light(x, y, z, 9 + this.lamp * 6, C.amber, (1 - dull) * (0.5 + this.lamp * 2.2) * on);
  }

  /** Words come first: what flies and would cross them is not there. 0 to 1. */
  free(x, y, z) {
    const { view } = this;
    if (!(view.words > 0)) return 1;
    const [sx, sy] = view.project(x, y, z), [left, top] = view.box;
    return 1 - view.words * (1 - (view.tall ? smooth(top - 26, top + 50, sy) : smooth(left - 70, left + 50, sx)));
  }

  /** The factory: five gates over a belt. Its slats are the birds, lying flat. */
  line(p, time) {
    const up = (i) => smooth(0.82 + i * 0.035, 1.02 + i * 0.035, p);
    const gone = (seed) => smooth(1.76 + seed * 0.16, 2.12 + seed * 0.2, p);
    const part = (x, y, z, sx, sy, sz, col, seed, grow) => {
      const g = gone(seed), s = (1 - g) * grow;
      if (s <= 0.01) return;
      const q = euler((seed - 0.5) * g * 5, g * (seed * 7 - 3), g * 2 * seed);
      const px = x + (seed - 0.5) * g * 16, py = y * grow + g * (5 + seed * 8), pz = z + g * (seed * 9 - 4), f = g > 0 ? this.free(px, py, pz) : 1;
      this.box(px, py, pz, q, sx * (1 - g) * f, sy * s * f, sz * (1 - g) * f, col, 0, 0.06);
    };
    const seed = (n) => fract(Math.sin(n * 91.7) * 4381.3);
    for (let i = 0; i < 9; i++) {
      const x = lerp(LINE.from + 1, LINE.to - 1, i / 8), g = up(Math.abs(i - 4) * 0.6);
      for (const s of [-1, 1]) part(x, 0.75, LINE.z + s * 1.05, 0.28, 1.5, 0.28, C.dark, seed(i * 2 + s), g);
    }
    for (let i = 0; i < 8; i++) for (const s of [-1, 1]) {
      const x = lerp(LINE.from + 2.4, LINE.to - 2.4, i / 7);
      part(x, 1.5, LINE.z + s * 1.62, 5, 0.34, 0.16, C.grey, seed(40 + i * 2 + s), up(2));
    }
    GATES.forEach((x, i) => {
      const g = up(i);
      for (const s of [-1, 1]) part(x, 2.9, LINE.z + s * 2.35, 1.5, 5.8, 0.5, C.grey, seed(60 + i * 2 + s), g);
      part(x, 6.05, LINE.z, 1.9, 0.9, 5.6, C.dark, seed(80 + i), g);
      // The press: up and down, always the same.
      const beat = Math.max(0, Math.sin(time * 1.6 - i * 1.2)) ** 4;
      part(x, 4.7 - beat * 0.95, LINE.z, 1.15, 1, 2.1, C.paper, seed(90 + i), g);
      part(x, 5.4 - beat * 0.4, LINE.z, 0.35, 1.2, 0.35, C.dark, seed(100 + i), g);
    });
    // The same block, over and over.
    const run = up(4);
    for (let i = 0; i < 9; i++) {
      const u = fract(i / 9 + time * 0.028), x = lerp(LINE.from + 1, LINE.to - 1, u);
      part(x, (LINE.y + 0.55) / Math.max(run, 0.01), LINE.z, 0.95, 0.95, 0.95, C.white, seed(120 + i), run * smooth(0, 0.03, u) * (1 - smooth(0.97, 1, u)));
    }
  }

  /** The first project: its coordinator, tables and what is being made. */
  project(p, time) {
    const wide = smooth(2.78, 3.18, p) * (1 - smooth(7.88, 8.1, p)), rise = smooth(2.72, 3.12, p) * (1 - smooth(7.88, 8.1, p)), y = rise * 0.5, lamp = this.lamp;
    const { rest, lie, under } = this.near, up = 1 - under;
    // While the line stands there is no coordinator.
    const ring = 1 - smooth(0.72, 0.95, p) * (1 - smooth(2.6, 2.95, p));
    if (ring > 0.01 && up > 0.01) this.standing(0, y, 0, ring * up, (1 - ring) * 2.4, lie, { glow: lamp * 0.35 * (1 - rest) });
    if (rise <= 0 || up < 0.01) return;
    this.discs.add(0, -0.4 + rise * 0.4, 0, ID, PROJECT.r * lerp(0.1, 1, wide) * up, 0.5 * up, PROJECT.r * lerp(0.1, 1, wide) * up, 0, C.white);

    const out = (i) => smooth(2.95 + i * 0.03, 3.2 + i * 0.03, p) * (rise < 1 && p > 4 ? rise : 1) * up;
    TABLES.forEach(([x, z], i) => {
      const g = out(i);
      if (g <= 0) return;
      // Its own branch: a strip that leaves the ring and ends in a table.
      const len = Math.hypot(x, z), a = Math.atan2(x, z);
      this.box(x * 0.5 * g, y + 0.05, z * 0.5 * g, euler(a), 0.34, 0.08, (len - 1.2) * g, this.flock[i].col, 0, 0.02);
      this.discs.add(x, y, z, ID, 1.35 * g, 0.75 * g, 1.35 * g, 0, C.paper);
    });

    if (p < 7.98) this.app(p, y);
    if (lamp > 0) this.light(0, 5, 2.5, 17, mix3(C.soft, C.white, 0.5), lamp * (1 - rest) * (1.1 - 0.75 * smooth(6.85, 7.1, p) * (1 - smooth(7.8, 8, p)) * (this.answer ? 1 - smooth(0.4, 1.6, this.wake) : 1)));
  }

  /** A ring on its lowest point; `lie`: how far it has lain down on its back. */
  standing(x, y, z, s, yaw, lie, look) {
    const a = (lie * Math.PI) / 2, h = RING.r * Math.cos(a) + 0.4 * Math.sin(a), b = -RING.r * Math.sin(a);
    this.ring(x + Math.sin(yaw) * b * s, y + h * s, z + Math.cos(yaw) * b * s, euler(yaw, -a), s, look);
  }

  /** The photo app from the sentence with its paid plans, put together piece by piece. */
  app(p, y) {
    const q = euler(APP.yaw, (-this.near.lie * Math.PI) / 2), s = Math.sin(APP.yaw), c = Math.cos(APP.yaw);
    const grow = smooth(2.98, 3.72, p) * 29 * (1 - smooth(7.86, 7.98, p)) + smooth(3, 3.2, p);
    // It lies down on its back when the laptop is closed.
    const { rest, lie, under } = this.near, up = 1 - under, a = (lie * Math.PI) / 2, sa = Math.sin(a), ca = Math.cos(a);
    if (up < 0.01) return;
    const place = (u, v, w) => [APP.x + (u * c + w * s) * up, y + v * up, APP.z + (w * c - u * s) * up];
    const at = (u, v, w) => place(u, v * ca + (w + 0.2) * sa, w * ca - v * sa);
    let i = 0;
    const piece = (u, v, w, sx, sy, sz, col, { glow = 0, ball = 0 } = {}) => {
      const k = clamp(grow - i++);
      if (k <= 0) return;
      const e = 1 - (1 - k) ** 3, pop = e * (1 + Math.sin(e * Math.PI) * 0.12) * up;
      const [x, yy, z] = at(u, v + (1 - e) * 2.2, w + (1 - e) * 1.6);
      if (ball) this.balls.add(x, yy, z, q, sx * pop, sy * pop, sz * pop, 0, col, 0, glow);
      else this.box(x, yy, z, q, sx * pop, sy * pop, sz * pop, col, glow, 0.07);
    };
    const lit = this.lamp * 0.35 * (1 - rest);
    piece(0, 3.9, 0, 7, 7.2, 0.4, C.white, { glow: lit * 0.4 });
    piece(0, 7.15, 0.28, 7, 0.72, 0.2, C.ink);
    for (const [k, col] of [C.coral, C.amber, C.green].entries()) piece(-3.05 + k * 0.42, 7.16, 0.42, 0.26, 0.26, 0.14, col, { ball: 1 });
    // Three photos: sky, sun, land.
    for (const [k, [sky, sun, land]] of [[C.soft, C.white, C.blue], [C.coral, C.amber, C.ink], [C.soft, C.amber, C.green]].entries()) {
      const u = (k - 1) * 2.2;
      piece(u, 5.72, 0.3, 2, 1.7, 0.24, sky, { glow: lit * 0.7 });
      piece(u + 0.45 - k * 0.4, 5.95, 0.44, 0.62, 0.62, 0.2, sun, { ball: 1, glow: lit });
      piece(u, 5.11, 0.46, 2, 0.48, 0.16, land, { glow: lit * 0.7 });
    }
    // Under them the plans: price, what is in it, a button. The one in the middle is the one to take.
    for (let k = 0; k < 3; k++) {
      const u = (k - 1) * 2.2, best = k === 1, w = best ? 0.62 : 0.34, v = 2.5;
      piece(u, v, w, 2, best ? 4 : 3.4, 0.3, best ? C.blue : C.kraft, { glow: lit * (best ? 1.2 : 0.4) });
      piece(u - 0.25, v + 1.1, w + 0.2, 1.05, 0.56, 0.16, best ? C.white : C.ink, { glow: best ? lit : 0 });
      for (let r = 0; r < 2; r++) piece(u - r * 0.15, v + 0.3 - r * 0.45, w + 0.18, 1.5 - r * 0.3, 0.17, 0.1, best ? C.soft : C.dark);
      piece(u, v - 1.1, w + 0.22, 1.5, 0.52, 0.24, best ? C.amber : C.white, { glow: lit * (best ? 1.4 : 0.6) });
    }
    // The visitor's answer hangs next to it: a present for the free trial, a coin for "paid from the start".
    if (this.answer && p > 7) {
      const k = smooth(1.0, 1.7, this.wake), swing = Math.sin(this.wake * 3) * Math.exp(-this.wake * 0.7) * 0.4;
      // Beside an upright screen's app; on a wide one further left, clear of the phone.
      const [gu, gv] = this.tall ? [-4.9, 5.4] : [-7.7, 7.3];
      const [x, yy, z] = at(gu, gv, 0.7);
      const qq = euler(APP.yaw, 0, swing);
      const yes = this.answer.value === 'yes';
      this.box(x, yy, z, qq, 2.5 * k, 2.5 * k, 0.24, yes ? C.amber : C.ink, yes ? 0.3 + lit : lit, 0.08);
      const [bx, by, bz] = at(gu, gv, 0.95);
      if (yes) {
        this.box(bx, by, bz, qq, 0.46 * k, 2.54 * k, 0.3, C.coral, 0.2 + lit, 0.04);
        this.box(bx, by, bz, qq, 2.54 * k, 0.46 * k, 0.3, C.coral, 0.2 + lit, 0.04);
        for (const side of [-1, 1]) {
          const [lx, ly, lz] = at(gu + side * 0.48, gv + 1.48, 0.8);
          this.box(lx, ly, lz, euler(APP.yaw, 0, swing + side * 0.45), 0.95 * k, 0.55 * k, 0.4, C.coral, 0.2 + lit, 0.2);
        }
      } else {
        this.balls.add(bx, by, bz, qq, 1.7 * k, 1.7 * k, 0.36 * k, 0, C.amber, 0, 0.4 + lit);
        const [mx, my, mz] = at(gu, gv, 1.12);
        this.box(mx, my, mz, qq, 0.24 * k, 0.9 * k, 0.2, C.ink, 0, 0.05);
      }
      this.e.addGlow(bx, by, bz, 2.8 * k, C.amber, 0.4 * this.lamp, 0);
    }
  }

  /** All projects on all machines, and the ring that leads them. */
  fleet(p, time, open) {
    const m = this.map, lamp = this.lamp;
    const g = smooth(4.72, 5.12, p) * (1 - smooth(6.95, 7.2, p));
    if (g <= 0) return;
    // Laptop: keys and the lid with its screen. Closed, it leaves by sinking into the deck.
    const key = smooth(4.8, 5.15, p), keys = key * (1 - this.under), sunk = smooth(6.72, 6.92, p);
    if (keys > 0) for (let r = 0; r < 4; r++) for (let k = 0; k < 13; k++) {
      this.box(-27.5 + k * 4.55 + (r % 2) * 0.5, 0.25 * keys, -20.4 + r * 2.7, ID, 3.9, 0.6 * keys, 2.1, C.kraft, 0, 0.12);
    }
    if (sunk < 1) {
      // The hinge comes up a little, so that the lid lies on the deck and not in it, and reaches its front edge.
      const { shut } = this, tilt = lerp(lerp(0.05, 1.28, key), Math.PI, shut), ly = Math.sin(tilt), lz = -Math.cos(tilt);
      const hinge = 1.5 * shut - 2.4 * sunk, long = lerp(43, 47, shut);
      const lid = (u, v, w, sx, sy, sz, col, glow) => this.box(u, hinge + ly * v + Math.cos(tilt) * w, -24 + lz * v + Math.sin(tilt) * w, euler(0, tilt - Math.PI / 2), sx, sy, sz, col, glow, 0.25);
      lid(0, (long / 2) * g, 0, 68 * g, long * g, 1.4, C.paper, 0);
      if (shut > 0.5) this.discs.add(0, hinge + ly * 23 - Math.cos(tilt) * 0.72, -24 + lz * 23 - Math.sin(tilt) * 0.72, euler(0, tilt - Math.PI), 3.6, 0.15, 3.6, 0, C.white); // the maker's mark
      lid(0, 21.5 * g, 0.8, 63 * g, 38 * g, 0.3, C.night, lamp * 0.8 * this.screen);
      if (key > 0.9 && this.screen > 0) for (let i = 0; i < 6; i++) {
        const on = this.screen;
        lid(-24, 35 - i * 4.6, 1.1, 2, 2, 0.2, mix3(C.night, i === 2 ? C.amber : C.green, on), (0.3 + lamp * 1.2) * on);
        lid(-4 - (i % 3) * 3, 35 - i * 4.6, 1.1, 30 - (i % 3) * 6, 1.4, 0.2, mix3(C.night, C.dark, on), lamp * 0.5 * on);
      }
    }
    // A desktop computer and a small server.
    const [tx, tz] = m.tower, [sx, sz] = m.server;
    this.box(tx, -3 + 23 * g, tz, ID, 24, 46 * g, 40, C.paper, 0, 0.7);
    this.box(tx, -3 + 23 * g, tz + 20.1, ID, 20, 41 * g, 0.5, C.kraft, 0, 0.2);
    for (let i = 0; i < 7; i++) this.box(tx, 3 + i * 2.4 * g, tz + 20.5, ID, 13, 0.7 * g, 0.4, C.dark, 0, 0.1);
    this.box(tx + 6.6, 36 * g, tz + 20.6, ID, 1.6, 1.6 * g, 0.5, C.green, 0.4 + lamp * 1.6, 0.2);
    for (let r = 0; r < 3; r++) {
      const y = -3 + (3.4 + r * 7) * g;
      this.box(sx, y, sz, ID, 43, 6.4 * g, 36, r % 2 ? C.kraft : C.paper, 0, 0.5);
      for (let i = 0; i < 6; i++) this.box(sx - 16 + i * 4.4, y, sz + 18.1, ID, 3.3, 4 * g, 0.4, C.dark, 0, 0.12);
      for (let i = 0; i < 3; i++) this.box(sx + 13 + i * 2, y, sz + 18.2, ID, 0.9, 0.9 * g, 0.4, (time * 2 + i * 1.7 + r) % 5 < 4 ? C.green : C.dark, 0.3 + lamp * 1.5, 0.1);
    }
    // The projects on them.
    m.discs.forEach(([x, y, z, r, kind], i) => {
      const { rest, lie, under } = this.asleep(i), k = smooth(4.82 + i * 0.05, 5.1 + i * 0.05, p) * g * (1 - under);
      if (k <= 0) return;
      const on = lamp * (1 - rest), a = (lie * Math.PI) / 2, h = lerp(RING.r, 0.4, lie) * 1.3;
      this.discs.add(x, y, z, ID, r * k, 0.6 * k, r * k, 0, C.white);
      this.standing(x - r * 0.2, y + 0.6, z, 1.3 * k, 0.1, lie, { glow: on * 0.7 });
      this.balls.add(x - r * 0.2 + RING.dot * 1.3 * k, y + 0.6 + h, z - RING.r * 1.3 * Math.sin(a) * k, ID, k, k, k, 0, C.white, 0, on);
      this.product(kind, x, y + 0.6, z, r, k * (1 - lie * 0.85), on, time);
      this.e.addGlow(x, y + 3, z, r * 1.5, mix3(C.amber, C.white, 0.4), on * 0.3, 0);
      if (i > 1) this.light(x, y + 6, z + 3, r * 2.6, mix3(C.amber, C.white, 0.5), on * 1.5);
    });
    // The one you talk to, in front.
    const [fx, fy, fz, fs] = m.fleet;
    const k = smooth(4.95, 5.25, p) * g;
    this.discs.add(fx, fy, fz, ID, 9.5 * k, 0.8 * k, 9.5 * k, 0, C.white);
    this.ring(fx, fy + 0.8 + RING.r * fs * k, fz, euler(0.05), fs * k, { glow: lamp * 0.5 });
    // Work goes out along these ways, results come back.
    [...m.discs, [0, 0, 0]].forEach(([x, y, z], i) => {
      const way = 1 - (i === 5 ? this : this.asleep(i)).rest;
      if (way <= 0) return;
      const len = Math.hypot(x - fx, z - fz), n = Math.round(clamp(len / 5, 9, 18)), up = m.rise[i];
      for (let j = 0; j < n; j++) {
        const u = fract((j + time * 0.35) / n), a = this.arch(fx, fy + RING.r * fs * 2, fz, x, y + 7, z, u, up), b = this.arch(fx, fy + RING.r * fs * 2, fz, x, y + 7, z, u + 0.01, up);
        const e = Math.sin(u * Math.PI) ** 0.5 * k * way;
        this.box(a[0], a[1], a[2], euler(Math.atan2(b[0] - a[0], b[2] - a[2]), -Math.atan2(b[1] - a[1], Math.hypot(b[0] - a[0], b[2] - a[2]))), 0.5 * e, 0.5 * e, 1.7 * e, i === 5 ? C.amber : C.white, 0.15 + lamp * 0.7, 0.1);
      }
    });
    const dx = fx + RING.dot * fs * k, dy = fy + 0.8 + RING.r * fs * k;
    this.balls.add(dx, dy, fz, ID, 1.8 * k, 1.8 * k, 1.8 * k, 0, mix3(C.amber, C.white, 0.2), 0, 0.6 + lamp * 1.2);
    this.e.addGlow(dx, dy, fz, 7 * k, C.amber, 0.5, lamp > 0.5 ? 0 : 0.7);
    this.light(fx, fy + 9, fz + 5, 30, mix3(C.soft, C.white, 0.4), lamp * 1.3 * k);
  }

  arch(ax, ay, az, bx, by, bz, u, up) {
    return [lerp(ax, bx, u), lerp(ay, by, u) + Math.sin(u * Math.PI) * up, lerp(az, bz, u)];
  }

  /** Something different in every project, always made of a few pieces. */
  product(kind, x, y, z, r, k, on, time) {
    const u = x + r * 0.5, w = z - r * 0.35, q = euler(-0.3), g = on * 0.35;
    if (kind === 1) for (let i = 0; i < 9; i++) this.box(u - 1.4 + (i % 3) * 1.4, y + 1 + Math.floor(i / 3) * 1.4 * k, w, q, 1.2, 1.2 * k, 0.5, i === 4 ? C.coral : i % 2 ? C.white : C.soft, g);
    else if (kind === 2) [2.2, 3.6, 2.8, 4.8].forEach((h, i) => this.box(u - 1.8 + i * 1.2, y + (h * k) / 2, w, q, 0.95, h * k, 0.95, [C.soft, C.blue, C.white, C.amber][i], g));
    else if (kind === 3) {
      this.box(u, y + 3 * k, w, q, 4.2, 6 * k, 0.5, C.white, g);
      this.inner.add(u, y + 3.9 * k, w + 0.6, q, 0.95 * k, 0.95 * k, 0.95 * k, 0, C.coral, 0, g);
      this.box(u, y + 1.2 * k, w + 0.4, q, 2.8, 0.5 * k, 0.3, C.blue, g);
    } else if (kind === 4) for (let i = 0; i < 4; i++) this.box(u + (i % 2) * 0.3, y + 0.5 + i * 1.05 * k, w, euler(-0.3 + i * 0.12), 4 - i * 0.5, 0.8 * k, 3 - i * 0.4, [C.blue, C.white, C.coral, C.white][i], g);
    else {
      this.box(u, y + 2 * k, w, q, 3.4, 4 * k, 2.6, C.white, g);
      this.box(u, y + 4.5 * k, w, euler(-0.3, 0, Math.PI / 4), 2.5, 2.5 * k, 2.4, C.blue, g);
    }
  }

  // ─── The birds ─────────────────────────────────────────────────────────────────────────────

  /** Place of bird `b` in a formation, written into `o`. */
  place(name, b, time, p, o) {
    o.fold = 1; o.flat = 0; o.size = 0.62; o.grey = 0; o.rate = 4.5; o.lift = 1;
    const { i } = b;
    switch (name) {
      case 'hero': {
        // Around the ring and through it.
        const u = time * (0.2 + b.c * 0.1) + b.a * TAU, r = 4.2 + b.b * (this.tall ? 2.6 : 3.6), tilt = (b.d - 0.5) * 1.5;
        const x = Math.cos(u) * r + (this.tall ? 0 : 1), z = Math.sin(u) * r * 0.95;
        o.x = x;
        o.y = 3.9 + Math.sin(u * 2 + b.c * 6) * 0.7 + x * Math.sin(tilt) * 0.85 + (b.c - 0.5) * 3.6;
        o.z = z;
        if (o.y < 0.8) o.y = 0.8 + (0.8 - o.y) * 0.4;
        o.size = 0.46 + b.c * b.c * 0.42;
        break;
      }
      case 'line': {
        const straight = LINE.to - LINE.from, turn = Math.PI * LINE.turn, loop = 2 * (straight + turn), slats = 116;
        o.grey = 1; o.fold = 0; o.flat = 1; o.rate = 12;
        if (i < slats) {
          let s = fract(i / slats + time * 0.012) * loop;
          o.z = LINE.z; o.size = 1.4;
          if (s < straight) { o.x = LINE.from + s; o.y = LINE.y; o.pitch = 0; }
          else if ((s -= straight) < turn) { const a = s / LINE.turn; o.x = LINE.to + Math.sin(a) * LINE.turn; o.y = LINE.y - LINE.turn + Math.cos(a) * LINE.turn; o.pitch = a; }
          else if ((s -= turn) < straight) { o.x = LINE.to - s; o.y = LINE.y - 2 * LINE.turn; o.pitch = Math.PI; }
          else { const a = (s - straight) / LINE.turn; o.x = LINE.from - Math.sin(a) * LINE.turn; o.y = LINE.y - LINE.turn - Math.cos(a) * LINE.turn; o.pitch = Math.PI + a; }
          o.yaw = Math.PI / 2; o.roll = 0;
        } else {
          // The rest clads the gates.
          const j = i - slats, gate = GATES[j % 5], side = (j % 10) < 5 ? 1 : -1, row = Math.floor(j / 10) % 7, face = Math.floor(j / 70) % 2 ? -1 : 1;
          o.x = gate + face * 0.8; o.y = 0.75 + row * 0.8; o.z = LINE.z + side * 2.35;
          o.yaw = 0; o.pitch = 0; o.roll = Math.PI / 2; o.yaw = 0; o.size = 0.62;
          o.rate = 10;
        }
        break;
      }
      case 'burst': {
        // A murmuration: one body, always turning.
        const u = time * 0.42 + b.a * TAU, r = 1.8 + 7.4 * Math.sqrt(b.b), w = Math.sin(time * 0.31 + b.a * 3);
        o.x = Math.cos(u + r * 0.12) * r * 1.35 + w * 3;
        o.z = 11 + Math.sin(u + r * 0.12) * r * 0.8;
        o.y = 9.6 + (b.c - 0.5) * 5 + Math.sin(u * 1 + time * 0.3) * r * 0.42 + Math.cos(time * 0.4 + b.b * 4) * 1.3;
        o.size = 0.62 + b.d * b.d * 0.7; o.rate = 2.6;
        break;
      }
      case 'team':
      case 'fleet':
        if (i < 6) this.worker(b, time, p, o);
        else if (i < 30 && name === 'fleet') this.messenger(b, time, o);
        else {
          const at = this.home(b), u = time * (0.35 + b.c * 0.25) + b.a * TAU, r = at[3] * (0.55 + b.b * 0.6);
          o.x = at[0] + Math.cos(u) * r; o.z = at[2] + Math.sin(u) * r;
          o.y = at[1] + 4 + b.c * 5 + Math.sin(u * 2 + b.d * 6) * 0.8;
          // Other projects are out of sight as long as the picture shows only this one.
          o.size = at[4] < 0 ? (b.b < 0.18 ? 0.5 : 0) : this.view.open * (1.15 + b.d * 0.4);
        }
        if (this.rest > 0) {
          // Those on the laptop land, one after the other, and stay.
          const at = this.bed(b), late = b.c * 0.4, unseen = o.size === 0 && i >= 30;
          if (at[4] < 2) this.perch(b, at, o, smooth(late, late + 0.6, this.rest));
          o.size *= unseen ? 0 : 1 - this.asleep(at[4]).under;
        }
        break;
      case 'sleep': {
        const at = this.bed(b);
        this.perch(b, at, o, 1);
        o.size *= 1 - this.asleep(at[4]).under;
        if (this.wake >= 0) {
          // The answer is there: they start again, one after the other.
          const k = smooth(0.7 + b.a * 1.3, 1.5 + b.a * 1.3, this.wake), t = this.tmp;
          if (k > 0) {
            if (i < 6) this.worker(b, time, 5, t);
            else { const u = time * (0.4 + b.c * 0.2) + b.a * TAU, r = 5 + b.b * 8; t.x = Math.cos(u) * r; t.z = Math.sin(u) * r; t.y = 5 + b.c * 5; }
            o.x = lerp(o.x, t.x, k); o.y = lerp(o.y, t.y, k); o.z = lerp(o.z, t.z, k); o.fold = lerp(o.fold, 1, k); o.flat = lerp(o.flat, 0, k);
          }
        }
        break;
      }
      case 'final': {
        const u = time * (0.16 + b.c * 0.08) + b.a * TAU, r = 6.4 + b.b * 7;
        o.x = Math.cos(u) * r; o.z = Math.sin(u) * r - 2;
        o.y = 4.6 + Math.sin(u + b.d) * 2 + (b.c - 0.4) * 5;
        o.size = 0.42 + b.d * 0.24;
        break;
      }
    }
    if (o.x !== o.x) o.x = o.y = o.z = 0;
  }

  /** Where a bird that is not one of the six workers lives: project by project. */
  home(b) {
    const d = this.map.discs, k = b.i % (d.length + 1);
    return k === d.length ? (this.own ??= [0, 0.5, 0, 9, -1]) : [d[k][0], d[k][1], d[k][2], d[k][3], k];
  }

  /** Where it sleeps: the six at their tables, the others at home. */
  bed(b) {
    return b.i < 6 ? [TABLES[b.i][0], 1.25, TABLES[b.i][1], 0, -1] : this.home(b);
  }

  perch(b, at, o, k) {
    const a = b.a * TAU, r = at[3] * (0.35 + b.b * 0.55);
    o.x = lerp(o.x ?? 0, at[0] + Math.cos(a) * r, k); o.z = lerp(o.z ?? 0, at[2] + Math.sin(a) * r, k); o.y = lerp(o.y ?? 0, at[1] + 0.75, k);
    o.fold = lerp(1, 0.12, k); o.flat = k; o.yaw = a * 3; o.pitch = 0; o.roll = 0; o.lift = 1 - k; o.size = at[4] >= 0 ? lerp(o.size, this.view.open, k) : lerp(o.size, 0.8, k); o.rate = 3;
  }

  /** One of the six: from the coordinator to its own table, to the finished thing, and back. */
  worker(b, time, p, o) {
    const u = fract(time / 11 + b.i / 6), [x, z] = TABLES[b.i];
    const ring = [1.6, 4, 0.8], table = [x, 2.5, z], app = [APP.x - 0.6, 5, APP.z + 2.2];
    let t, k;
    const go = (a, c, s) => { k = s * s * (3 - 2 * s); t = mix3(a, c, k); t[1] += Math.sin(k * Math.PI) * 1.8; };
    if (u < 0.13) go(ring, table, u / 0.13);
    else if (u < 0.6) t = table;
    else if (u < 0.74) go(table, app, (u - 0.6) / 0.14);
    else if (u < 0.8) t = app;
    else go(app, ring, (u - 0.8) / 0.2);
    const still = t === table || t === app, w = time * 2.2 + b.a * 9;
    o.x = t[0] + (still ? Math.cos(w) * 0.8 : 0);
    o.y = t[1] + Math.sin(time * 3 + b.b * 8) * 0.15;
    o.z = t[2] + (still ? Math.sin(w) * 0.8 : 0);
    o.size = 1.3 * smooth(0, 0.05, u) * (1 - smooth(0.94, 0.99, u)); o.rate = 7; o.lift = 0;
    o.u = u;
    if (o === this.tmp) return;
    // What it works on: grows on the table, is carried over, becomes part of the whole.
    const work = 1 - this.rest;
    if (p > 3.1 && work > 0) {
      const y = 0.5 + 0.75;
      if (u > 0.13 && u < 0.6) {
        const g = smooth(0.13, 0.55, u);
        for (let j = 0; j < 4; j++) {
          const e = clamp(g * 4 - j) * work;
          this.box(x + (j % 2) * 0.62 - 0.31, y + 0.3 * e, z + (j >> 1) * 0.62 - 0.31, ID, 0.56 * e, 0.6 * e * (1 + (j % 3) * 0.3), 0.56 * e, j === 1 ? C.white : b.col, this.lamp * 0.3, 0.05);
        }
      } else if (u >= 0.6 && u < 0.78) this.box(b.x, b.y - 0.75, b.z, euler(b.yaw), 0.95 * work, 0.7 * work, 0.95 * work, b.col, this.lamp * 0.3 * work, 0.06);
      else if (u < 0.13) this.balls.add(b.x, b.y - 0.45, b.z, ID, 0.34 * work, 0.34 * work, 0.34 * work, 0, C.amber, 0, 0.8 * work);
    }
  }

  /** Between the ring you talk to and the projects: work goes out, results and questions come back. */
  messenger(b, time, o) {
    const m = this.map, j = b.i - 6, d = j % 6;
    const [x, y, z] = d === 5 ? [0, 3, 0] : m.discs[d], [fx, fy, fz, fs] = m.fleet;
    const u = fract(time * 0.055 + b.a + j / 24), out = u < 0.5, s = out ? u * 2 : 2 - u * 2, k = s * s * (3 - 2 * s);
    const side = (out ? 1 : -1) * 3.5;
    o.x = lerp(fx + RING.dot * fs, x, k) + side * Math.sin(k * Math.PI);
    o.y = lerp(fy + RING.r * fs, y + 6, k) + Math.sin(k * Math.PI) * (m.rise[d] + 4);
    o.z = lerp(fz, z, k);
    o.size = 3.2; o.rate = 6;
  }

  fly(p, time, dt) {
    const steps = [[0.8, 1.12, 'hero', 'line'], [1.76, 2.1, 'line', 'burst'], [2.76, 3.24, 'burst', 'team'], [4.76, 5.1, 'team', 'fleet'], [6.8, 7.06, 'fleet', 'sleep'], [7.84, 8.2, 'sleep', 'final']];
    let from = 'final', to = 'final', k = 0;
    for (const [a, b, f, t] of steps) {
      if (p < b) { from = f; to = p > a ? t : f; k = clamp((p - a) / (b - a)); break; }
    }
    const A = (this.o1 ??= {}), B = (this.o2 ??= {});
    this.tmp ??= {};
    for (const b of this.flock) {
      A.x = A.y = A.z = B.x = B.y = B.z = 0; A.yaw = A.pitch = A.roll = B.yaw = B.pitch = B.roll = 0;
      const wait = to === 'line' ? (b.i % 116) / 116 : b.a, q = k > 0 ? smooth(wait * 0.55, wait * 0.55 + 0.45, k) : 0;
      if (q < 1) this.place(from, b, time, p, A);
      if (q > 0) this.place(to, b, time, p, B);
      const o = q >= 1 ? B : A;
      if (q > 0 && q < 1) {
        const arcUp = Math.sin(q * Math.PI) * 2.6 * Math.max(A.lift, B.lift);
        o.x = lerp(A.x, B.x, q); o.y = lerp(A.y, B.y, q) + arcUp; o.z = lerp(A.z, B.z, q);
        o.size = lerp(A.size, B.size, q); o.grey = lerp(A.grey, B.grey, q); o.rate = lerp(A.rate, B.rate, q);
        o.fold = lerp(A.fold, B.fold, q); o.flat = lerp(A.flat, B.flat, q);
        if (B.flat > A.flat) { o.yaw = B.yaw; o.pitch = B.pitch; o.roll = B.roll; }
      }
      this.move(b, o, dt);
    }
  }

  move(b, o, dt) {
    if (!b.started) { b.x = o.x; b.y = o.y; b.z = o.z; b.started = true; b.fold = o.fold; b.flat = o.flat; b.size = o.size; b.grey = o.grey; }
    if (dt > 0) {
      const k = 1 - Math.exp(-dt * o.rate), px = b.x, py = b.y, pz = b.z;
      b.x += (o.x - b.x) * k; b.y += (o.y - b.y) * k; b.z += (o.z - b.z) * k;
      const e = 1 - Math.exp(-dt * 6), f = 1 - Math.exp(-dt * 9);
      b.vx += ((b.x - px) / dt - b.vx) * e; b.vy += ((b.y - py) / dt - b.vy) * e; b.vz += ((b.z - pz) / dt - b.vz) * e;
      b.fold += (o.fold - b.fold) * f; b.flat += (o.flat - b.flat) * f; b.size += (o.size - b.size) * f; b.grey += (o.grey - b.grey) * f;
      const speed = Math.hypot(b.vx, b.vz);
      if (speed > 0.15) {
        const want = Math.atan2(b.vx, b.vz);
        let d = want - b.yaw;
        d -= Math.round(d / TAU) * TAU;
        b.yaw += d * (1 - Math.exp(-dt * 8));
        b.roll += (clamp(-d * 2.4, -0.9, 0.9) - b.roll) * e;
      }
      b.pitch += (clamp(-Math.atan2(b.vy, speed + 0.6), -0.9, 0.7) - b.pitch) * e;
      // Beats faster upwards, glides downwards.
      const climb = clamp(0.45 + b.vy * 0.16 + (speed < 1.2 ? 0.5 : 0), 0.12, 1.25);
      b.power = (b.power ?? 0.5) + (climb - (b.power ?? 0.5)) * e;
      b.beat += dt * (6.5 + b.power * 7) / Math.sqrt(Math.max(0.5, b.size));
    }
    const flap = Math.sin(b.beat), late = Math.sin(b.beat - 0.9);
    const amp = 0.2 + 0.42 * (b.power ?? 0.5);
    let q = euler(b.yaw, b.pitch, b.roll);
    if (b.flat > 0.001) {
      const s = euler(o.yaw, o.pitch, o.roll), t = b.flat > 0.995 ? 1 : smooth(0, 1, b.flat);
      const sign = q[0] * s[0] + q[1] * s[1] + q[2] * s[2] + q[3] * s[3] < 0 ? -1 : 1;
      q = q.map((v, i) => lerp(v * sign, s[i], t));
      const l = 1 / Math.hypot(...q);
      q = q.map((v) => v * l);
    }
    const size = b.size * this.free(b.x, b.y, b.z);
    const col = b.grey > 0.001 ? mix3(b.col, b.i % 2 ? C.grey : C.white, b.grey) : b.col;
    if (size > 0.02) this.birds.add(b.x, b.y, b.z, q, size, size, size, (flap * amp + 0.1) * b.fold, col, clamp(b.fold), late * amp * 0.8);
  }
}
