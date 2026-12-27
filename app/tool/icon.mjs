// Draws the launcher icon and the Play Store icon: `node tool/icon.mjs` (about ten seconds).
// A small 3D scene (a house standing on a phone) drawn flat: every face gets one of four hand-picked
// shades, and objects get an ink outline. It fills Android's 108dp adaptive-icon canvas. A launcher shows
// only the middle 72 units, usually as a circle, so everything that matters stays inside that. The themed
// icon (Android 13, one colour) is the same drawing with its dark parts cut out.
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
import { fileURLToPath } from 'node:url';

const N = 108, VISIBLE = 72, SAFE_RADIUS = 33;
const SCALE = 12, SIZE = N * SCALE, OUTLINE = 0.95;    // SCALE is pixels per unit, before shrinking to each icon's size
const RES = fileURLToPath(new URL('../android/app/src/main/res/', import.meta.url));

const { abs, max, min, sin, cos, hypot, floor, PI } = Math;
const norm = (a) => { const l = hypot(...a); return a.map((v) => v / l); };
const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const along = (p, d, t) => [p[0] + d[0] * t, p[1] + d[1] * t, p[2] + d[2] * t];
const clamp = (v, a = 0, b = 1) => max(a, min(b, v));

// ---- colours: the app's charcoal, off-white and terracotta. [facing up, facing the sun, facing away, in shadow] ----
const TOP = 0, SUNNY = 1, SHADED = 2, SHADOW = 3;
const C = Object.fromEntries(Object.entries({
  background: ['#343842', '#343842', '#1f2127', '#22252c'],    // the first is ic_launcher_background in colors.xml
  ink: ['#15161b', '#15161b', '#15161b', '#15161b'],
  metal: ['#c9ccd4', '#aeb3bf', '#868c9b', '#767c8b'],
  bezel: ['#2e313a', '#2a2d35', '#1f2127', '#1c1e23'],
  screen: ['#f6f2ea', '#f6f2ea', '#c4bdb6', '#c4bdb6'],
  wall: ['#f6f2ea', '#ebe7df', '#bdb6b0', '#a39ca0'],
  roof: ['#e27a4c', '#d3683c', '#a64a2b', '#8f3f28'],
  roofGap: ['#bb5632', '#b04f2d', '#873a24', '#743222'],
  terracotta: ['#e8a582', '#d6926f', '#a9654a', '#94553f'],
  grey: ['#dcd6cc', '#dcd6cc', '#b0a9a4', '#a09a9a'],
  slate: ['#5f6576', '#4d5261', '#2e313a', '#2a2d35'],
  charcoal: ['#4d5261', '#3f4350', '#23262d', '#1f2127'],
}).map(([name, shades]) => [name, shades.map((hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)))]));

// ---- the scene: x across the phone, y up, z down the phone towards its bottom edge ----
const PHONE = { w: 2.75, d: 5.25, h: 0.68, round: 1, bezel: 0.24 };    // half width, half length, thickness
const HOUSE = { w: 1.4, d: 1.45, h: 1.35, ridge: 2.65, z: 3 };         // half width, half depth, wall height, ridge height
const EAVES = 0.34, ROOF = 0.36;                                         // how far the roof sticks out, and its thickness
const FLOOR = PHONE.h + 0.02;                                            // what the house stands on
const pitch = Math.atan((HOUSE.ridge - HOUSE.h) / HOUSE.w), ps = sin(pitch), pc = cos(pitch);
const CUT_OUT = new Set(['background', 'ink', 'bezel', 'charcoal', 'slate', 'terracotta', 'grey']);    // see-through in the themed icon
const APPS = [['roof', 'terracotta', 'slate'], ['terracotta', 'grey', 'roof'], ['slate', 'roof', 'terracotta']];

// Seen from above with no perspective, turned so that the top of the phone points up and to the right.
const TURN = 34 * PI / 180, TILT = 48 * PI / 180, SUN = norm([-0.6, 1.45, 0.55]);
const right = [cos(TURN), 0, -sin(TURN)];
const up = [-sin(TURN) * sin(TILT), cos(TILT), -cos(TURN) * sin(TILT)];
const forward = [-sin(TURN) * cos(TILT), -sin(TILT), -cos(TURN) * cos(TILT)];

// ---- how far a point is from the nearest object, and which one that is ----
function box(x, y, z, a, b, c) {
  const X = abs(x) - a, Y = abs(y) - b, Z = abs(z) - c;
  return hypot(max(X, 0), max(Y, 0), max(Z, 0)) + min(max(X, Y, Z), 0);
}
/** A rectangle with rounded corners, seen from above. */
function rounded(x, z, a, b, round) {
  const X = abs(x) - a + round, Z = abs(z) - b + round;
  return hypot(max(X, 0), max(Z, 0)) + min(max(X, Z), 0) - round;
}
const downRoof = (x, y) => abs(x) * pc - (y - FLOOR - HOUSE.ridge) * ps;
let nearest, object;
const add = (d, name) => { if (d < nearest) { nearest = d; object = name; } };
function distance(x, y, z) {
  nearest = 99;
  add(y, 'background');
  const edge = rounded(x, z, PHONE.w, PHONE.d, PHONE.round), face = abs(y - PHONE.h / 2) - PHONE.h / 2;
  add(min(max(edge, face), 0) + hypot(max(edge, 0), max(face, 0)), 'phone');
  const hy = y - FLOOR, hz = abs(z - HOUSE.z), over = abs(x) * ps + (hy - HOUSE.ridge) * pc;
  add(max(abs(x) - HOUSE.w, hz - HOUSE.d, -hy, over), 'house');
  add(max(abs(over - ROOF / 2) - ROOF / 2, downRoof(x, y) - HOUSE.w / pc - EAVES, hz - HOUSE.d - EAVES), 'roof');
  add(box(x + 0.85, hy - 3.05, z - HOUSE.z + 0.85, 0.34, 0.75, 0.34), 'chimney');
  return nearest;
}

// ---- what each object is made of ----
function phoneScreen(x, z) {
  const inside = (cx, cz, a, b, round) => rounded(x - cx, z - cz, a, b, round) < 0;
  if (!inside(0, 0, PHONE.w - PHONE.bezel, PHONE.d - PHONE.bezel, 0.78)) return 'bezel';
  const bar = 0.78 - PHONE.d;    // the status bar: the time, the camera hole, the signal and the battery
  if (hypot(x, z - bar) < 0.23) return 'ink';
  if (inside(-1.62, bar, 0.42, 0.12, 0.05) || hypot(x - 1.22, z - bar) < 0.14 || inside(1.78, bar, 0.26, 0.14, 0.06)) return 'charcoal';
  for (let row = 0; row < 3; row++) for (let i = 0; i < 3; i++) {
    if (inside((i - 1) * 1.5, -3.2 + row * 1.24, 0.5, 0.5, 0.18)) return APPS[row][i];
  }
  return 'screen';
}
function material(name, [x, y, z], n) {
  if (name === 'phone') {
    if (n[1] > 0.2) return phoneScreen(x, z);
    const button = abs(z + 2.9) < 0.42 || abs(z + 1.1) < 0.85;
    return n[0] > 0.8 && abs(y - PHONE.h / 2) < 0.17 && button ? 'charcoal' : 'metal';
  }
  if (name === 'roof') {
    if (n[2] > 0.7 || n[1] < 0.2) return 'wall';    // its white edge
    const along = (downRoof(x, y) + 0.1) / 0.95;
    return along - floor(along) < 0.26 ? 'roofGap' : 'roof';
  }
  if (name === 'house') {
    const hy = y - FLOOR;
    if (n[2] < 0.7 || abs(x) > HOUSE.w * 0.66 || hy > 1.34) return 'wall';
    return hy % 0.46 < 0.15 ? 'charcoal' : 'slate';    // the garage door
  }
  return name === 'chimney' ? 'wall' : name;
}

// ---- rays ----
/** How far a ray goes before it hits something, or -1. */
function hit(from, dir, far) {
  for (let i = 0, t = 0.05; i < 220 && t < far; i++) {
    const d = distance(...along(from, dir, t));
    if (d < 0.003) return t;
    t += d * 0.9;
  }
  return -1;
}
function normalAt(p) {
  return norm([0, 1, 2].map((i) => {
    const a = [...p], b = [...p];
    a[i] += 0.004; b[i] -= 0.004;
    return distance(...a) - distance(...b);
  }));
}
/** Centres the scene on the canvas and scales it to the safe circle: canvas x, y to where that ray starts. */
function camera() {
  const { w, d, h, ridge, z } = HOUSE, corners = [];
  for (const a of [-1, 1]) for (const b of [-1, 1]) {
    corners.push([a * (PHONE.w - 0.3), PHONE.h / 2, b * (PHONE.d - 0.3)], [a * (w + 0.3), FLOOR + h - 0.2, z + b * (d + EAVES)], [0, FLOOR + ridge + ROOF, z + b * (d + EAVES)]);
  }
  const xs = corners.map((p) => dot(p, right)), ys = corners.map((p) => dot(p, up));
  const cx = (min(...xs) + max(...xs)) / 2, cy = (min(...ys) + max(...ys)) / 2;
  const scale = SAFE_RADIUS / max(...xs.map((x, i) => hypot(x - cx, ys[i] - cy)));
  return (x, y) => {
    const u = cx + (x - N / 2) / scale, v = cy - (y - N / 2) / scale;
    return [0, 1, 2].map((i) => right[i] * u + up[i] * v - forward[i] * 30);
  };
}
function look(from) {
  const p = along(from, forward, hit(from, forward, 90));
  distance(...p);
  const name = object, n = normalAt(p), sun = dot(n, SUN);
  const shadow = sun > 0.02 && hit(along(p, n, 0.07), SUN, 40) > 0;
  const shade = shadow ? SHADOW : n[1] > 0.93 ? TOP : sun > (n[1] > 0.4 ? 0.5 : 0.02) ? SUNNY : SHADED;
  const made = material(name, p, n);
  return { name, colour: C[made][shade], solid: !CUT_OUT.has(made) && !(name === 'phone' && made === 'roof') };
}

/** The whole canvas in RGB, and the themed icon's shape in white on black. Where two objects meet, the outline is drawn on whichever is further down this list. */
const LAYERS = ['chimney', 'roof', 'house', 'phone', 'background'];
function draw() {
  const start = camera(), layer = new Uint8Array(SIZE * SIZE), picture = Buffer.alloc(SIZE * SIZE * 3), shape = Buffer.alloc(SIZE * SIZE * 3);
  for (let y = 0; y < SIZE; y++) for (let x = 0; x < SIZE; x++) {
    const { name, colour, solid } = look(start((x + 0.5) / SCALE, (y + 0.5) / SCALE));
    layer[y * SIZE + x] = LAYERS.indexOf(name);
    picture.set(colour, (y * SIZE + x) * 3);
    if (solid) shape.fill(255, (y * SIZE + x) * 3, (y * SIZE + x + 1) * 3);
  }
  const reach = OUTLINE * SCALE, near = [];
  for (let j = -floor(reach); j <= reach; j++) for (let i = -floor(reach); i <= reach; i++) if (hypot(i, j) <= reach) near.push([i, j]);
  for (let y = 0; y < SIZE; y++) for (let x = 0; x < SIZE; x++) {
    const own = layer[y * SIZE + x];
    if (own && near.some(([i, j]) => x + i >= 0 && y + j >= 0 && x + i < SIZE && y + j < SIZE && layer[(y + j) * SIZE + x + i] < own)) {
      picture.set(C.ink[0], (y * SIZE + x) * 3);
      shape.fill(0, (y * SIZE + x) * 3, (y * SIZE + x + 1) * 3);
    }
  }
  return { picture, shape };
}

// ---- finishing ----
/** The square of `span` units in the middle of the canvas, at `size` pixels: RGBA, cut to a circle if `round`. */
function shot(picture, span, size, round = false) {
  const out = Buffer.alloc(size * size * 4), k = span * SCALE / size, start = (N - span) / 2 * SCALE;
  for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) {
    const sum = [0, 0, 0], x0 = start + x * k, y0 = start + y * k, x1 = x0 + k, y1 = y0 + k;
    for (let j = floor(y0); j < y1 - 1e-9; j++) for (let i = floor(x0); i < x1 - 1e-9; i++) {
      const w = (min(i + 1, x1) - max(i, x0)) * (min(j + 1, y1) - max(j, y0)) / (k * k);
      for (let c = 0; c < 3; c++) sum[c] += picture[(j * SIZE + i) * 3 + c] * w;
    }
    const alpha = round ? clamp(size / 2 - hypot(x + 0.5 - size / 2, y + 0.5 - size / 2) + 0.5) : 1;
    out.set([...sum.map(Math.round), Math.round(alpha * 255)], (y * size + x) * 4);
  }
  return out;
}
/** White, and as see-through as the shape is dark. */
function themed(rgba) {
  for (let i = 0; i < rgba.length; i += 4) rgba.set([255, 255, 255, rgba[i]], i);
  return rgba;
}
function crc32(bytes) {
  let c = ~0;
  for (const b of bytes) { c ^= b; for (let k = 0; k < 8; k++) c = c & 1 ? (c >>> 1) ^ 0xedb88320 : c >>> 1; }
  return ~c >>> 0;
}
function save(file, size, rgba) {
  const row = size * 4, raw = Buffer.alloc((row + 1) * size), head = Buffer.alloc(13);
  for (let y = 0; y < size; y++) rgba.copy(raw, y * (row + 1) + 1, y * row, (y + 1) * row);
  head.writeUInt32BE(size, 0); head.writeUInt32BE(size, 4); head[8] = 8; head[9] = 6;    // 8-bit RGBA
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type), data]), out = Buffer.alloc(body.length + 8);
    out.writeUInt32BE(data.length, 0); body.copy(out, 4); out.writeUInt32BE(crc32(body), body.length + 4);
    return out;
  };
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, Buffer.concat([Buffer.from('\x89PNG\r\n\x1a\n', 'latin1'), chunk('IHDR', head), chunk('IDAT', zlib.deflateSync(raw, { level: 9 })), chunk('IEND', Buffer.alloc(0))]));
}

const { picture, shape } = draw();
for (const [name, density] of Object.entries({ mdpi: 1, hdpi: 1.5, xhdpi: 2, xxhdpi: 3, xxxhdpi: 4 })) {
  save(`${RES}drawable-${name}/ic_launcher_foreground.png`, N * density, shot(picture, N, N * density));
  save(`${RES}drawable-${name}/ic_launcher_monochrome.png`, N * density, themed(shot(shape, N, N * density)));
  save(`${RES}mipmap-${name}/ic_launcher.png`, 48 * density, shot(picture, VISIBLE, 48 * density, true));    // Android 7, which has no adaptive icons
}
save(fileURLToPath(new URL('play-store-icon.png', import.meta.url)), 512, shot(picture, VISIBLE, 512));    // uploaded by hand in the Play Console
