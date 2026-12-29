// Where the camera stands and what light falls on the world at every point of the story.
//
// `p` is the position in the story: 0 ring, 1 line, 2 release, 3 team, 5 fleet, 6 night, 7 decision, 8 start.
// A scene of the page holds one part of it or two (SCENES), and between two scenes the story goes on. What lies
// around 4 is behind the sheet with the app. Also while a scene is held, scrolling turns the picture and moves it
// up with the words.

import { clamp, lerp, lookAt, mix3, mul, perspective, rgb, smooth } from './math.js';

const DEG = Math.PI / 180;

/** Per scene of the page, in its order: the part of the story it shows while it is held. */
export const SCENES = [[0.42, 0.72], [1.25, 2.6], [3.25, 3.75], [5.25, 6.7], [7.25, 7.75], [8.25, 8.75]];
/** The scene that `p` belongs to; the ways between two scenes are shared. */
export const sceneOf = (p) => Math.max(0, SCENES.findLastIndex(([from], i) => i && p >= (SCENES[i - 1][1] + from) / 2));

// at, target, yaw, pitch, size of what must be in the picture; `tall`: the same for upright screens.
const CAMERA = [
  { at: 0, t: [0.4, 3.4, 0], yaw: -22, pitch: 4, fit: [12.4, 9], tall: { fit: [9.6, 9.6] } },
  { at: 0.66, t: [0.4, 3.6, 0], yaw: -9, pitch: 7, fit: [12.4, 9], tall: { fit: [9.6, 9.6] } },
  { at: 1.25, t: [0, 2.9, 15], yaw: 40, pitch: 13, fit: [25, 11], tall: { yaw: 57, pitch: 20, fit: [18, 15], t: [0, 2.4, 15] } },
  { at: 1.75, t: [2, 3.2, 15], yaw: 30, pitch: 10, fit: [25, 11], tall: { yaw: 48, pitch: 16, fit: [18, 15], t: [1, 2.6, 15] } },
  { at: 2.3, t: [0, 8.6, 13], yaw: 12, pitch: -7, fit: [18, 13], tall: { fit: [14, 15] } },
  { at: 2.75, t: [0, 8, 11], yaw: -2, pitch: 0, fit: [18, 13], tall: { fit: [14, 15] } },
  { at: 3.25, t: [1.2, 2.7, 1], yaw: -20, pitch: 26, fit: [23, 13], tall: { fit: [21, 17], pitch: 36, t: [0.4, 2, 1] } },
  { at: 3.75, t: [1.6, 3, 0.5], yaw: -4, pitch: 22, fit: [23, 13], tall: { fit: [21, 17], pitch: 32, t: [0.4, 2, 1] } },
  { at: 5.3, t: [1, 18, 0], yaw: -14, pitch: 20, fit: [138, 70], tall: { fit: [102, 128], pitch: 29, t: [0, 10, -16], yaw: -12 } },
  { at: 5.75, t: [1, 18, 0], yaw: -5, pitch: 17, fit: [138, 70], tall: { fit: [102, 128], pitch: 27, t: [0, 11, -16], yaw: -5 } },
  { at: 6.25, t: [1, 21, 0], yaw: 8, pitch: 10, fit: [136, 68], tall: { fit: [100, 110], pitch: 17, t: [0, 17, -16], yaw: 7 } },
  { at: 6.7, t: [1, 21, 0], yaw: 16, pitch: 8, fit: [132, 66], tall: { fit: [98, 106], pitch: 14, t: [0, 18, -16], yaw: 14 } },
  { at: 7.2, t: [4.6, 3.6, 0], yaw: 12, pitch: 17, fit: [29, 14], tall: { t: [0.4, 3, 0], fit: [23, 13], pitch: 22 } },
  { at: 7.75, t: [4.6, 3.6, 0], yaw: 4, pitch: 15, fit: [29, 14], tall: { t: [0.4, 3, 0], fit: [22, 12.5], pitch: 21 } },
  { at: 8.25, t: [0.2, 3.5, 0], yaw: -10, pitch: 4, fit: [13, 9], tall: { fit: [9.8, 9.8] } },
  { at: 9, t: [0.2, 3.5, 0], yaw: -3, pitch: 2, fit: [12, 8.6], tall: { fit: [9.4, 9.4] } },
].map((c) => ({ ...c, scene: sceneOf(c.at) }));

const env = (e) => ({ ...e, ...Object.fromEntries(['horizon', 'zenith', 'shade', 'sunCol', 'sky', 'bounce', 'halo'].map((k) => [k, scaled(e[k])])) });
const scaled = ([hex, power = 1]) => rgb(hex).map((c) => c * power);

const DAWN = env({
  horizon: ['#f7e6df'], zenith: ['#a9c6f7'], shade: ['#b3bfe6'], sunCol: ['#ffdcb8', 1.05], sky: ['#c3d4fa', 0.62], bounce: ['#e9cfc6', 0.5],
  halo: ['#ffd9a8', 0.25], az: -58, el: 27, stars: 0, day: 1, shadow: 0.92,
});
const GREY = env({
  horizon: ['#d3d6da'], zenith: ['#bcc2ca'], shade: ['#c3c7cd'], sunCol: ['#eef0f2', 0.62], sky: ['#c6cbd2', 0.72], bounce: ['#b4b8be', 0.55],
  halo: ['#ffffff', 0], az: -28, el: 58, stars: 0, day: 1, shadow: 0.8,
});
const DAY = env({
  horizon: ['#e4eefc'], zenith: ['#6fa4f8'], shade: ['#a5baea'], sunCol: ['#fff0d6', 1.2], sky: ['#b7cffb', 0.62], bounce: ['#d9e0ee', 0.5],
  halo: ['#fff4da', 0.35], az: -40, el: 42, stars: 0, day: 1, shadow: 0.95,
});
const DUSK = env({
  horizon: ['#ffe1c6'], zenith: ['#9f9be0'], shade: ['#c4a3c6'], sunCol: ['#ffc78c', 1.2], sky: ['#b4bdf2', 0.6], bounce: ['#e0b8b4', 0.42],
  halo: ['#ff9d5c', 0.55], az: -66, el: 17, stars: 0, day: 1, shadow: 0.95,
});
const TWILIGHT = env({
  horizon: ['#8a6fa6'], zenith: ['#3a3c86'], shade: ['#8f7fb8'], sunCol: ['#ff9f7a', 0.7], sky: ['#7a7cd0', 0.42], bounce: ['#7a5f94', 0.48],
  halo: ['#ff8a5c', 0.35], az: -90, el: 14, stars: 0.3, day: 0.4, shadow: 0.92,
});
const NIGHT = env({
  horizon: ['#24336f'], zenith: ['#070c28'], shade: ['#7f8cc8'], sunCol: ['#8fa8ff', 0.42], sky: ['#4560c0', 0.26], bounce: ['#232f6a', 0.55],
  halo: ['#6d86ff', 0.05], az: -146, el: 40, stars: 0.9, day: 0, shadow: 0.9,
});
const STILL = env({
  horizon: ['#17214f'], zenith: ['#050920'], shade: ['#8c96c8'], sunCol: ['#8fa8ff', 0.26], sky: ['#3a54b0', 0.2], bounce: ['#161e47', 0.5],
  halo: ['#6d86ff', 0.03], az: -160, el: 46, stars: 1, day: 0, shadow: 0.9,
});
const MORNING = env({
  horizon: ['#fdeadb'], zenith: ['#8fb8fb'], shade: ['#b6bee6'], sunCol: ['#ffdfae', 1.15], sky: ['#bcd0fb', 0.6], bounce: ['#ebd3c4', 0.5],
  halo: ['#ffdca0', 0.45], az: -48, el: 30, stars: 0, day: 1, shadow: 0.93,
});
const LIGHT = [
  [0, DAWN], [0.75, DAWN], [1.2, GREY], [1.75, GREY], [2.15, DAY], [4.6, DAY], [5.3, DUSK], [5.5, DUSK], [5.77, TWILIGHT],
  [6.03, NIGHT], [6.75, NIGHT], [7.1, STILL], [7.8, STILL], [8.15, MORNING], [9, MORNING],
];

const at = (list, p, pos) => {
  let i = 0;
  while (i < list.length - 2 && pos(list[i + 1]) <= p) i++;
  const a = pos(list[i]), b = pos(list[i + 1]);
  return [list[i], list[i + 1], smooth(a, b, p), clamp((p - a) / (b - a))];
};

export class View {
  constructor() {
    this.vp = new Float32Array(16);
    this.proj = new Float32Array(16);
    this.view = new Float32Array(16);
    this.lights = new Float32Array(24);
    this.lightCols = new Float32Array(18);
    this.basis = new Float32Array(9);
    this.eye = [0, 0, 0];
    this.back = rgb('#fbfbfe');
    this.w = this.h = 1;
    this.sway = [0, 0];
    this.shift = []; // per scene how far it is off its place on the screen, in CSS pixels
    this.nudge = 0; // light that comes back after the visitor's answer
  }

  /** `w`, `h`: canvas in CSS pixels; `boxes`: per scene where the picture goes, as [left, top, right, bottom]. */
  layout(w, h, tall, boxes) {
    this.w = w;
    this.h = h;
    this.tall = tall;
    this.boxes = boxes;
  }

  frame(p, time) {
    const { w, h, tall, boxes } = this;
    let [a, b, soft, even] = at(CAMERA, p, (c) => c.at);
    // Never quite at rest between two places: scrolling always turns the picture.
    const k = lerp(even, soft, 0.4);
    if (tall) { a = { ...a, ...a.tall }; b = { ...b, ...b.tall }; }
    const fov = 28 * DEG, ty = Math.tan(fov / 2), aspect = w / h, tx = ty * aspect;
    const boxOf = (c) => {
      const [l, t, r, u] = boxes[c.scene], y = this.shift[c.scene] || 0;
      return [l, t + y, r, u + y];
    };
    const boxA = boxOf(a), boxB = boxOf(b), box = (this.box = boxA.map((v, i) => lerp(v, boxB[i], k)));
    const far = (c, r) => Math.max(c.fit[0] / 2 / (tx * (r[2] - r[0]) / w), c.fit[1] / 2 / (ty * (r[3] - r[1]) / h));
    const dist = Math.exp(lerp(Math.log(far(a, boxA)), Math.log(far(b, boxB)), k));
    const t = mix3(a.t, b.t, k);
    const yaw = (lerp(a.yaw, b.yaw, k) + Math.sin(time * 0.13) * 1.6 + this.sway[0] * 5) * DEG;
    const pitch = Math.max(0.2, lerp(a.pitch, b.pitch, k) + Math.sin(time * 0.17) * 0.5 - this.sway[1] * 2.5) * DEG;
    const { eye } = this;
    eye[0] = t[0] + Math.sin(yaw) * Math.cos(pitch) * dist;
    eye[1] = t[1] + Math.sin(pitch) * dist;
    eye[2] = t[2] + Math.cos(yaw) * Math.cos(pitch) * dist;
    // Never below the table.
    eye[1] = Math.max(eye[1], 0.8);
    const cx = (box[0] + box[2]) / w - 1, cy = 1 - (box[1] + box[3]) / h;
    lookAt(this.view, eye[0], eye[1], eye[2], t[0], t[1], t[2]);
    perspective(this.proj, fov, aspect, Math.max(0.5, dist * 0.06), dist * 6 + 260, cx, cy);
    mul(this.vp, this.proj, this.view);
    const v = this.view;
    this.basis.set([v[0], v[4], v[8], v[1], v[5], v[9], v[2], v[6], v[10]]);
    this.ray = [tx, ty, cx, cy];
    this.dist = dist;

    const [e, f, m] = at(LIGHT, p, (l) => l[0]);
    const A = e[1], B = f[1];
    for (const key of ['horizon', 'zenith', 'shade', 'sunCol', 'sky', 'bounce', 'halo']) this[key] = mix3(A[key], B[key], m);
    if (this.nudge > 0) {
      this.sky = this.sky.map((c) => c * (1 + this.nudge * 0.9));
      this.sunCol = this.sunCol.map((c) => c * (1 + this.nudge * 1.6));
    }
    this.day = lerp(A.day, B.day, m);
    this.stars = lerp(A.stars, B.stars, m) * smooth(0.4, 1, m > 0 && B.stars === 0 ? 1 - m : 1);
    this.shadow = lerp(A.shadow, B.shadow, m);
    const az = lerp(A.az, B.az, m) * DEG, el = lerp(A.el, B.el, m) * DEG;
    this.sun = [Math.sin(az) * Math.cos(el), Math.sin(el), Math.cos(az) * Math.cos(el)];
    // Near scenes fade into the cove, the far view shows the whole table.
    const open = smooth(4.72, 5.15, p) * (1 - smooth(6.8, 7.15, p));
    this.open = open;
    this.fog = [lerp(dist + 9, dist + 90, open), lerp(dist + 46, dist + 420, open), 0.35, 1 - 0.75 * open];
    const reach = lerp(Math.max(a.fit[0], a.fit[1]), Math.max(b.fit[0], b.fit[1]), k);
    this.focus = [t[0], lerp(1, 4, open), t[2], clamp(reach * 0.78, 13, 105)];
    return this;
  }

  /** World position → CSS pixels on the canvas, plus the distance. */
  project(x, y, z) {
    const m = this.vp;
    const cw = m[3] * x + m[7] * y + m[11] * z + m[15];
    return [
      ((m[0] * x + m[4] * y + m[8] * z + m[12]) / cw * 0.5 + 0.5) * this.w,
      (0.5 - (m[1] * x + m[5] * y + m[9] * z + m[13]) / cw * 0.5) * this.h,
      cw,
    ];
  }

  /** A point `depth` in front of the camera behind the pixel (x, y). */
  behind(x, y, depth) {
    const nx = (x / this.w) * 2 - 1, ny = 1 - (y / this.h) * 2, b = this.basis;
    const vx = (nx - this.ray[2]) * this.ray[0] * depth, vy = (ny - this.ray[3]) * this.ray[1] * depth;
    return [0, 1, 2].map((i) => this.eye[i] + b[i] * vx + b[3 + i] * vy - b[6 + i] * depth);
  }
}
