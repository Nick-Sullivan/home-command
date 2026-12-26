// Draws the launcher icon and the Play Store icon: `node tool/icon.mjs` (under half a minute).
// One small 3D scene (a lit house standing on a hub, at night) is ray-marched onto Android's 108dp
// adaptive-icon canvas. A launcher shows only the middle 72 units, usually as a circle, so everything
// that matters stays inside that. The themed (one-colour) icon is drawn by hand from the same corners:
// android/app/src/main/res/drawable/ic_launcher_monochrome.xml.
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
import { fileURLToPath } from 'node:url';
import { Worker, isMainThread, workerData } from 'node:worker_threads';

const N = 108, VISIBLE = 72;
const SCALE = 8, SIZE = N * SCALE, SAMPLES = 2, WORKERS = 4;
const RES = fileURLToPath(new URL('../android/app/src/main/res/', import.meta.url));

const { abs, max, min, sin, cos, exp, hypot, floor } = Math;
const linear = (hex) => [1, 3, 5].map((i) => (parseInt(hex.slice(i, i + 2), 16) / 255) ** 2.2);
const norm = (a) => { const l = hypot(...a); return a.map((v) => v / l); };
const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
const mix = (a, b, t) => a.map((v, i) => v + (b[i] - v) * t);
const clamp = (v, a = 0, b = 1) => max(a, min(b, v));
const times = (a, k) => a.map((v) => v * k);

// ---- colours ----
const C = Object.fromEntries(Object.entries({
  wall: '#efe6d8', trim: '#fff8ec', roof: '#c8643f', roofGap: '#a94e33', chimney: '#9c5a48',
  door: '#8a93a8', doorGap: '#3a3e4b', glow: '#ffb03c', hot: '#ffd880',
  grass: '#4c9670', bush: '#3c8a60', drive: '#a89a9c',
  hub: '#5a6076', strip: '#ff8a50', ready: '#7be0a0', busy: '#ffc35a',
  floor: '#2c2a4c', moon: '#fff0cf', star: '#fff9ee',
}).map(([name, hex]) => [name, linear(hex)]));
const SKY = [[0, '#121634'], [0.45, '#27295a'], [0.8, '#54407e'], [1, '#8a5488']].map(([at, hex]) => [at, linear(hex)]);
const STARS = [[33, 28, 0.7], [76, 30, 0.9], [83, 41, 0.6], [45, 21, 0.6], [62, 22, 0.7], [25, 37, 0.6]]; // x, y, size on the canvas
const MOON = { x: 35, y: 32, r: 5.5, biteX: 37.6, biteY: 30.4, biteR: 4.6 };

// ---- the scene: x right, y up, z towards the camera, turned so two sides show ----
const TURN = -0.62, turnCos = cos(TURN), turnSin = sin(TURN);
const toScene = (x, z) => [x * turnCos - z * turnSin, x * turnSin + z * turnCos];
const toWorld = (x, y, z) => [x * turnCos + z * turnSin, y, -x * turnSin + z * turnCos];
const HUB = { x: 3.9, y: 0.78, z: 3.75 }, LAWN = 2.01, BACK = -9;    // half sizes; the lawn's height; where the floor ends
const SMALL = 0.9, HOUSE_Z = -0.55;                                    // the house's scale and place on the lawn
const W = 2.7, D = 2.9, H = 2.9, RIDGE = 5.3;                          // half width, half depth, wall height, ridge height
const pitch = Math.atan((RIDGE - H) / W), ps = sin(pitch), pc = cos(pitch), SLOPE = W / pc + 0.62;
const DOOR = 1.75, DRIVE = 1.84 * SMALL;

const EYE = [0, 15, 34], TARGET = [0, 3.1, 0], FOCAL = 192;
const forward = norm(TARGET.map((v, i) => v - EYE[i])), right = norm(cross(forward, [0, 1, 0])), up = cross(right, forward);

const MOONLIGHT = norm([-0.7, 0.95, 0.7]), MOONLIGHT_COLOUR = times(linear('#a9b4ff'), 0.8), AMBIENT = times(linear('#6f78d0'), 0.55);
const LAMPS = [
  { at: toWorld(0, LAWN + 1.1 * SMALL, (D - 0.7) * SMALL + HOUSE_Z), colour: C.glow, power: 14.58, shadows: true },    // in the garage
  { at: toWorld(0, 0.4, HUB.z + 1.5), colour: C.strip, power: 7.2 },    // the hub's strip, on the floor
  { at: toWorld(HUB.x + 1.5, 0.4, 0), colour: C.strip, power: 7.2 },
];

// ---- how far a point is from the nearest object, and which one that is ----
function box(x, y, z, a, b, c, round = 0) {
  const X = abs(x) - a + round, Y = abs(y) - b + round, Z = abs(z) - c + round;
  return hypot(max(X, 0), max(Y, 0), max(Z, 0)) + min(max(X, Y, Z), 0) - round;
}
let nearest, object;
const add = (d, name) => { if (d < nearest) { nearest = d; object = name; } };
function house(x, y, z) {
  const outside = box(x, y - 3.1, z, 3.6, 3.4, 3.7);
  if (outside > 1.2) return add((outside + 0.4) * SMALL, 'wall');    // far away: no need for the details
  const over = abs(x) * ps + (y - RIDGE) * pc, down = abs(x) * pc - (y - RIDGE) * ps;    // above, and along, the roof's slope
  const garage = box(x, y - 0.95, z - D, DOOR, 1.3, 1.6);
  add(max(abs(x) - W, abs(z) - D, -y, over, -garage) * SMALL, 'wall');
  add(max(abs(over - 0.2) - 0.2, down - SLOPE, abs(z) - D - 0.4) * SMALL, 'roof');
  add(box(x, y - 1.75, z - D + 0.25, DOOR, 0.52, 0.08) * SMALL, 'door');
  add(max(box(x, y - 0.95, z - D - 0.02, 1.98, 1.52, 0.1), -box(x, y - 0.95, z - D, DOOR, 1.3, 1)) * SMALL, 'trim');
  add(box(x - 1.45, y - 4.9, z + 1.3, 0.48, 1.1, 0.48) * SMALL, 'chimney');
  add(box(x - 1.45, y - 6, z + 1.3, 0.62, 0.16, 0.62) * SMALL, 'trim');
}
function distance(x, y, z) {
  nearest = 99;
  const [a, b] = toScene(x, z);
  house(a / SMALL, (y - LAWN) / SMALL, (b - HOUSE_Z) / SMALL);
  add(box(a, y - 0.15 - HUB.y, b, HUB.x, HUB.y, HUB.z, 0.5), 'hub');
  add(box(a, y - LAWN + 0.2, b, HUB.x - 0.32, 0.24, HUB.z - 0.32, 0.2), 'lawn');
  add(hypot(a - 2.9, y - LAWN - 0.38, b - 2.35) - 0.66, 'bush');
  add(z > BACK ? y : hypot(max(y, 0), z - BACK), 'floor');
  return nearest;
}

// ---- what each object is made of: { colour, shines } ----
const matte = (colour) => ({ colour }), shining = (colour, k) => ({ colour: times(colour, k), shines: true });
function pane(u, v, w, h) {
  const U = abs(u), V = abs(v);
  if (U > w + 0.17 || V > h + 0.17) return null;
  return U > w || V > h || U < 0.07 || V < 0.07 ? matte(C.trim) : shining(mix(C.hot, C.glow, clamp(0.5 - v / h * 0.5)), 1.25);
}
function material(name, p, n) {
  const [a, b] = toScene(p[0], p[2]), [side, front] = toScene(n[0], n[2]), y = p[1];
  if (name === 'lawn') return matte(abs(a) < DRIVE && b > 0 ? C.drive : C.grass);
  if (name === 'hub') {
    if (abs(y - 0.4776) < 0.17 && n[1] < 0.6) return shining(C.strip, 1.5);
    if (b > 1) for (const [at, colour] of [[-2.5, C.ready], [-1.8, C.ready], [-1.1, C.busy]]) if (hypot(a - at, y - 1.1484) < 0.22) return shining(colour, 1.2);
    return matte(C.hub);
  }
  const x = a / SMALL, hy = (y - LAWN) / SMALL, z = (b - HOUSE_Z) / SMALL;    // in the house's own measurements
  if (name === 'wall') {
    if (z < D - 0.05 && z > D - 1.65 && abs(x) < DOOR + 0.01 && hy < 2.26) return shining(mix(C.glow, C.hot, clamp(hy / 1.4)), 1.15);
    return (front > 0.7 ? pane(x, hy - 3.65, 0.52, 0.52) : abs(side) > 0.7 ? pane(abs(z) - 1.35, hy - 1.65, 0.62, 0.68) : null) || matte(C.wall);
  }
  if (name === 'roof') {
    if (abs(front) > 0.7 || n[1] < 0.1) return matte(C.trim);
    const row = (abs(x) * pc - (hy - RIDGE) * ps) / 0.72;
    return matte(row - floor(row) < 0.16 ? C.roofGap : C.roof);
  }
  if (name === 'door') return matte(((hy - 1.23) / 0.35) % 1 < 0.16 ? C.doorGap : C.door);
  return matte(C[name]);
}
function sky(x, y) {
  const fromMoon = hypot(x - MOON.x, y - MOON.y);
  if (fromMoon < MOON.r && hypot(x - MOON.biteX, y - MOON.biteY) > MOON.biteR) return C.moon;
  if (fromMoon > 8 && STARS.some(([a, b, r]) => abs(x - a) + abs(y - b) < r)) return C.star;
  const t = clamp((y - 14) / 40), i = SKY.findIndex(([at], k) => k === SKY.length - 2 || t <= SKY[k + 1][0]);
  return mix(SKY[i][1], SKY[i + 1][1], (t - SKY[i][0]) / (SKY[i + 1][0] - SKY[i][0]));
}

// ---- rays ----
const along = (p, d, t) => [p[0] + d[0] * t, p[1] + d[1] * t, p[2] + d[2] * t];
/** How far a ray goes before it hits something, or -1. */
function hit(from, dir, far) {
  for (let i = 0, t = 0.04; i < 150 && t < far; i++) {
    const d = distance(...along(from, dir, t));
    if (d < 0.004) return t;
    t += d * 0.88;
  }
  return -1;
}
/** How much light gets through, 0 to 1. A higher `sharp` gives harder shadows. */
function through(from, dir, far, sharp) {
  let light = 1;
  for (let i = 0, t = 0.04; i < 150 && t < far; i++) {
    const d = distance(...along(from, dir, t));
    if (d < 0.004) return 0;
    light = min(light, sharp * d / t);
    t += d * 0.88;
  }
  return clamp(light);
}
function normalAt(p) {
  return norm([0, 1, 2].map((i) => {
    const a = [...p], b = [...p];
    a[i] += 0.01; b[i] -= 0.01;
    return distance(...a) - distance(...b);
  }));
}
function lightAt(p, n) {
  const from = along(p, n, 0.05), facing = max(0, dot(n, MOONLIGHT)), moon = facing && facing * through(from, MOONLIGHT, 30, 14);
  let open = 1;    // corners and creases get less light from the sky
  for (const h of [0.2, 0.5, 1]) open -= (h - distance(...along(p, n, h))) / h * 0.27;
  const sum = [0, 1, 2].map((i) => MOONLIGHT_COLOUR[i] * moon + AMBIENT[i] * (0.75 + 0.35 * n[1]) * clamp(open));
  for (const lamp of LAMPS) {
    const to = lamp.at.map((v, i) => v - p[i]), far = hypot(...to), dir = times(to, 1 / far);
    let k = lamp.power * clamp(dot(n, dir) * 0.8 + 0.2) / (1 + far * far * 1.1);
    if (k < 0.01) continue;
    if (lamp.shadows) k *= through(from, dir, far - 0.1, 10);
    for (let i = 0; i < 3; i++) sum[i] += lamp.colour[i] * k;
  }
  return sum;
}
function look(x, y) {
  const dir = norm(forward.map((v, i) => v + right[i] * (x - N / 2) / FOCAL - up[i] * (y - N / 2) / FOCAL)), t = hit(EYE, dir, 80);
  if (t < 0) return { colour: sky(x, y) };
  const p = along(EYE, dir, t);
  distance(...p);
  const name = object, n = normalAt(p), m = material(name, p, n);
  if (m.shines) return m;
  const light = lightAt(p, n), edge = name === 'floor' ? 0 : (1 - max(0, -dot(n, dir))) ** 3 * 0.132;
  return { colour: m.colour.map((v, i) => v * light[i] + edge * [1, 0.55, 0.45][i]) };
}

/** Draws every WORKERS-th row, starting at `first`: the picture, and only what shines in it. */
function drawRows(first, picture, shine) {
  for (let y = first; y < SIZE; y += WORKERS) for (let x = 0; x < SIZE; x++) {
    const at = (y * SIZE + x) * 3;
    for (let j = 0; j < SAMPLES; j++) for (let i = 0; i < SAMPLES; i++) {
      const { colour, shines } = look((x + (i + 0.5) / SAMPLES) / SCALE, (y + (j + 0.5) / SAMPLES) / SCALE);
      for (let k = 0; k < 3; k++) {
        const v = min(colour[k], 1.6) / SAMPLES ** 2;
        picture[at + k] += v;
        if (shines) shine[at + k] += v;
      }
    }
  }
}

// ---- finishing ----
function blur(from, spread) {
  const reach = Math.ceil(spread * 2.5), weights = Array.from({ length: reach * 2 + 1 }, (_, i) => exp(-((i - reach) ** 2) / 2 / spread ** 2));
  const total = weights.reduce((a, b) => a + b);
  for (const [dx, dy] of [[1, 0], [0, 1]]) {
    const to = new Float32Array(from.length);
    for (let y = 0; y < SIZE; y++) for (let x = 0; x < SIZE; x++) for (let i = -reach; i <= reach; i++) {
      const X = x + dx * i, Y = y + dy * i;
      if (X < 0 || Y < 0 || X >= SIZE || Y >= SIZE) continue;
      const w = weights[i + reach] / total, a = (y * SIZE + x) * 3, b = (Y * SIZE + X) * 3;
      for (let k = 0; k < 3; k++) to[a + k] += from[b + k] * w;
    }
    from = to;
  }
  return from;
}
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
    out.set([...sum.map((v) => Math.round(clamp(v) ** (1 / 2.2) * 255)), Math.round(alpha * 255)], (y * size + x) * 4);
  }
  return out;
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

if (isMainThread) {
  const shared = () => new SharedArrayBuffer(SIZE * SIZE * 3 * 4), buffers = { picture: shared(), shine: shared() };
  await Promise.all(Array.from({ length: WORKERS }, (_, first) => new Promise((done, failed) => {
    new Worker(new URL(import.meta.url), { workerData: { first, ...buffers } }).on('error', failed).on('exit', done);
  })));
  const picture = new Float32Array(buffers.picture), shine = new Float32Array(buffers.shine);
  for (const [spread, strength] of [[1.3, 0.35], [4.5, 0.45]]) blur(shine, spread * SCALE).forEach((v, i) => { picture[i] += v * strength; });
  picture.forEach((v, i) => { if (v > 0.6) picture[i] = 0.6 + 0.4 * (1 - exp(-(v - 0.6) / 0.4)); });    // ease the brightest parts towards white

  for (const [name, density] of Object.entries({ mdpi: 1, hdpi: 1.5, xhdpi: 2, xxhdpi: 3, xxxhdpi: 4 })) {
    save(`${RES}drawable-${name}/ic_launcher_foreground.png`, N * density, shot(picture, N, N * density));
    save(`${RES}mipmap-${name}/ic_launcher.png`, 48 * density, shot(picture, VISIBLE, 48 * density, true));    // Android 7, which has no adaptive icons
  }
  save(fileURLToPath(new URL('play-store-icon.png', import.meta.url)), 512, shot(picture, VISIBLE, 512));    // uploaded by hand in the Play Console
} else {
  drawRows(workerData.first, new Float32Array(workerData.picture), new Float32Array(workerData.shine));
}
