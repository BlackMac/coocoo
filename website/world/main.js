// The live version of the homepage: ties the paper world to the page's scroll position.
// The page works without it; `html.live` (set by assets/js/boot.js before the first paint) gives the
// scenes their height, `html.ready` takes the still pictures away once the first frame is drawn.

import { Engine } from './engine.js';
import { clamp, smooth } from './math.js';
import { View } from './story.js';
import { GATES, World } from './world.js';

const root = document.documentElement;
const canvas = document.getElementById('world');
const query = new URLSearchParams(location.search);
// `?capture`: frames only on request, for the still pictures and for tests (see website/README.md).
const capture = query.has('capture');

const LEVELS = [
  { ratio: 2, shadow: 2048, taps: 9 },
  { ratio: 1.6, shadow: 2048, taps: 4 },
  { ratio: 1.25, shadow: 1024, taps: 4 },
  { ratio: 1, shadow: 1024, taps: 4 },
  { ratio: 0.75, shadow: 512, taps: 4 },
];

function start() {
  const scenes = [...document.querySelectorAll('[data-scene]')].map((el) => ({ el, copy: el.querySelector('.copy'), extra: [...el.querySelectorAll('[data-fade]')], top: 0, height: 1, shown: -1 }));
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
  let w = 1, h = 1, seen = 1; // canvas size, and the height that is visible with the browser's bars shown
  let covered = false, paused = false, lost = false, night = null, resized = true;
  let goal = 0, p = -1, time = 40, last = 0, raf = 0, moved = 0;
  const pointer = [0, 0];

  const probe = document.createElement('div');
  probe.className = 'probe';
  document.body.append(probe);

  function measure() {
    // `lvh`/`svh` do not change while the address bar slides in and out, so nothing jumps.
    const tallNow = canvas.getBoundingClientRect();
    w = tallNow.width;
    h = tallNow.height;
    seen = probe.getBoundingClientRect().height || innerHeight;
    const y = scrollY;
    for (const s of scenes) {
      const r = s.el.getBoundingClientRect();
      s.top = r.top + y;
      s.height = r.height;
    }
    const tall = w / seen < 1;
    // The picture gets the room its scene's words leave: beside them, or between them and the small print.
    const boxes = scenes.map(({ el, copy }) => {
      const pin = el.querySelector('.pin').getBoundingClientRect(), c = copy.getBoundingClientRect();
      if (!tall) return [Math.min(c.right - pin.left + w * 0.055, w * 0.56), seen * 0.13, w * 0.98, seen * 0.94];
      const low = [...el.querySelectorAll('[data-low]')].map((e) => e.getBoundingClientRect()).find((r) => r.height);
      const top = c.bottom - pin.top, bottom = low ? low.top - pin.top : seen * 0.97;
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
    const mid = scrollY + seen / 2;
    let v = 0;
    for (const [i, s] of scenes.entries()) {
      if (mid < s.top) break;
      v = i + clamp((mid - s.top) / s.height, 0, 0.9999);
    }
    goal = v;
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
    shop: () => [7.3, 8.6, -4.6],
    forum: () => [-7.4, 6, -4.4],
    laptop: () => [0, 44, -34],
    desktop: () => [world.map.tower[0], 58, world.map.tower[1]],
    server: () => [world.map.server[0], 32, world.map.server[1]],
    you: () => [world.map.fleet[0], 14, world.map.fleet[2]],
    improver: () => [clamp(world.scan ?? 0) * 33.5 - 19, 8.2, 15],
  };

  const shownAt = (i) => {
    // Only while the scene holds still: words on their way in or out would cross the picture and the bar.
    const l = goal - i, edge = (seen * 0.5) / scenes[i].height;
    const comes = i ? smooth(edge - 0.09, edge - 0.005, l) : 1, goes = i === scenes.length - 1 ? 0 : smooth(1.005 - edge, 1.085 - edge, l);
    return comes * (1 - goes);
  };
  /** How much of the current scene's words can be seen: the birds leave them their room. */
  const words = () => shownAt(clamp(Math.floor(goal), 0, scenes.length - 1));

  function page() {
    for (const [i, s] of scenes.entries()) {
      const shown = shownAt(i);
      if (Math.abs(shown - s.shown) > 0.004 || (shown !== s.shown && (shown === 0 || shown === 1))) {
        s.shown = shown;
        if (s.copy) s.copy.style.opacity = shown;
        for (const e of s.extra) e.style.opacity = shown;
        s.el.classList.toggle('away', shown < 0.05);
      }
    }
    for (const l of labels) {
      const local = p - l.at, on = local > 0.2 && local < 0.79;
      if (on !== l.on) { l.on = on; l.el.classList.toggle('on', on); }
      if (!on) continue;
      const [name, n] = l.name.split(':');
      const [x, y, z] = SPOTS[name](Number(n));
      const [sx, sy] = view.project(x, y, z);
      const half = l.el.offsetWidth / 2 + 8, top = view.boxes[l.at][1] + 22;
      l.el.style.transform = `translate(${clamp(sx, half, Math.max(half, w - half)).toFixed(1)}px, ${Math.max(sy, view.tall ? top : 90).toFixed(1)}px) translate(-50%, -100%)`;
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
    if (covered) return;
    const near = 1 - Math.exp(-dt * 9), before = p;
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
    for (const s of scenes) { s.el.classList.remove('away'); for (const e of [s.copy, ...s.extra]) if (e) e.style.opacity = ''; }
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
  const launch = () => { if (world.launched < 0) world.launched = time; };
  if (strip) strip.closest('[data-strip]').addEventListener('animationend', (e) => { if (e.animationName === 'type') launch(); });
  setTimeout(launch, 4200);
  pause?.addEventListener('click', () => {
    paused = !paused;
    root.classList.toggle('paused', paused);
    pause.setAttribute('aria-pressed', String(paused));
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
    if (!capture) return wake();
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
      still(on) { for (const l of labels) l.el.style.display = on ? 'none' : ''; },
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
