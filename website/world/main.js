// The live version of the homepage: ties the paper world to the page's scroll position.
// The page works without it; `html.live` (set by assets/js/boot.js before the first paint) gives the
// scenes their height, `html.ready` takes the still pictures away once the first frame is drawn.

import { Engine } from './engine.js';
import { clamp, lerp, smooth } from './math.js';
import { View } from './story.js';
import { GATES, World } from './world.js';

const root = document.documentElement;
const canvas = document.getElementById('world');
const query = new URLSearchParams(location.search);
// `?capture`: frames only on request, for the still pictures and for tests (see website/README.md).
const capture = query.has('capture');

// While a scene is held, its words and its picture still go up by this share of the screen. Nothing on the
// page may stand still under a scrolling finger: check with scroll-check.mjs after changes here.
const DRIFT = { wide: 0.24, tall: 0.21 };
const START = 0.42, LEAVE = 0.72; // of the story, at the top of the page and when the first screen is gone

const LEVELS = [
  { ratio: 2, shadow: 2048, taps: 9 },
  { ratio: 1.6, shadow: 2048, taps: 4 },
  { ratio: 1.25, shadow: 1024, taps: 4 },
  { ratio: 1, shadow: 1024, taps: 4 },
  { ratio: 0.75, shadow: 512, taps: 4 },
];

function start() {
  const scenes = [...document.querySelectorAll('[data-scene]')].map((el) => ({ el, pin: el.querySelector('.pin'), copy: el.querySelector('.copy'), extra: [...el.querySelectorAll('[data-fade]')], parts: [], top: 0, height: 1, hold: 0, from: 0, to: 1, offset: 0, shown: -1 }));
  const strip = document.querySelector('[data-spark]');
  const card = document.querySelector('[data-need]');
  const sheets = [...document.querySelectorAll('.sheet')];
  const labels = [...document.querySelectorAll('[data-label]')].map((el) => ({ el, at: Number(el.dataset.at), name: el.dataset.label, on: false }));
  const pause = document.querySelector('[data-pause]');
  const small = Math.min(screen.width, screen.height) < 700;

  const engine = new Engine(canvas);
  const world = new World(engine, small ? 170 : 250);
  const view = new View();
  let level = small ? 1 : 0;
  let w = 1, h = 1, bar = 68, seen = 1; // canvas size, and the height that is visible with the browser's bars shown
  let covered = false, paused = false, lost = false, flat = false, night = null, resized = true;
  let goal = 0, p = -1, time = 40, last = 0, raf = 0, moved = 0;
  const pointer = [0, 0];

  const probe = document.createElement('div');
  probe.className = 'probe';
  const nav = document.querySelector('nav.top');
  document.body.append(probe);

  function measure() {
    // `lvh`/`svh` do not change while the address bar slides in and out, so nothing jumps.
    const tallNow = canvas.getBoundingClientRect();
    w = tallNow.width;
    h = tallNow.height;
    seen = probe.getBoundingClientRect().height || innerHeight;
    bar = nav.offsetHeight;
    const y = scrollY;
    for (const [i, s] of scenes.entries()) {
      const r = s.el.getBoundingClientRect();
      s.top = r.top + y;
      s.height = r.height;
      s.hold = i && getComputedStyle(s.pin).position === 'sticky' ? Math.max(1, r.height - seen) : 0;
      s.first = !i || !s.el.previousElementSibling?.matches('.scene'); // comes up from under a sheet
    }
    // The way from one scene to the next is shared; where a sheet lies between them, each has its own.
    for (const [i, s] of scenes.entries()) {
      const next = scenes[i + 1], end = s.top + s.height;
      s.to = next && next.top < end + 1 ? (s.top + s.hold + next.top) / 2 : end;
      s.from = i && scenes[i - 1].to < s.top ? Math.max(scenes[i - 1].to, s.top - seen) : 0;
    }
    const tall = w / seen < 1;
    // The picture gets the room its scene's words leave: beside them, or between them and the small print.
    const boxes = scenes.map(({ el, pin: held, copy }, i) => {
      const pin = held.getBoundingClientRect(), c = copy.getBoundingClientRect();
      scenes[i].parts = [...copy.children, ...el.querySelectorAll('.cue')].map((e) => { const r = e.getBoundingClientRect(); return { e, top: r.top - pin.top, h: r.height, cut: null }; });
      if (!tall) return [Math.min(c.right - pin.left + w * 0.055, w * 0.56), seen * 0.13, w * 0.98, seen * 0.94];
      const low = [...el.querySelectorAll('[data-low]')].map((e) => e.getBoundingClientRect()).find((r) => r.height);
      const top = c.bottom - pin.top, bottom = low ? low.top - pin.top : seen * 0.97;
      if (!scenes[i].hold) return [w * 0.03, top, w * 0.97, Math.max(pin.height * 0.97, top + seen * 0.3)]; // reaches over the edge: there is more
      return [w * 0.03, Math.min(top + 14, seen * 0.62), w * 0.97, Math.max(bottom - 10, Math.min(top + 14, seen * 0.62) + seen * 0.2)];
    });
    view.layout(w, h, tall, boxes);
    world.setTall(tall);
    resized = true;
    read();
  }

  function size() {
    const q = LEVELS[level], ratio = Math.min(devicePixelRatio || 1, q.ratio);
    engine.quality(q);
    engine.resize(Math.round(w * ratio), Math.round(h * ratio));
  }

  /** Scroll position → position in the story. */
  function read() {
    const y = scrollY;
    let v = START;
    for (const [i, s] of scenes.entries()) {
      const held = s.top + s.hold;
      if (i && y < s.from) break;
      if (!i) v = lerp(START, LEAVE, clamp(y / s.to));
      else if (y < s.top) v = i + lerp(s.first ? 0.2 : 0, 0.25, (y - s.from) / (s.top - s.from));
      else if (!s.hold) v = i + 0.25 + 0.5 * clamp((y - s.top) / s.height);
      else if (y < held) v = i + 0.25 + (0.5 * (y - s.top)) / s.hold;
      else v = i + clamp(0.75 + (0.25 * (y - held)) / (s.to - held), 0, 0.9999);
    }
    goal = v;
    const drift = seen * (view.tall ? DRIFT.tall : DRIFT.wide);
    for (const [i, s] of scenes.entries()) {
      const x = y - s.top, near = Math.abs(x) < s.height + seen;
      const moved = s.hold && !flat ? drift * (0.5 - clamp(x / s.hold)) : 0;
      // Where the scene is, seen from its place on the screen: the picture goes with it.
      s.offset = flat ? 0 : clamp(moved - Math.min(0, x) - Math.max(0, x - s.hold), -seen, seen);
      if (near && moved !== s.moved) { s.moved = moved; s.pin.style.transform = moved ? `translate3d(0, ${moved.toFixed(1)}px, 0)` : ''; }
      view.shift[i] = s.offset;
    }
    covered = sheets.some((s) => {
      const r = s.getBoundingClientRect();
      return r.top <= 0 && r.bottom >= innerHeight;
    });
  }

  function place(el) {
    const r = el.getBoundingClientRect();
    return [r.left + r.width / 2, r.top + r.height / 2];
  }

  // ─── The page around the picture ───────────────────────────────────────────────────────────

  const SPOTS = {
    line: (i) => [GATES[i], 7.4, 15],
    spark: () => [world.spark[0], world.spark[1] + 0.9, world.spark[2]],
    coordinator: () => [0, 6.6, 0],
    agent: () => [2.35, 3.6, 7.2],
    app: () => [7.3, 8.6, -4.6],
    forum: () => [-7.4, 6, -4.4],
    laptop: () => (view.tall ? [0, 25, -30] : [0, 44, -34]),
    desktop: () => [world.map.tower[0], 58, world.map.tower[1]],
    server: () => [world.map.server[0], 32, world.map.server[1]],
    you: () => [world.map.fleet[0], 14, world.map.fleet[2]],
    improver: () => [clamp(world.scan ?? 0) * 33.5 - 19, 8.2, 15],
  };

  const shownAt = (i) => {
    // Beside the picture there is room for words on their way in and out; above it they would cross it. The way
    // between two scenes (site.css) is as long as the old words need to go and the new ones to come.
    const s = scenes[i], x = (scrollY - s.top) / seen, hold = s.hold / seen, tall = view.tall;
    const comes = s.first ? 1 : smooth(tall ? -0.16 : -0.3, -0.02, x);
    const goes = i === scenes.length - 1 || !i ? 0 : smooth(hold, hold + (tall ? 0.17 : 0.26), x);
    return comes * (1 - goes);
  };
  /** How much of the current scene's words can be seen: the birds leave them their room. */
  const words = () => Math.max(...scenes.map((_, i) => shownAt(i)));

  function page() {
    for (const [i, s] of scenes.entries()) {
      const shown = shownAt(i);
      if (Math.abs(shown - s.shown) > 0.004 || (shown !== s.shown && (shown === 0 || shown === 1))) {
        s.shown = shown;
        if (s.copy) s.copy.style.opacity = shown;
        for (const e of s.extra) e.style.opacity = shown;
        s.el.classList.toggle('away', shown < 0.05);
      }
      // Words go out line by line before they reach the bar.
      if (shown > 0) for (const part of s.parts) {
        const y = bar - part.top - s.offset, cut = y < -4 ? null : Math.round(Math.min(y, part.h + 21));
        if (cut === part.cut) continue;
        part.cut = cut;
        part.e.style.maskImage = part.e.style.webkitMaskImage = cut === null ? '' : `linear-gradient(transparent ${cut - 20}px, #000 ${cut + 4}px)`;
      }
    }
    for (const l of labels) {
      const local = p - l.at, on = local > 0.2 && local < 0.79;
      if (on !== l.on) { l.on = on; l.el.classList.toggle('on', on); }
      if (!on) continue;
      const [name, n] = l.name.split(':');
      const [x, y, z] = SPOTS[name](Number(n));
      const [sx, sy] = view.project(x, y, z);
      const half = l.el.offsetWidth / 2 + 8, left = half + (view.tall ? 0 : view.boxes[l.at][0]), top = view.boxes[l.at][1] + view.shift[l.at] + 22;
      l.el.style.transform = `translate(${clamp(sx, left, Math.max(left, w - half)).toFixed(1)}px, ${Math.max(sy, view.tall ? top : 90).toFixed(1)}px) translate(-50%, -100%)`;
    }
    const dark = p > 5.92 && p < 7.96;
    if (dark !== night) { night = dark; root.dataset.sky = dark ? 'night' : 'day'; }
  }

  // ─── Frames ────────────────────────────────────────────────────────────────────────────────

  function draw(dt) {
    // Together with drawing: a canvas is blank after a change of its size.
    if (resized) { resized = false; size(); }
    if (p < 1 && strip) {
      world.origin = place(strip);
    }
    if (p > 6.9 && p < 8.1 && card && !card.hidden) world.card = place(card);
    view.nudge = world.answer && p < 7.9 ? smooth(0.5, 1.4, world.wake) * 0.9 : 0;
    view.frame(p, time);
    view.words = words();
    world.update(p, time, dt, view);
    engine.render(view);
    page();
  }

  /** Moves the world on without drawing it. */
  function step(dt) {
    time += dt;
    if (card && !card.hidden) world.card = place(card);
    view.frame(p, time);
    view.words = words();
    world.update(p, time, dt, view);
    for (const b of engine.batches) b.count = 0;
    engine.glows.count = 0;
  }

  const spent = { n: 0, sum: 0, js: 0, skip: 20 };
  function adapt(ms) {
    if (spent.skip-- > 0 || ms > 400) return;
    spent.sum += ms;
    if (++spent.n < 45) return;
    const mean = spent.sum / spent.n;
    spent.n = spent.sum = 0;
    if (mean > 21 && level < LEVELS.length - 1 && !spent.settled) {
      if (spent.slow && mean > spent.slow * 0.88) {
        // It did not help: the frame rate is capped (low power mode), not the picture too heavy.
        level = spent.from;
        spent.settled = true;
      } else {
        spent.slow = mean;
        spent.from = level;
        level = Math.min(level + (mean > 40 ? 2 : 1), LEVELS.length - 1);
      }
      resized = true;
      spent.skip = 20;
    } else if (mean > 110 && !query.has('3d')) stop(); // even the plainest picture is too much here
  }

  function tick(now) {
    raf = 0;
    if (document.hidden || lost) return;
    const ms = Math.min(1000, now - last), dt = Math.min(0.05, ms / 1000);
    last = now;
    if (covered) { p = -1; return; } // the story goes on elsewhere behind the sheet
    if (engine.gl.isContextLost()) return stop();
    const near = 1 - Math.exp(-dt * 14), before = p;
    p = p < 0 || Math.abs(goal - p) > 1.6 ? goal : p + (goal - p) * near;
    const still = Math.abs(goal - before) < 0.0004;
    if (!still) moved = now;
    // Paused: the world only moves as far as the visitor scrolls.
    const runs = !paused || now - moved < 500 || (world.answer && time - world.answer.time < 4);
    if (runs) {
      time += dt;
      const t0 = performance.now();
      view.sway[0] += (pointer[0] - view.sway[0]) * dt * 2;
      view.sway[1] += (pointer[1] - view.sway[1]) * dt * 2;
      draw(dt);
      spent.js = performance.now() - t0;
      adapt(ms);
      if (!root.classList.contains('ready')) root.classList.add('ready');
    }
    if (runs || !still) wake();
  }
  function wake() {
    if (!raf && !capture && !lost) raf = requestAnimationFrame(tick);
  }

  /** Back to the still pictures, at the same place in the story. */
  function stop() {
    if (lost) return;
    lost = true;
    cancelAnimationFrame(raf);
    const i = Math.floor(goal), at = scenes[i];
    const near = at && scrollY + seen > at.top && scrollY < at.top + at.height;
    root.classList.remove('live', 'ready');
    delete root.dataset.sky;
    for (const s of scenes) { s.el.classList.remove('away'); s.pin.style.transform = ''; for (const e of [s.copy, ...s.extra, ...s.parts.map((q) => q.e)]) if (e) e.style.opacity = e.style.maskImage = e.style.webkitMaskImage = ''; }
    if (near) at.el.scrollIntoView();
  }

  addEventListener('scroll', () => { read(); wake(); }, { passive: true });
  let width = innerWidth;
  addEventListener('resize', () => {
    // Phones send this while the address bar moves; only a new width is a new layout there.
    if (matchMedia('(pointer: coarse)').matches && innerWidth === width) return;
    width = innerWidth;
    measure();
    wake();
  });
  new ResizeObserver(() => { measure(); wake(); }).observe(document.body);
  document.addEventListener('visibilitychange', () => { last = performance.now(); spent.skip = 10; wake(); });
  if (matchMedia('(hover: hover)').matches) {
    addEventListener('pointermove', (e) => { pointer[0] = e.clientX / innerWidth - 0.5; pointer[1] = e.clientY / innerHeight - 0.5; }, { passive: true });
  }
  canvas.addEventListener('webglcontextlost', (e) => { e.preventDefault(); stop(); });
  document.addEventListener('coocoo:answer', (e) => { world.answer = e.detail ? { value: e.detail, time } : null; wake(); });
  pause?.addEventListener('click', () => {
    paused = !paused;
    root.classList.toggle('paused', paused);
    pause.querySelector('span').textContent = paused ? 'Play motion' : 'Pause motion';
    last = performance.now();
    wake();
  });

  // Compile without holding up the page, then draw.
  const go = () => {
    if (!engine.ready()) return setTimeout(go, 30);
    measure();
    document.fonts?.ready.then(() => { measure(); wake(); });
    last = performance.now();
    // The birds are in the air when the curtain rises.
    p = goal;
    for (let i = 0; i < 24; i++) step(0.05);
    if (!capture) {
      setTimeout(() => { world.launched = time; }, 1000); // with the dot on the example, see .strip in site.css
      return wake();
    }
    world.launched = 0;
    window.coocooWorld = {
      /** Draws the story at `at`, after `seconds` of flight. */
      draw(at, seconds = 4, answer) {
        if (answer) world.answer = { value: answer, time: time + seconds - 6 };
        p = goal = at;
        for (let t = 0; t < seconds; t += 1 / 30) step(1 / 30);
        draw(1 / 30);
        root.classList.add('ready');
        engine.gl.finish();
        return { ...engine.stats, js: spent.js };
      },
      /** The picture at the page's scroll position, always at the same moment: what differs is the scrolling. */
      frame(moment = 60) {
        read();
        p = goal;
        world.travel = 0;
        world.sparkSet = false;
        for (const b of world.flock) Object.assign(b, { started: false, yaw: 0, pitch: 0, roll: 0, vx: 0, vy: 0, vz: 1, power: 0.5, beat: b.a * 6.28 });
        time = moment - 1.5;
        for (let i = 0; i < 45; i++) step(1 / 30);
        draw(1 / 30);
        engine.gl.finish();
        return p;
      },
      project: (...at) => view.project(...at),
      /** Without the labels, and with the picture at its scene's place wherever the page is. */
      still(on) { flat = on; read(); for (const l of labels) l.el.style.display = on ? 'none' : ''; },
    };
    root.classList.add('ready');
  };
  window.coocooStats = () => ({ ...engine.stats, js: spent.js, level, p, size: [canvas.width, canvas.height] });
  go();
}

if (root.classList.contains('live') && canvas) {
  try {
    start();
  } catch (err) {
    console.warn('The 3D view is not available:', err.message);
    root.classList.remove('live', 'ready');
  }
}
