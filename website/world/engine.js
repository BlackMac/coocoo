// A small WebGL2 renderer for the paper world: instanced meshes, one sun with a shadow map, a few point
// lights, fog that turns into the sky, soft glows. No textures except the shadow map, no post-processing.

import { ortho, lookAt, mul } from './math.js';

const FLOATS = 16; // per instance: position + emission (4), rotation (4), size + bevel/flap (4), colour + mix (4)
export const KIND = { plain: 0, box: 1, bird: 2 };
export const LIGHTS = 6;

const SHAPE = `
layout(location=0) in vec3 a_p;
layout(location=1) in vec3 a_q;
layout(location=2) in vec2 a_w;
layout(location=3) in vec4 i_pos;
layout(location=4) in vec4 i_rot;
layout(location=5) in vec4 i_size;
layout(location=6) in vec4 i_col;
uniform int u_kind;
uniform mat4 u_vp;
vec3 turn(vec4 q, vec3 v) { return v + 2. * cross(q.xyz, cross(q.xyz, v) + q.w * v); }
vec3 shape() {
  if (u_kind == 1) {
    float b = min(i_size.w, min(i_size.x, min(i_size.y, i_size.z)) * .45);
    vec3 s = sign(a_q);
    // The face's own axis is full size, the others stop one bevel short.
    return a_p * (i_size.xyz - 2. * b * (1. - abs(s)));
  }
  if (u_kind == 2) {
    float fold = i_col.a, side = sign(a_w.x), joint = abs(a_w.x);
    vec3 p = a_p;
    if (joint > .5) {
      float inner = i_size.w, outer = inner + i_pos.w;
      vec2 e = vec2(.08, .05);
      if (joint < 1.5) p.xy = vec2(side * (e.x + (abs(a_p.x) - .08) * cos(inner)), a_p.y + (abs(a_p.x) - .08) * sin(inner));
      else {
        float r = abs(a_p.x) - .47;
        p.xy = vec2(side * (e.x + .39 * cos(inner) + r * cos(outer)), .07 + .39 * sin(inner) + r * sin(outer));
      }
    }
    vec3 f = a_q;
    p = mix(f, p, fold);
    // Half-way the sheet bends upwards along its middle.
    p.y += sin(fold * 3.14159) * abs(f.x) * .55 * (1. - .35 * abs(f.x));
    return p * i_size.xyz;
  }
  return a_p * i_size.xyz;
}`;

const VS = `#version 300 es
precision highp float;
${SHAPE}
uniform mat4 u_shadow;
out vec3 v_w;
out vec3 v_l;
flat out vec4 v_col;
flat out vec2 v_e;
out vec4 v_s;
void main() {
  vec3 l = shape();
  vec3 w = turn(i_rot, l) + i_pos.xyz;
  v_w = w; v_l = l; v_col = i_col;
  v_e = vec2(u_kind == 2 ? 0. : i_pos.w, a_w.y);
  v_s = u_shadow * vec4(w, 1.);
  gl_Position = u_vp * vec4(w, 1.);
}`;

const DEPTH_VS = `#version 300 es
precision highp float;
${SHAPE}
void main() { gl_Position = u_vp * vec4(turn(i_rot, shape()) + i_pos.xyz, 1.); }`;

const FS = (taps) => `#version 300 es
precision highp float;
precision highp int;
precision highp sampler2DShadow;
in vec3 v_w;
in vec3 v_l;
flat in vec4 v_col;
flat in vec2 v_e;
in vec4 v_s;
uniform int u_kind;
uniform vec3 u_eye, u_sun, u_sunCol, u_sky, u_bounce, u_horizon, u_zenith, u_shade, u_backCol;
uniform vec4 u_fog;      // near, far, height of the haze, cove (1: decks look like the ground)
uniform vec4 u_pl[${LIGHTS}];
uniform vec3 u_pc[${LIGHTS}];
uniform sampler2DShadow u_map;
uniform vec2 u_texel;    // one shadow texel, shadow strength
out vec4 o;
float hash(vec2 p) { vec3 q = fract(vec3(p.xyx) * .1031); q += dot(q, q.yzx + 33.33); return fract((q.x + q.y) * q.z); }
float noise(vec2 p) {
  vec2 i = floor(p), f = fract(p); f = f * f * (3. - 2. * f);
  return mix(mix(hash(i), hash(i + vec2(1, 0)), f.x), mix(hash(i + vec2(0, 1)), hash(i + 1.), f.x), f.y);
}
float shadow(vec3 n) {
  vec3 s = v_s.xyz * .5 + .5;
  if (any(greaterThan(abs(v_s.xy), vec2(.995))) || s.z > 1.) return 1.;
  float z = s.z - .0012 - .002 * (1. - abs(dot(n, u_sun)));
  float r = 0.;
  ${taps === 9
    ? 'for (int x = -1; x <= 1; x++) for (int y = -1; y <= 1; y++) r += texture(u_map, vec3(s.xy + vec2(x, y) * u_texel.x * 1.7, z)); r /= 9.;'
    : 'r = (texture(u_map, vec3(s.xy + vec2(-.6, -.9) * u_texel.x, z)) + texture(u_map, vec3(s.xy + vec2(.9, -.5) * u_texel.x, z)) + texture(u_map, vec3(s.xy + vec2(.5, .9) * u_texel.x, z)) + texture(u_map, vec3(s.xy + vec2(-.9, .5) * u_texel.x, z))) * .25;'}
  vec2 e = smoothstep(vec2(.8), vec2(.99), abs(v_s.xy));
  return mix(r, 1., max(e.x, e.y));
}
void main() {
  vec3 n = normalize(cross(dFdx(v_w), dFdy(v_w)));
  vec3 view = u_eye - v_w;
  float dist = length(view);
  view /= dist;
  if (dot(n, view) < 0.) n = -n;
  vec3 base = v_col.rgb;
  bool sheet = u_kind == 2;
  // Cut edges of thick card are lighter than its face.
  if (u_kind == 0) base = mix(base, u_backCol, v_e.y * .62);
  if (sheet && (gl_FrontFacing == (v_e.y > .5))) base = u_backCol;
  float nl = dot(n, u_sun);
  float sh = mix(1., shadow(n), u_texel.y);
  float grain = 0.;
  float close = smoothstep(46., 12., dist);
  if (close > 0.) grain = (noise(v_l.xz * 34. + v_l.y * 21.) + noise(v_l.xy * 71.) - 1.) * .05 * close;
  base *= 1. + grain;
  vec3 amb = mix(u_bounce, u_sky, n.y * .5 + .5);
  // Card near the ground gets a little less of the sky.
  vec3 lit = amb + u_sunCol * max(nl, 0.) * sh;
  if (sheet) lit += u_sunCol * max(-nl, 0.) * .85 + amb * .5;
  vec3 pts = vec3(0.);
  for (int i = 0; i < ${LIGHTS}; i++) {
    vec3 d = u_pl[i].xyz - v_w;
    float r2 = dot(d, d), R = u_pl[i].w;
    if (R <= 0. || r2 > R * R) continue;
    float f = 1. - r2 / (R * R);
    pts += u_pc[i] * f * f * (.35 + .65 * max(dot(n, normalize(d)), 0.)) / (1. + r2 * 7. / (R * R));
  }
  vec3 col = base * (lit + pts);
  if (v_e.x < 0.) {
    // Decks and the ground: a photographer's cove, exactly as bright as the sky behind them.
    // Darker towards the viewer, like a room lit from the back.
    vec3 cove = u_horizon * mix(vec3(1.), u_shade, smoothstep(.04, .8, view.y) * .55) * mix(u_shade, vec3(1.), n.y > .5 ? sh : mix(1., .55, 1. - u_fog.w)) * (1. + grain) + u_horizon * pts * 1.4;
    col = mix(col, cove, v_e.x < -1.5 ? 1. : u_fog.w);
  } else col += base * v_e.x;
  float fog = smoothstep(u_fog.x, u_fog.y, dist);
  fog = max(fog, u_fog.z * smoothstep(6., -4., v_w.y) * smoothstep(u_fog.x * .6, u_fog.y, dist));
  vec3 far = mix(u_horizon, u_zenith, smoothstep(-.02, .3, -view.y));
  col = mix(col, far, fog);
  col = pow(max(col, 0.), vec3(1. / 2.2));
  o = vec4(col + (hash(gl_FragCoord.xy) - .5) / 255., 1.);
}`;

const SKY_VS = `#version 300 es
uniform vec4 u_ray; // tan of half the field of view (x, y), centre (x, y)
uniform mat3 u_basis;
out vec3 v_d;
void main() {
  vec2 p = vec2(gl_VertexID == 1 ? 3. : -1., gl_VertexID == 2 ? 3. : -1.);
  v_d = u_basis * vec3((p - u_ray.zw) * u_ray.xy, -1.);
  gl_Position = vec4(p, 1., 1.);
}`;
const SKY_FS = `#version 300 es
precision highp float;
in vec3 v_d;
uniform vec3 u_horizon, u_zenith, u_sun, u_halo;
uniform float u_stars;
out vec4 o;
float hash(vec3 p) { p = fract(p * .1031); p += dot(p, p.zyx + 31.32); return fract((p.x + p.y) * p.z); }
void main() {
  vec3 d = normalize(v_d);
  vec3 col = mix(u_horizon, u_zenith, smoothstep(-.02, .3, d.y));
  col += u_halo * pow(max(dot(d, u_sun), 0.), 12.);
  if (u_stars > 0. && d.y > 0.) {
    vec3 g = d * 90., c = floor(g), f = fract(g) - .5;
    float h = hash(c);
    col += u_stars * step(.985, h) * smoothstep(.16, .0, length(f)) * smoothstep(.02, .3, d.y) * vec3(.8, .85, 1.);
  }
  o = vec4(pow(col, vec3(1. / 2.2)) + (fract(sin(dot(gl_FragCoord.xy, vec2(12.9898, 78.233))) * 43758.5453) - .5) / 255., 1.);
}`;

const GLOW_VS = `#version 300 es
layout(location=0) in vec3 a_p;
layout(location=3) in vec4 i_pos;  // position, size
layout(location=4) in vec4 i_col;  // colour, how much it covers (0: adds light, 1: paints)
uniform mat4 u_vp;
uniform vec3 u_right, u_up;
out vec2 v_u;
flat out vec4 v_c;
void main() {
  v_u = a_p.xz; v_c = i_col;
  gl_Position = u_vp * vec4(i_pos.xyz + (u_right * a_p.x + u_up * a_p.z) * i_pos.w, 1.);
}`;
const GLOW_FS = `#version 300 es
precision highp float;
in vec2 v_u;
flat in vec4 v_c;
out vec4 o;
void main() {
  float r = length(v_u);
  if (r > 1.) discard;
  float a = pow(1. - r, 2.6);
  o = vec4(pow(v_c.rgb, vec3(1. / 2.2)) * a, a * v_c.a);
}`;

function program(gl, vs, fs) {
  const p = gl.createProgram();
  for (const [type, src] of [[gl.VERTEX_SHADER, vs], [gl.FRAGMENT_SHADER, fs]]) {
    const s = gl.createShader(type);
    gl.shaderSource(s, src);
    gl.compileShader(s);
    gl.attachShader(p, s);
  }
  gl.linkProgram(p);
  return p;
}

/** Links are checked late, so the browser may compile all programs at once. */
function finish(gl, p) {
  if (!gl.getProgramParameter(p, gl.LINK_STATUS)) {
    throw new Error(gl.getAttachedShaders(p).map((s) => gl.getShaderInfoLog(s)).join('').trim() || gl.getProgramInfoLog(p) || 'no context');
  }
  const u = {};
  for (let i = gl.getProgramParameter(p, gl.ACTIVE_UNIFORMS) - 1; i >= 0; i--) {
    const { name } = gl.getActiveUniform(p, i);
    u[name.replace('[0]', '')] = gl.getUniformLocation(p, name);
  }
  return { p, u };
}

export class Batch {
  constructor(engine, vertices, kind, max, { shadow = true } = {}) {
    const { gl } = engine;
    this.kind = kind;
    this.shadow = shadow;
    this.max = max;
    this.count = 0;
    this.vertices = vertices.length / 8;
    this.data = new Float32Array(max * FLOATS);
    this.vao = gl.createVertexArray();
    gl.bindVertexArray(this.vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, vertices, gl.STATIC_DRAW);
    [[0, 3, 0], [1, 3, 12], [2, 2, 24]].forEach(([at, n, offset]) => {
      gl.enableVertexAttribArray(at);
      gl.vertexAttribPointer(at, n, gl.FLOAT, false, 32, offset);
    });
    this.buffer = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, this.buffer);
    gl.bufferData(gl.ARRAY_BUFFER, this.data.byteLength, gl.DYNAMIC_DRAW);
    for (let i = 0; i < 4; i++) {
      gl.enableVertexAttribArray(3 + i);
      gl.vertexAttribPointer(3 + i, 4, gl.FLOAT, false, FLOATS * 4, i * 16);
      gl.vertexAttribDivisor(3 + i, 1);
    }
    gl.bindVertexArray(null);
  }

  /** Adds an instance for this frame. */
  add(x, y, z, q, sx, sy, sz, w, col, mix = 0, glow = 0) {
    if (this.count >= this.max) return;
    const d = this.data, o = this.count++ * FLOATS;
    d[o] = x; d[o + 1] = y; d[o + 2] = z; d[o + 3] = glow;
    d[o + 4] = q[0]; d[o + 5] = q[1]; d[o + 6] = q[2]; d[o + 7] = q[3];
    d[o + 8] = sx; d[o + 9] = sy; d[o + 10] = sz; d[o + 11] = w;
    d[o + 12] = col[0]; d[o + 13] = col[1]; d[o + 14] = col[2]; d[o + 15] = mix;
  }
}

export class Engine {
  constructor(canvas) {
    const gl = canvas.getContext('webgl2', { antialias: true, alpha: false, powerPreference: 'high-performance', stencil: false });
    if (!gl) throw new Error('WebGL2 is not available');
    this.gl = gl;
    this.canvas = canvas;
    this.batches = [];
    this.taps = 0;
    this.stats = { calls: 0, triangles: 0 };
    this.depth = program(gl, DEPTH_VS, '#version 300 es\nprecision lowp float;\nvoid main() {}');
    this.sky = program(gl, SKY_VS, SKY_FS);
    this.glow = program(gl, GLOW_VS, GLOW_FS);
    this.lit = {};
    this.shadowVP = new Float32Array(16);
    this.tmpA = new Float32Array(16);
    this.tmpB = new Float32Array(16);
    this.empty = gl.createVertexArray();
    this.map = gl.createTexture();
    this.fbo = gl.createFramebuffer();
    this.glows = this.glowBatch(48);
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LEQUAL);
  }

  glowBatch(max) {
    const { gl } = this;
    const b = { data: new Float32Array(max * 8), count: 0, max, vao: gl.createVertexArray(), buffer: gl.createBuffer() };
    gl.bindVertexArray(b.vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, 0, -1, 1, 0, -1, 1, 0, 1, -1, 0, -1, 1, 0, 1, -1, 0, 1]), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 12, 0);
    gl.bindBuffer(gl.ARRAY_BUFFER, b.buffer);
    gl.bufferData(gl.ARRAY_BUFFER, b.data.byteLength, gl.DYNAMIC_DRAW);
    for (let i = 0; i < 2; i++) {
      gl.enableVertexAttribArray(3 + i);
      gl.vertexAttribPointer(3 + i, 4, gl.FLOAT, false, 32, i * 16);
      gl.vertexAttribDivisor(3 + i, 1);
    }
    gl.bindVertexArray(null);
    return b;
  }

  addGlow(x, y, z, size, col, power, cover) {
    const b = this.glows;
    if (b.count >= b.max || power <= 0.003) return;
    b.data.set([x, y, z, size, col[0] * power, col[1] * power, col[2] * power, cover], b.count++ * 8);
  }

  batch(...args) {
    const b = new Batch(this, ...args);
    this.batches.push(b);
    return b;
  }

  /** Whether the browser is done compiling: asking earlier would block the page. */
  ready() {
    const { gl } = this;
    this.parallel ??= gl.getExtension('KHR_parallel_shader_compile') ?? 0;
    this.lit[this.taps] ??= program(gl, VS, FS(this.taps));
    const all = [this.depth, this.sky, this.glow, this.lit[this.taps]];
    return !this.parallel || all.every((p) => p.p || gl.getProgramParameter(p, this.parallel.COMPLETION_STATUS_KHR));
  }

  quality({ shadow, taps }) {
    const { gl } = this;
    if (shadow !== this.shadowSize) {
      this.shadowSize = shadow;
      gl.bindTexture(gl.TEXTURE_2D, this.map);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.DEPTH_COMPONENT24, shadow, shadow, 0, gl.DEPTH_COMPONENT, gl.UNSIGNED_INT, null);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_MODE, gl.COMPARE_REF_TO_TEXTURE);
      gl.bindFramebuffer(gl.FRAMEBUFFER, this.fbo);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, this.map, 0);
      gl.drawBuffers([gl.NONE]);
      gl.readBuffer(gl.NONE);
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    }
    this.taps = taps;
  }

  resize(w, h) {
    if (this.canvas.width === w && this.canvas.height === h) return;
    this.canvas.width = w;
    this.canvas.height = h;
  }

  use(name) {
    const holder = name === 'lit' ? this.lit : this;
    const key = name === 'lit' ? this.taps : name;
    if (name === 'lit') holder[key] ??= program(this.gl, VS, FS(this.taps));
    if (!holder[key].u) holder[key] = finish(this.gl, holder[key]);
    this.gl.useProgram(holder[key].p);
    return holder[key].u;
  }

  /** `v`: camera and light of this frame, see `frame()` in story.js. */
  render(v) {
    const { gl, stats } = this;
    stats.calls = stats.triangles = 0;
    for (const b of this.batches) {
      if (!b.count) continue;
      gl.bindBuffer(gl.ARRAY_BUFFER, b.buffer);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, b.data, 0, b.count * FLOATS);
    }

    // The sun's view: a square around what the camera looks at, moved in whole texels so edges stay calm.
    const [sx, sy, sz] = v.sun, r = v.focus[3], texel = (2 * r) / this.shadowSize;
    const view = lookAt(this.tmpA, v.focus[0] + sx * 150, v.focus[1] + sy * 150, v.focus[2] + sz * 150, v.focus[0], v.focus[1], v.focus[2]);
    view[12] = Math.round(view[12] / texel) * texel;
    view[13] = Math.round(view[13] / texel) * texel;
    mul(this.shadowVP, ortho(this.tmpB, r, 1, 320), view);
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.fbo);
    gl.viewport(0, 0, this.shadowSize, this.shadowSize);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    gl.enable(gl.POLYGON_OFFSET_FILL);
    gl.polygonOffset(1.5, 2);
    const du = this.use('depth');
    gl.uniformMatrix4fv(du.u_vp, false, this.shadowVP);
    for (const b of this.batches) if (b.shadow) this.draw(b, du);
    gl.disable(gl.POLYGON_OFFSET_FILL);

    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.clear(gl.DEPTH_BUFFER_BIT);

    const u = this.use('lit');
    gl.uniformMatrix4fv(u.u_vp, false, v.vp);
    gl.uniformMatrix4fv(u.u_shadow, false, this.shadowVP);
    gl.uniform3fv(u.u_eye, v.eye);
    gl.uniform3fv(u.u_sun, v.sun);
    gl.uniform3fv(u.u_sunCol, v.sunCol);
    gl.uniform3fv(u.u_sky, v.sky);
    gl.uniform3fv(u.u_bounce, v.bounce);
    gl.uniform3fv(u.u_horizon, v.horizon);
    gl.uniform3fv(u.u_zenith, v.zenith);
    gl.uniform3fv(u.u_shade, v.shade);
    gl.uniform3fv(u.u_backCol, v.back);
    gl.uniform4fv(u.u_fog, v.fog);
    gl.uniform4fv(u.u_pl, v.lights);
    gl.uniform3fv(u.u_pc, v.lightCols);
    gl.uniform2f(u.u_texel, 1 / this.shadowSize, v.shadow);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.map);
    gl.uniform1i(u.u_map, 0);
    for (const b of this.batches) this.draw(b, u);

    const su = this.use('sky');
    gl.uniform4fv(su.u_ray, v.ray);
    gl.uniformMatrix3fv(su.u_basis, false, v.basis);
    gl.uniform3fv(su.u_horizon, v.horizon);
    gl.uniform3fv(su.u_zenith, v.zenith);
    gl.uniform3fv(su.u_sun, v.sun);
    gl.uniform3fv(su.u_halo, v.halo);
    gl.uniform1f(su.u_stars, v.stars);
    gl.bindVertexArray(this.empty);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    stats.calls++;

    const g = this.glows;
    if (g.count) {
      const gu = this.use('glow');
      gl.uniformMatrix4fv(gu.u_vp, false, v.vp);
      gl.uniform3f(gu.u_right, v.basis[0], v.basis[1], v.basis[2]);
      gl.uniform3f(gu.u_up, v.basis[3], v.basis[4], v.basis[5]);
      gl.bindBuffer(gl.ARRAY_BUFFER, g.buffer);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, g.data, 0, g.count * 8);
      gl.enable(gl.BLEND);
      gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      gl.depthMask(false);
      gl.bindVertexArray(g.vao);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, g.count);
      gl.depthMask(true);
      gl.disable(gl.BLEND);
      stats.calls++;
      stats.triangles += g.count * 2;
    }
    gl.bindVertexArray(null);
    for (const b of this.batches) b.count = 0;
    g.count = 0;
  }

  draw(b, u) {
    if (!b.count) return;
    const { gl } = this;
    gl.uniform1i(u.u_kind, b.kind);
    gl.bindVertexArray(b.vao);
    gl.drawArraysInstanced(gl.TRIANGLES, 0, b.vertices, b.count);
    this.stats.calls++;
    this.stats.triangles += (b.vertices / 3) * b.count;
  }
}
