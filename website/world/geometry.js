// Meshes, all non-indexed triangles. Every vertex has eight floats: p (3), q (3), w (2); what they mean
// depends on the kind of mesh (see the vertex shader in engine.js). Normals come from the shader's
// derivatives, which gives the crisp facets of folded card.

import { TAU } from './math.js';

const push = (out, v) => out.push(v[0], v[1], v[2], v[3] ?? 0, v[4] ?? 0, v[5] ?? 0, v[6] ?? 0, v[7] ?? 0);
const tri = (out, a, b, c) => { push(out, a); push(out, b); push(out, c); };
const quad = (out, a, b, c, d) => { tri(out, a, b, c); tri(out, a, c, d); };

/** Unit box with bevelled edges. p: corner (±0.5), q: offset by the bevel, so the bevel keeps its size. */
export function box() {
  const out = [];
  const axes = [[0, 1, 2], [1, 2, 0], [2, 0, 1]];
  const at = (axis, sign, u, v) => {
    // A corner of the face `axis`: full size along it, one bevel short along the other two.
    const p = [0, 0, 0], q = [0, 0, 0];
    p[axis[0]] = sign * 0.5; q[axis[0]] = sign;
    p[axis[1]] = u * 0.5; p[axis[2]] = v * 0.5;
    return [...p, ...q];
  };
  for (const a of axes) for (const s of [-1, 1]) {
    const f = [at(a, s, -1, -1), at(a, s, 1, -1), at(a, s, 1, 1), at(a, s, -1, 1)];
    quad(out, ...f);
  }
  // Edges between two faces, and the eight corners.
  for (let i = 0; i < 3; i++) {
    const a = axes[i], b = axes[(i + 1) % 3];
    for (const s of [-1, 1]) for (const t of [-1, 1]) {
      const e = (face, sign, other, otherSign, along) => {
        const uv = [0, 0];
        uv[face.indexOf(other) - 1] = otherSign;
        uv[2 - face.indexOf(other)] = along;
        return at(face, sign, uv[0], uv[1]);
      };
      const A = a[0], B = b[0];
      quad(out, e(a, s, B, t, -1), e(a, s, B, t, 1), e(b, t, A, s, 1), e(b, t, A, s, -1));
    }
  }
  for (const x of [-1, 1]) for (const y of [-1, 1]) for (const z of [-1, 1]) {
    const c = [x * 0.5, y * 0.5, z * 0.5];
    tri(out, [...c, x, 0, 0], [...c, 0, y, 0], [...c, 0, 0, z]);
  }
  return new Float32Array(out);
}

/** One arc of the logo: an open ring with round ends, `depth` thick, in the XY plane. */
export function arc(radius, width, depth, from, to, steps = 72) {
  const out = [];
  const b = Math.min(0.05, width * 0.12), h = depth / 2;
  const strip = [];
  const cap = 7;
  const add = (angle, along, half) => {
    const c = Math.cos(angle), s = Math.sin(angle);
    const pt = (r) => [c * r - s * along, s * r + c * along];
    strip.push([pt(radius - half), pt(radius + half), pt(radius - Math.max(0, half - b)), pt(radius + Math.max(0, half - b))]);
  };
  for (let i = 0; i <= cap; i++) { const a = (1 - i / cap) * TAU / 4; add(from, -Math.sin(a) * width / 2, Math.cos(a) * width / 2); }
  for (let i = 1; i < steps; i++) add(from + (to - from) * i / steps, 0, width / 2);
  for (let i = 0; i <= cap; i++) { const a = (i / cap) * TAU / 4; add(to, Math.sin(a) * width / 2, Math.cos(a) * width / 2); }
  const z = (p, d, edge = 0) => [p[0], p[1], d, 0, 0, 0, 0, edge];
  for (let i = 1; i < strip.length; i++) {
    const a = strip[i - 1], c = strip[i];
    for (const s of [1, -1]) {
      const f = h * s, e = (h - b) * s;
      quad(out, z(a[2], f), z(a[3], f), z(c[3], f), z(c[2], f));
      quad(out, z(a[3], f), z(a[1], e), z(c[1], e), z(c[3], f));
      quad(out, z(a[2], f), z(a[0], e), z(c[0], e), z(c[2], f));
    }
    quad(out, z(a[1], h - b, 1), z(a[1], b - h, 1), z(c[1], b - h, 1), z(c[1], h - b, 1));
    quad(out, z(a[0], h - b, 1), z(a[0], b - h, 1), z(c[0], b - h, 1), z(c[0], h - b, 1));
  }
  return new Float32Array(out);
}

/** Disc of radius 1 and height 1 standing on y = 0, with a small bevel. */
export function disc(steps = 72) {
  const out = [];
  const ring = (r, y) => (a) => [Math.cos(a) * r, y, Math.sin(a) * r];
  const rows = [ring(0, 1), ring(0.975, 1), ring(1, 0.86), ring(1, 0)];
  for (let i = 0; i < steps; i++) {
    const a = (i / steps) * TAU, b = ((i + 1) / steps) * TAU;
    for (let k = 1; k < rows.length; k++) quad(out, rows[k - 1](a), rows[k - 1](b), rows[k](b), rows[k](a));
  }
  return new Float32Array(out);
}

export function sphere(n = 28, m = 18) {
  const out = [];
  const at = (i, j) => {
    const a = (i / n) * TAU, b = (j / m) * Math.PI;
    return [Math.sin(b) * Math.cos(a) * 0.5, Math.cos(b) * 0.5, Math.sin(b) * Math.sin(a) * 0.5];
  };
  for (let i = 0; i < n; i++) for (let j = 0; j < m; j++) quad(out, at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
  return new Float32Array(out);
}

/**
 * A sheet of paper that is a slat when flat and a bird when folded. p: the bird (nose +Z), q: the flat
 * sheet, w.x: side × joint (0 body, ±1 elbow, ±2 wing tip), w.y: 1 for faces seen from below.
 */
export function bird() {
  const out = [];
  // name: [bird x, y, z, flat x, flat z, joint]
  const V = {
    beak: [0, 0.02, 0.66, 0, 0.26, 0],
    neck: [0.075, 0.05, 0.4, 0.06, 0.26, 0],
    front: [0.1, 0.06, 0.24, 0.14, 0.26, 0],
    back: [0.09, 0.05, -0.16, 0.14, -0.26, 0],
    tail: [0.2, 0.03, -0.78, 0.06, -0.26, 0],
    notch: [0, 0.03, -0.42, 0, -0.26, 0],
    spine: [0, 0.12, 0.12, 0, 0, 0],
    keel: [0, -0.13, 0.14, 0, 0, 0],
    elbowF: [0.5, 0.09, 0.4, 0.55, 0.26, 1],
    elbowB: [0.44, 0.06, -0.04, 0.55, -0.26, 1],
    tipF: [1.2, 0.02, -0.06, 1, 0.26, 2],
    tipB: [1.12, 0.02, -0.2, 1, -0.26, 2],
  };
  const v = (name, side, below) => {
    const [x, y, z, fx, fz, joint] = V[name];
    return [x * side, y, z, fx * side, below ? -0.012 : 0, fz, joint * side, below ? 1 : 0];
  };
  const top = [
    ['beak', 'neck', 'spine'], ['neck', 'front', 'spine'], ['front', 'back', 'spine'], ['back', 'notch', 'spine'],
    ['back', 'tail', 'notch'], ['front', 'elbowF', 'elbowB'], ['front', 'elbowB', 'back'],
    ['elbowF', 'tipF', 'elbowB'], ['tipF', 'tipB', 'elbowB'],
  ];
  const under = [['beak', 'neck', 'keel'], ['neck', 'front', 'keel'], ['front', 'back', 'keel'], ['back', 'notch', 'keel']];
  for (const side of [1, -1]) {
    // Wound counter-clockwise seen from above on both sides, so front faces are the coloured ones.
    for (const [a, b, c] of top) side > 0 ? tri(out, v(a, 1), v(b, 1), v(c, 1)) : tri(out, v(a, -1), v(c, -1), v(b, -1));
    for (const [a, b, c] of under) side > 0 ? tri(out, v(a, 1, 1), v(c, 1, 1), v(b, 1, 1)) : tri(out, v(a, -1, 1), v(b, -1, 1), v(c, -1, 1));
  }
  return new Float32Array(out);
}

export const plane = () => new Float32Array([-1, 0, -1, 1, 0, 1, 1, 0, -1, -1, 0, -1, -1, 0, 1, 1, 0, 1].flatMap((_, i, a) => (i % 3 ? [] : [a[i], a[i + 1], a[i + 2], 0, 0, 0, 0, 0])));
