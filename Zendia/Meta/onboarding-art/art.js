// What stands in the valley, drawn by hand once: the village on its hill, the ground at your feet, and the light a glass
// ball throws. They're kept as what each point is made of, never as colours, so the space's own colours and the sun do
// the rest.

const TOWN = { width: 2048, height: 1024, across: 0.9, top: 0.25 }, HOUSES = 20;
const NEAR = { width: 4096, height: 512, across: 2.4, low: -0.5, high: -0.2 }, STONE = -0.262, REST = -0.275;

/* The village. One picture says what it's made of (wall, roof, green); the other which way it faces, where the windows
   are, and which house it is, since they wake one at a time. */

function drawTown() {
  const { width, height, across, top } = TOWN, S = width / across, cx = width / 2, cy = top * S;
  const [what, a] = blank(width, height), [how, b] = blank(width, height), chance = dice(11);
  const at = (x, y) => [cx + x * S, cy - y * S];
  const both = (path, material, light, facing, house = 31, pane = 0) => {
    const v = Math.round(clamp01(light) * 255);
    a.fillStyle = `rgb(${material === 'wall' ? v : 0} ${material === 'roof' ? v : 0} ${material === 'leaf' ? v : 0})`;
    b.fillStyle = `rgb(${Math.round((facing * 0.5 + 0.5) * 255)} ${pane * 255} ${house * 8})`;
    for (const c of [a, b]) { c.beginPath(); path(c); c.fill(); }
  };
  const flat = (points) => (c) => points.forEach(([x, y], i) => { const p = at(x, y); i ? c.lineTo(...p) : c.moveTo(...p); });
  const box = (x, y, w, h) => flat([[x, y], [x + w, y], [x + w, y + h], [x, y + h]]);
  const round = (x, y, rx, ry = rx, turn = 0) => (c) => c.ellipse(...at(x, y), rx * S, ry * S, turn, 0, 7);

  // The hill it stands on.
  const crest = [[-0.45, -0.21], [-0.36, -0.175], [-0.27, -0.125], [-0.2, -0.074], [-0.145, -0.04], [-0.08, -0.018], [0, -0.006], [0.07, -0.012], [0.13, -0.034], [0.19, -0.075], [0.26, -0.115], [0.35, -0.168], [0.45, -0.21]];
  const lift = (x) => { for (let i = 1; i < crest.length; i++) if (x <= crest[i][0]) { const [x0, y0] = crest[i - 1], [x1, y1] = crest[i], t = (x - x0) / (x1 - x0), e = t * t * (3 - 2 * t); return y0 + (y1 - y0) * (e * 0.45 + t * 0.55); } return -0.21; };
  const hill = []; for (let x = -0.45; x <= 0.4501; x += 0.004) hill.push([x, lift(x) + 0.0012 * Math.sin(x * 160) + 0.0008 * Math.sin(x * 410)]);
  for (const c of [a, b]) {
    const g = c.createLinearGradient(...at(-0.2, 0), ...at(0.2, 0));
    if (c === a) { const down = c.createLinearGradient(...at(0, 0), ...at(0, -0.17)); down.addColorStop(0, 'rgb(0 0 158)'); down.addColorStop(1, 'rgb(0 0 84)'); c.fillStyle = down; } else { g.addColorStop(0, `rgb(48 0 248)`); g.addColorStop(0.5, 'rgb(128 0 248)'); g.addColorStop(1, 'rgb(208 0 248)'); c.fillStyle = g; }
    c.beginPath(); flat([...hill, [0.45, -0.21], [0.45, -0.3], [-0.45, -0.3], [-0.45, -0.21]])(c); c.fill();
  }
  // Terraces, each with its wall.
  a.lineCap = b.lineCap = 'round';
  for (let k = 0; k < 6; k++) {
    const deep = 0.016 + k * 0.0165, from = -0.13 - k * 0.032 + chance() * 0.03, to = 0.12 + k * 0.03 - chance() * 0.03;
    for (let x = from; x < to; x += 0.003) {
      const y = lift(x * (1 - k * 0.06)) - deep - 0.004 * Math.sin(x * 21 + k * 2);
      both(box(x, y - 0.0021, 0.0032, 0.0016), 'leaf', 0.17, 0); both(box(x, y - 0.0005, 0.0032, 0.0009), 'wall', 0.42 + chance() * 0.14, 0);
    }
  }
  // Olive trees on the slopes, cypresses near the walls.
  const olive = (x, y, r) => { both(round(x + r * 0.1, y - r * 0.55, r * 1.05, r * 0.4), 'leaf', 0.12, 0); both(round(x, y, r, r * 0.82), 'leaf', 0.34, 0); both(round(x - r * 0.3, y + r * 0.2, r * 0.6, r * 0.5), 'leaf', 0.62, -0.7); both(round(x + r * 0.38, y + r * 0.12, r * 0.5, r * 0.44), 'leaf', 0.56, 0.7); };
  const cypress = (x, y, h) => { const w = h * 0.15, side = (s, light) => both((c) => { c.moveTo(...at(x, y + h)); c.bezierCurveTo(...at(x + s * w * 0.7, y + h * 0.75), ...at(x + s * w * 1.5, y + h * 0.3), ...at(x + s * w * 0.75, y)); c.lineTo(...at(x, y)); }, 'leaf', light, s * 0.8); side(-1, 0.5); side(1, 0.42); };
  for (let i = 0; i < 74; i++) { const x = -0.33 + 0.66 * chance(), y = lift(x) - 0.016 - 0.1 * chance() * chance(); if (Math.abs(x - 0.03) > 0.028) olive(x, y, 0.0042 + 0.0032 * chance()); }

  /* A house: a front, a side, a roof with its two slopes, windows, and now and then a chimney. */
  const house = (id, x, y, w, h, o = {}) => {
    const { rise = 0.01, side = 0.3, left = false, windows = [], gable = false, tint = 0.82 + 0.16 * chance(), chimney } = o, deep = w * side, fx = left ? x + deep : x, fw = w - deep, eave = 0.0016;
    // The side goes back a little, so its foot and its eave climb.
    const sx = left ? x : x + fw, far = left ? sx : sx + deep, near = left ? sx + deep : sx;
    both(flat([[near, y], [far, y + 0.0022], [far, y + h + (gable ? 0.0008 : 0.0008)], [near, y + h]]), 'wall', tint * 0.94, left ? -0.94 : 0.94, id);
    both(box(fx, y, fw, h), 'wall', tint, 0, id);
    both(box(fx, y, fw, h * 0.16), 'wall', tint * 0.8, 0, id);
    if (gable) {
      const mid = fx + fw / 2;
      both(flat([[fx, y + h - 0.0002], [fx + fw, y + h - 0.0002], [mid, y + h + rise]]), 'wall', tint, 0, id);
      const back = left ? -deep : deep, edge = left ? fx - eave : fx + fw + eave;
      both(flat([[mid, y + h + rise + 0.0012], [mid + back, y + h + rise + 0.0014], [edge + back, y + h - 0.0002], [edge, y + h - 0.0012]]), 'roof', 0.86, left ? -0.75 : 0.75, id);
      both(flat([[fx - eave, y + h - 0.0012], [mid, y + h + rise + 0.0012], [mid, y + h + rise - 0.0008], [fx - eave + 0.0014, y + h - 0.0024]]), 'roof', 0.7, -0.4, id);
      both(flat([[fx + fw + eave, y + h - 0.0012], [mid, y + h + rise + 0.0012], [mid, y + h + rise - 0.0008], [fx + fw + eave - 0.0014, y + h - 0.0024]]), 'roof', 0.7, 0.4, id);
    } else {
      const ridge = [fx + (left ? -deep * 0.5 : fw * 0.06), fx + fw + (left ? -fw * 0.06 : deep * 0.5)];
      both(flat([[fx - (left ? 0 : eave), y + h - 0.001], [fx + fw + (left ? eave : 0), y + h - 0.001], [ridge[1], y + h + rise], [ridge[0], y + h + rise]]), 'roof', 0.9, 0.1, id);
      both(flat(left ? [[fx, y + h - 0.001], [x - eave, y + h], [ridge[0], y + h + rise]] : [[fx + fw, y + h - 0.001], [x + w + eave, y + h], [ridge[1], y + h + rise]]), 'roof', 0.72, left ? -0.85 : 0.85, id);
      // Rows of tiles.
      for (let t = 1; t < 4; t++) both(box(fx + fw * 0.02 * t, y + h - 0.001 + (rise * t) / 4, fw * (1 - 0.03 * t), 0.0005), 'roof', 0.6, 0.1, id);
    }
    if (chimney !== undefined) { const cx_ = fx + fw * chimney; both(box(cx_, y + h + rise * 0.4, 0.0032, rise * 0.6 + 0.0048), 'wall', tint * 0.9, 0, id); both(box(cx_ - 0.0005, y + h + rise + 0.0046, 0.0042, 0.0011), 'roof', 0.7, 0, id); }
    for (const [u, v, ww = 0.0042, hh = 0.0062] of windows) {
      const wx = fx + u * fw - ww / 2, wy = y + v * h - hh / 2;
      both(box(wx - 0.0008, wy - 0.0008, ww + 0.0016, hh + 0.0016), 'wall', tint * 0.62, 0, id);
      both(box(wx, wy, ww, hh), 'wall', 0.1, 0, id, 1);
      both(box(wx + ww / 2 - 0.0003, wy, 0.0006, hh), 'wall', tint * 0.6, 0, id);
    }
  };
  const door = (id, x, y) => { both((c) => { c.rect(...at(x, y + 0.0072), 0.0046 * S, 0.0072 * S); c.arc(...at(x + 0.0023, y + 0.0072), 0.0023 * S, Math.PI, 0); }, 'leaf', 0.16, 0, id); };

  // Behind: the high street.
  cypress(-0.122, -0.03, 0.05); cypress(0.118, -0.03, 0.044);
  house(9, -0.108, -0.024, 0.036, 0.036, { left: true, rise: 0.009, windows: [[0.28, 0.66], [0.72, 0.66]], chimney: 0.7 });
  house(4, -0.066, -0.012, 0.03, 0.044, { rise: 0.012, gable: true, windows: [[0.5, 0.78], [0.28, 0.42], [0.72, 0.42]] });
  house(12, 0.052, -0.012, 0.034, 0.04, { rise: 0.01, windows: [[0.25, 0.7], [0.68, 0.7]], chimney: 0.18 });
  house(16, 0.084, -0.022, 0.03, 0.034, { rise: 0.011, gable: true, windows: [[0.5, 0.72]] });
  cypress(-0.034, -0.006, 0.06); cypress(0.046, -0.004, 0.05);
  // The church, at the foot of the tower.
  house(2, -0.03, -0.006, 0.038, 0.034, { rise: 0.017, gable: true, side: 0.34, left: true, windows: [[0.5, 0.94, 0.0074, 0.0074]], tint: 0.98 });

  // The clock tower.
  const T = { x: 0.012, y: -0.004, w: 0.032, h: 0.094, side: 0.3 }, front = T.w * (1 - T.side), up = T.y + T.h, id = 0;
  both(box(T.x, T.y, front, T.h), 'wall', 0.97, 0, id); both(flat([[T.x + front, T.y], [T.x + T.w, T.y + 0.003], [T.x + T.w, up + 0.001], [T.x + front, up]]), 'wall', 0.92, 0.94, id);
  for (const y of [0.018, 0.047]) both(box(T.x - 0.0008, T.y + y, front + 0.0008, 0.0014), 'wall', 0.7, 0, id);
  for (let i = 0; i < 46; i++) { const sx = T.x + chance() * (front - 0.004), sy = T.y + chance() * 0.058; both(box(sx, sy, 0.0026 + chance() * 0.0016, 0.0011), 'wall', 0.8 + chance() * 0.1, 0, id); }
  both(box(T.x + front * 0.42, T.y + 0.027, 0.0036, 0.0076), 'wall', 0.1, 0, id, 1); both(box(T.x + front * 0.42, T.y + 0.006, 0.0036, 0.0076), 'wall', 0.1, 0, id, 1);
  // Its bells.
  both(box(T.x - 0.0016, up, front + 0.0016, 0.0024), 'wall', 1, 0, id); both(flat([[T.x + front, up], [T.x + T.w + 0.0016, up + 0.001], [T.x + T.w + 0.0016, up + 0.0034], [T.x + front, up + 0.0024]]), 'wall', 0.9, 0.94, id);
  const loft = up + 0.0024, tall = 0.021;
  both(box(T.x + 0.0008, loft, front - 0.0008, tall), 'wall', 0.95, 0, id); both(box(T.x + front, loft, T.w - front - 0.0008, tall), 'wall', 0.9, 0.94, id);
  const arch = (x, w, facing) => both((c) => { c.moveTo(...at(x, loft + 0.002)); c.lineTo(...at(x, loft + tall * 0.56)); c.arc(...at(x + w / 2, loft + tall * 0.56), (w / 2) * S, Math.PI, 0); c.lineTo(...at(x + w, loft + 0.002)); }, 'wall', 0.1, facing, id, 1);
  arch(T.x + front * 0.27, front * 0.48, 0); arch(T.x + front + 0.0022, T.w - front - 0.0052, 0.94);
  both(box(T.x + front * 0.27, loft + 0.002, front * 0.48, 0.0034), 'wall', 0.85, 0, id);
  both((c) => { const [bx, by] = at(T.x + front * 0.51, loft + tall * 0.6); c.moveTo(bx - 0.0026 * S, by + 0.0062 * S); c.quadraticCurveTo(bx - 0.0018 * S, by, bx, by); c.quadraticCurveTo(bx + 0.0018 * S, by, bx + 0.0026 * S, by + 0.0062 * S); }, 'roof', 0.5, 0, id);
  const tip = [T.x + T.w * 0.47, loft + tall + 0.032], eaves = loft + tall;
  both(flat([[T.x - 0.0022, eaves], [T.x + front, eaves - 0.0004], tip]), 'roof', 0.95, -0.15, id); both(flat([[T.x + front, eaves - 0.0004], [T.x + T.w + 0.0022, eaves + 0.0012], tip]), 'roof', 0.78, 0.85, id);
  both(box(tip[0] - 0.0004, tip[1] - 0.001, 0.0008, 0.009), 'wall', 0.7, 0, id); both(round(tip[0], tip[1] + 0.0088, 0.0012), 'wall', 0.9, 0, id);
  // The clock says what time it is.
  const face = [T.x + front / 2, T.y + 0.0765], r = 0.0098, now = new Date(), hand = (turn, long, wide) => { const [x, y] = at(...face), s = Math.sin(turn), k = -Math.cos(turn), n = wide * S; return (c) => { c.moveTo(x - s * r * 0.18 * S + k * n, y - k * r * 0.18 * S - s * n); c.lineTo(x + s * long * S + k * n * 0.5, y + k * long * S - s * n * 0.5); c.lineTo(x + s * long * S - k * n * 0.5, y + k * long * S + s * n * 0.5); c.lineTo(x - s * r * 0.18 * S - k * n, y - k * r * 0.18 * S + s * n); }; };
  both(round(...face, r + 0.0014), 'wall', 0.55, 0, id); both(round(...face, r), 'wall', 1, 0, id, 1);
  for (let i = 0; i < 12; i++) { const t = (i * Math.PI) / 6, d = r * 0.83; both(round(face[0] + Math.sin(t) * d, face[1] + Math.cos(t) * d, i % 3 ? 0.00045 : 0.0009), 'wall', 0.06, 0, id); }
  both(hand(((now.getHours() % 12) + now.getMinutes() / 60) * (Math.PI / 6), r * 0.52, 0.00095), 'wall', 0.06, 0, id); both(hand(now.getMinutes() * (Math.PI / 30), r * 0.78, 0.0007), 'wall', 0.06, 0, id);

  // In front: houses down the slope, and the way up between them.
  house(7, -0.15, -0.058, 0.034, 0.029, { rise: 0.01, gable: true, windows: [[0.32, 0.52], [0.7, 0.52]] });
  house(14, -0.108, -0.046, 0.032, 0.028, { left: true, rise: 0.009, windows: [[0.3, 0.6], [0.74, 0.6]], chimney: 0.3 }); door(14, -0.082, -0.046);
  house(1, -0.071, -0.038, 0.034, 0.032, { rise: 0.01, windows: [[0.24, 0.66], [0.7, 0.66], [0.7, 0.28, 0.0042, 0.005]], chimney: 0.76 }); door(1, -0.066, -0.038);
  house(10, -0.032, -0.03, 0.026, 0.024, { rise: 0.012, gable: true, left: true, windows: [[0.5, 0.62]] });
  house(5, 0.05, -0.036, 0.036, 0.03, { left: true, rise: 0.009, windows: [[0.24, 0.62], [0.52, 0.62], [0.8, 0.62]] }); door(5, 0.075, -0.036);
  house(13, 0.09, -0.052, 0.03, 0.03, { rise: 0.012, gable: true, windows: [[0.5, 0.86], [0.3, 0.44], [0.7, 0.44]] });
  house(8, 0.124, -0.066, 0.034, 0.026, { rise: 0.009, windows: [[0.28, 0.58], [0.72, 0.58]], chimney: 0.52 });
  house(11, -0.122, -0.08, 0.034, 0.027, { rise: 0.009, windows: [[0.3, 0.58], [0.7, 0.58]], chimney: 0.2 });
  house(3, -0.076, -0.07, 0.034, 0.028, { left: true, rise: 0.012, gable: true, windows: [[0.5, 0.9], [0.32, 0.46], [0.68, 0.46]] });
  house(15, 0.052, -0.068, 0.032, 0.026, { rise: 0.009, windows: [[0.3, 0.6], [0.72, 0.6]] });
  house(6, -0.184, -0.098, 0.03, 0.024, { left: true, rise: 0.008, windows: [[0.5, 0.56]], chimney: 0.6 });
  house(17, 0.158, -0.092, 0.03, 0.024, { rise: 0.01, gable: true, windows: [[0.5, 0.6]] });
  cypress(-0.162, -0.06, 0.036); cypress(0.166, -0.064, 0.034); cypress(-0.04, -0.066, 0.034); cypress(0.092, -0.07, 0.03); cypress(-0.2, -0.1, 0.03);
  // Ninety-one steps.
  const way = [[0.022, -0.006], [0.036, -0.02], [0.01, -0.036], [0.038, -0.054], [0.0, -0.074], [0.044, -0.098], [-0.012, -0.126], [0.03, -0.16], [0.0, -0.2]];
  for (let i = 1, n = 0; i < way.length; i++) { const [x0, y0] = way[i - 1], [x1, y1] = way[i], many = 9 + i * 2; for (let k = 0; k < many; k++, n++) { const t = k / many, w = 0.006 + 0.0009 * i, x = x0 + (x1 - x0) * t, y = y0 + (y1 - y0) * t; both(box(x - w / 2, y - 0.0012, w, 0.0011), 'wall', 0.3, 0); both(box(x - w / 2, y, w, 0.0013), 'wall', 0.92, 0); } }
  for (const [x, y, r_] of [[-0.02, -0.052, 0.006], [0.066, -0.079, 0.0065], [-0.048, -0.088, 0.007], [0.026, -0.078, 0.005], [-0.094, -0.094, 0.0068], [0.114, -0.086, 0.006], [0.0, -0.104, 0.006], [0.07, -0.114, 0.0075], [-0.06, -0.12, 0.0075], [0.128, -0.12, 0.007], [-0.142, -0.116, 0.007]]) olive(x, y, r_);
  return [what, how];
}

/* The ground at your feet: turf, a path, a fence, stones and grass against the light. It repeats, a good way off. */

const TAU = Math.PI * 2;
// Its top line, from the space's own measure.
const brow = (u) => { const t = (u / NEAR.across) * TAU; return -0.279 + 0.0125 * Math.sin(t + 2.75) + 0.0075 * Math.sin(2 * t + 0.6) + 0.0022 * Math.sin(5 * t + 1.4); };
function drawNear() {
  const { width, height, across, low, high } = NEAR, S = width / across, [canvas, c] = blank(width, height), chance = dice(5);
  const X = (u) => (((u + 0.9) % across) + across) % across * S, Y = (y) => (high - y) * S;
  const ink = (grass, stone, bloom = 0) => `rgb(${Math.round(clamp01(grass) * 255)} ${Math.round(clamp01(stone) * 255)} ${Math.round(clamp01(bloom) * 255)})`;
  // Drawn again on the far side where it runs over the edge.
  const twice = (u, run) => { const x = X(u); for (const by of [0, -width, width]) { if (x + by < -260 || x + by > width + 260) continue; c.save(); c.translate(x + by, 0); run(); c.restore(); } };
  const blade = (u, y, tall, lean, wide, light, stone = 0) => twice(u, () => { const y0 = Y(y), h = tall * S, x1 = lean * h; c.fillStyle = ink(light, stone); c.beginPath(); c.moveTo(-wide, y0 + 3); c.quadraticCurveTo(x1 * 0.2 - wide * 0.7, y0 - h * 0.55, x1, y0 - h); c.quadraticCurveTo(x1 * 0.3 + wide * 0.8, y0 - h * 0.5, wide, y0 + 3); c.fill(); });

  const turf = c.createLinearGradient(0, Y(-0.25), 0, height); turf.addColorStop(0, ink(0.6, 0)); turf.addColorStop(0.3, ink(0.4, 0)); turf.addColorStop(1, ink(0.16, 0));
  c.fillStyle = turf; c.beginPath(); c.moveTo(0, height); for (let x = 0; x <= width; x += 8) c.lineTo(x, Y(brow(x / S - 0.9))); c.lineTo(width, height); c.fill();
  // Turf: short strokes, longer the nearer they are.
  for (let row = 0; row < 26; row++) { const f = row / 25, deep = 0.004 + 0.225 * f ** 1.35, many = Math.round(620 - 330 * f); for (let i = 0; i < many; i++) { const u = chance() * across - 0.9, y = brow(u) - deep + (chance() - 0.5) * 0.012, patch = 0.5 + 0.5 * Math.sin((u / across) * TAU * 7 + f * 9) * Math.sin((u / across) * TAU * 3 + 2 - f * 5); blade(u, y, (0.0048 + 0.017 * f) * (0.7 + 0.6 * chance()), (chance() - 0.5) * 0.9, 1.1 + 2.1 * f, clamp01((0.68 - 0.46 * f) * (0.6 + 0.62 * chance()) * (0.72 + 0.4 * patch))); } }
  // The path, wide at your feet and narrow at the brow.
  const line = [[0.5, -0.5, 0.075], [0.36, -0.43, 0.052], [0.42, -0.372, 0.034], [0.56, -0.332, 0.021], [0.545, -0.303, 0.0125], [0.49, -0.281, 0.0085]];
  const along = (t) => { const f = t * (line.length - 1), i = Math.min(line.length - 2, Math.floor(f)), k = f - i, p = [line[Math.max(0, i - 1)], line[i], line[i + 1], line[Math.min(line.length - 1, i + 2)]]; return [0, 1, 2].map((n) => 0.5 * (2 * p[1][n] + (p[2][n] - p[0][n]) * k + (2 * p[0][n] - 5 * p[1][n] + 4 * p[2][n] - p[3][n]) * k * k + (3 * p[1][n] - p[0][n] - 3 * p[2][n] + p[3][n]) * k ** 3)); };
  twice(0, () => { const edge = [[], []]; for (let t = 0; t <= 1.0001; t += 0.01) { const [u, y, w] = along(t); edge[0].push([(u - w / 2) * S, Y(y)]); edge[1].unshift([(u + w / 2) * S, Y(y)]); } const g = c.createLinearGradient(0, Y(-0.27), 0, height); g.addColorStop(0, ink(0, 0.86)); g.addColorStop(0.45, ink(0, 0.6)); g.addColorStop(1, ink(0, 0.3)); c.fillStyle = g; c.beginPath(); [...edge[0], ...edge[1]].forEach(([x, y], i) => (i ? c.lineTo(x, y) : c.moveTo(x, y))); c.fill(); });
  for (let i = 0; i < 420; i++) { const t = chance(), [u, y, w] = along(t), k = 1 - t; twice(0, () => { c.fillStyle = ink(0, (0.42 + 0.5 * t) * (0.5 + 0.75 * chance())); c.beginPath(); c.ellipse((u + (chance() - 0.5) * w * 0.86) * S, Y(y), 1.5 + 7 * k * chance(), 0.8 + 2.2 * k * chance(), 0, 0, 7); c.fill(); }); }
  for (let i = 0; i < 300; i++) { const t = chance(), [u, y, w] = along(t), s = chance() < 0.5 ? -1 : 1, k = 1 - t; blade(u + (s * w) / 2 + (chance() - 0.5) * 0.004, y - 0.002, (0.006 + 0.02 * k) * (0.6 + 0.6 * chance()), -s * 0.4 + (chance() - 0.5) * 0.7, 1 + 2 * k, (0.2 + 0.42 * t) * (0.6 + 0.6 * chance())); }

  // Where a thing meets the ground it's darkest, and that fades.
  const shadow = (x, y, rx, ry) => { c.save(); c.translate(x, y); c.scale(1, ry / rx); const g = c.createRadialGradient(0, 0, rx * 0.35, 0, 0, rx); g.addColorStop(0, 'rgb(6 6 0 / .92)'); g.addColorStop(0.6, 'rgb(6 6 0 / .5)'); g.addColorStop(1, 'rgb(6 6 0 / 0)'); c.fillStyle = g; c.beginPath(); c.arc(0, 0, rx, 0, 7); c.fill(); c.restore(); };
  // Stones: a top that takes the light, a face that doesn't.
  const stone = (u, y, w, h, seed) => twice(u, () => {
    const r = dice(seed), W = w * S, H = h * S, y0 = Y(y), top = [], n = 9;
    for (let i = 0; i <= n; i++) { const t = i / n; top.push([-W / 2 + W * t, y0 - H * (0.62 + 0.38 * Math.sin(Math.PI * (0.12 + 0.76 * t))) * (0.93 + 0.12 * r())]); }
    shadow(0, y0 + H * 0.04, W * 0.66, H * 0.42);
    const g = c.createLinearGradient(0, y0 - H, 0, y0); g.addColorStop(0, ink(0, 0.52)); g.addColorStop(1, ink(0, 0.2)); c.fillStyle = g;
    c.beginPath(); c.moveTo(-W * 0.5, y0); top.forEach((p) => c.lineTo(...p)); c.lineTo(W * 0.5, y0); c.quadraticCurveTo(0, y0 + H * 0.16, -W * 0.5, y0); c.fill();
    c.fillStyle = ink(0, 0.96); c.beginPath(); top.forEach((p, i) => (i ? c.lineTo(...p) : c.moveTo(...p))); for (let i = n; i >= 0; i--) c.lineTo(top[i][0] * 0.94 + W * 0.012, top[i][1] + H * (0.13 + 0.07 * r())); c.fill();
    for (let i = 0; i < 5; i++) { c.strokeStyle = ink(0, 0.14 + 0.16 * r()); c.lineWidth = 1 + 1.6 * r(); c.beginPath(); const x = (r() - 0.5) * W * 0.8, y1 = y0 - H * (0.2 + 0.4 * r()); c.moveTo(x, y1); c.lineTo(x + (r() - 0.5) * W * 0.2, y1 + H * 0.2); c.stroke(); }
  });
  // The flat one, where the drop rests. Its top lies at STONE.
  twice(0, () => {
    const W = 0.31 * S, y0 = Y(STONE), r = dice(3), rim = [], deep = 0.036 * S, thick = 0.025 * S;
    for (let i = 0; i < 34; i++) { const t = (i / 34) * TAU; rim.push([Math.cos(t) * (W / 2) * (0.95 + 0.07 * r()) + 0.006 * S * Math.sin(3 * t), Math.sin(t) * deep * (0.93 + 0.12 * r()) + deep * 0.62]); }
    const slab = (dy, fill) => { c.fillStyle = fill; c.beginPath(); rim.forEach(([x, y], i) => (i ? c.lineTo(x, y0 + y + dy) : c.moveTo(x, y0 + y + dy))); c.closePath(); c.fill(); };
    shadow(0, y0 + thick + deep * 0.8, W * 0.62, deep * 1.7);
    for (let d = thick; d > 0; d -= 1) slab(d, ink(0, 0.2 + 0.22 * (1 - d / thick)));
    const g = c.createLinearGradient(0, y0 - deep, 0, y0 + deep * 1.6); g.addColorStop(0, ink(0, 0.98)); g.addColorStop(1, ink(0, 0.62)); slab(0, g);
    c.save(); c.beginPath(); rim.forEach(([x, y], i) => (i ? c.lineTo(x, y0 + y) : c.moveTo(x, y0 + y))); c.closePath(); c.clip();
    for (let i = 0; i < 150; i++) { c.fillStyle = ink(0, 0.5 + 0.44 * r()); c.globalAlpha = 0.34; c.beginPath(); c.ellipse((r() - 0.5) * W, y0 + deep * (0.62 + (r() - 0.5) * 1.9), 3 + 26 * r() ** 2, 1 + 4 * r() ** 2, 0, 0, 7); c.fill(); } c.globalAlpha = 1;
    c.strokeStyle = ink(0, 0.4); c.lineWidth = 1.6; c.beginPath(); c.moveTo(-W * 0.37, y0 + deep * 0.3); c.lineTo(-W * 0.25, y0 + deep * 0.75); c.lineTo(-W * 0.27, y0 + deep * 1.2); c.lineTo(-W * 0.18, y0 + deep * 1.6); c.stroke(); c.restore();
  });
  for (const [u, y, w, h, s] of [[-0.19, -0.292, 0.05, 0.026, 21], [-0.235, -0.3, 0.028, 0.014, 22], [0.205, -0.296, 0.03, 0.015, 23], [0.31, -0.405, 0.06, 0.03, 24], [0.66, -0.36, 0.044, 0.022, 25], [1.36, -0.284, 0.085, 0.042, 26], [1.43, -0.293, 0.045, 0.021, 27], [1.02, -0.41, 0.07, 0.034, 28], [-0.62, -0.38, 0.075, 0.036, 29], [-0.55, -0.395, 0.035, 0.016, 30], [1.2, -0.46, 0.05, 0.02, 31]]) { stone(u, y, w, h, s); for (let i = 0; i < 26; i++) blade(u + (chance() - 0.5) * w * 1.1, y - 0.004 - 0.004 * chance(), h * (0.18 + 0.42 * chance() ** 2), (chance() - 0.5) * 0.9, 1.2, 0.3 + 0.35 * chance()); }

  // A fence along the brow, a little tired of standing.
  const posts = []; for (let i = 0; i < 9; i++) posts.push([0.62 + i * 0.074 + 0.007 * Math.sin(i * 5), 0.036 + 0.004 * Math.sin(i * 3.1), 0.05 * Math.sin(i * 2.3)]);
  const head = ([u, h, lean], f) => [(u + lean * h * f) * S, Y(brow(u) + h * f)];
  twice(0, () => {
    posts.forEach((p, i) => { if (i === 5) return; const next = posts[i + 1]; if (next && i !== 4) for (const f of [0.82, 0.45]) { const [x0, y0] = head(p, f), [x1, y1] = head(next, f); c.strokeStyle = ink(0.12, 0.16); c.lineWidth = 3.4; c.beginPath(); c.moveTo(x0, y0); c.quadraticCurveTo((x0 + x1) / 2, (y0 + y1) / 2 + 4 + 3 * (i % 3), x1, y1); c.stroke(); c.strokeStyle = ink(0.1, 0.62); c.lineWidth = 1.1; c.beginPath(); c.moveTo(x0, y0 - 1.6); c.quadraticCurveTo((x0 + x1) / 2, (y0 + y1) / 2 + 2.4 + 3 * (i % 3), x1, y1 - 1.6); c.stroke(); } });
    for (const p of posts) { const [x0, y0] = head(p, 0), [x1, y1] = head(p, 1); c.strokeStyle = ink(0.1, 0.13); c.lineWidth = 7; c.lineCap = 'butt'; c.beginPath(); c.moveTo(x0, y0 + 6); c.lineTo(x1, y1); c.stroke(); c.strokeStyle = ink(0.08, 0.7); c.lineWidth = 1.6; c.beginPath(); c.moveTo(x0 - 2.7, y0 + 2); c.lineTo(x1 - 2.7, y1); c.moveTo(x1 - 3, y1 + 0.6); c.lineTo(x1 + 3, y1 + 0.6); c.stroke(); }
  });

  // Grass on the brow, against the light. It keeps off the stone and the path.
  for (let i = 0; i < 2300; i++) {
    const u = chance() * across - 0.9, busy = 0.5 + 0.5 * Math.sin((u / across) * TAU * 4 + 1) * Math.sin((u / across) * TAU * 9 + 2), open = Math.min(1, Math.abs(u) / 0.2) ** 3 * Math.min(1, Math.abs(u - 0.49) / 0.04);
    if (Math.abs(u) < 0.15 || open < 0.2) continue;
    blade(u, brow(u) - 0.002 - 0.006 * chance(), (0.006 + 0.022 * busy * chance() ** 1.5) * (0.35 + 0.65 * open), 0.18 + (chance() - 0.5) * 0.9, 0.9 + 1 * chance(), 0.5 + 0.5 * chance());
  }
  for (let i = 0; i < 260; i++) { const u = (chance() < 0.5 ? -1 : 1) * (0.115 + 0.05 * chance()), y = STONE - 0.044 - 0.016 * chance(); blade(u, y, 0.008 + 0.014 * chance(), Math.sign(u) * 0.3 + (chance() - 0.5) * 0.7, 1.2, 0.3 + 0.4 * chance()); }
  // Seed heads and small flowers, in company, taller than the rest.
  const stalk = (u, y, tall, lean, kind, big = 1) => twice(u, () => {
    const h = tall * S, x1 = lean * h, y0 = Y(y), y1 = y0 - h, tilt = Math.atan2(x1 * 1.4, h);
    c.strokeStyle = ink(0.62, 0.06); c.lineWidth = 2.1 * big; c.lineCap = 'round'; c.beginPath(); c.moveTo(0, y0); c.quadraticCurveTo(x1 * 0.12, y0 - h * 0.6, x1, y1); c.stroke();
    c.translate(x1, y1); c.rotate(tilt);
    if (kind) { c.fillStyle = ink(0.02, 0.05, 0.93); for (let k = 0; k < 5; k++) { c.rotate(TAU / 5); c.beginPath(); c.ellipse(0, -3.5 * big, 2.3 * big, 3.3 * big, 0, 0, 7); c.fill(); } c.fillStyle = ink(0.1, 0.72); c.beginPath(); c.arc(0, 0, 1.5 * big, 0, 7); c.fill(); }
    else { c.fillStyle = ink(0.78, 0.16); c.beginPath(); c.ellipse(0, 9, 2.4, 13, 0, 0, 7); c.fill(); c.fillStyle = ink(0.95, 0.05); for (let k = 0; k < 8; k++) { c.beginPath(); c.ellipse(k % 2 ? 2.6 : -2.6, -1 + k * 2.9, 1.7, 3.8, k % 2 ? 0.5 : -0.5, 0, 7); c.fill(); } c.strokeStyle = ink(0.8, 0.1); c.lineWidth = 0.9; for (const k of [-1, 0, 1]) { c.beginPath(); c.moveTo(k, -2); c.lineTo(k * 3.4, -13); c.stroke(); } }
  });
  for (const [mid, wide, many, kind] of [[-0.66, 0.16, 15, 0], [-0.47, 0.07, 6, 1], [0.27, 0.05, 5, 1], [0.33, 0.09, 8, 0], [0.88, 0.12, 9, 0], [1.24, 0.1, 9, 0], [1.13, 0.06, 6, 1]]) for (let i = 0; i < many; i++) { const u = mid + (chance() + chance() - 1) * wide; if (Math.abs(u) > 0.18 && Math.abs(u - 0.49) > 0.03) stalk(u, brow(u) - 0.004, (kind ? 0.02 : 0.03) + 0.022 * chance(), 0.1 + (chance() - 0.5) * 0.36, kind); }
  for (const [mid, deep, wide, many] of [[-0.74, 0.05, 0.1, 9], [-0.44, 0.1, 0.12, 13], [-0.28, 0.17, 0.09, 8], [0.24, 0.06, 0.06, 6], [0.27, 0.16, 0.08, 7], [0.82, 0.05, 0.12, 9], [0.76, 0.14, 0.1, 9], [1.22, 0.09, 0.12, 11], [1.06, 0.18, 0.08, 6]]) for (let i = 0; i < many; i++) { const u = mid + (chance() + chance() - 1) * wide, f = deep + (chance() - 0.5) * 0.045; stalk(u, brow(u) - f, 0.012 + 0.07 * f, (chance() - 0.5) * 0.5, 1, 0.72 + 3.4 * f); }

  // How high the brow is at each place, and how much stands on it: that's what throws the long shadows.
  const data = c.getImageData(0, 0, width, Math.ceil(Y(-0.32))).data, tall = new Float32Array(width * 2);
  for (let x = 0; x < width; x++) {
    let y = 0; while (y < Y(-0.32) - 1 && data[(y * width + x) * 4 + 3] < 128) y++;
    const u = x / S - 0.9, own = brow(u); tall[x * 2] = own; tall[x * 2 + 1] = Math.max(0, high - y / S - own);
  }
  return [canvas, tall];
}

/* A clump of grass right by your eye, for the two lower corners of the first moments. */

function drawClose() {
  const [canvas, c] = blank(1024, 768), chance = dice(17), light = (v) => `rgb(${Math.round(v * 255)} 0 0)`;
  const leaf = (x, tall, lean, wide, shine) => {
    const y1 = 768 - tall, x1 = x + lean, side = (s) => { c.beginPath(); c.moveTo(x - wide * (s ? 0.05 : 1), 790); c.bezierCurveTo(x - wide * 0.7 * (s ? 0 : 1) + lean * 0.05, 768 - tall * 0.5, x + lean * 0.35 - wide * 0.5 * (s ? 0 : 1), y1 + tall * 0.08, x1, y1 + Math.abs(lean) * 0.18); c.bezierCurveTo(x + lean * 0.42 + wide * 0.5, y1 + tall * 0.16, x + wide * 0.9 + lean * 0.1, 768 - tall * 0.45, x + wide, 790); c.fill(); };
    c.fillStyle = light(0.02); side(0); c.fillStyle = light(shine); side(1);
  };
  for (let i = 0; i < 46; i++) { const x = 560 * chance() ** 1.7 - 30, k = 1 - x / 620; leaf(x, (150 + 400 * k) * (0.55 + 0.55 * chance()), 40 + 210 * chance() * (0.4 + k) - 60 * chance(), 6 + 9 * chance(), 0.12 + 0.5 * chance()); }
  for (let i = 0; i < 7; i++) {
    const x = 40 + 300 * chance(), tall = 380 + 230 * chance() - x * 0.35, x1 = x + 60 + 130 * chance(), y1 = 768 - tall; c.strokeStyle = light(0.1); c.lineWidth = 5; c.beginPath(); c.moveTo(x, 780); c.quadraticCurveTo(x + 6, 768 - tall * 0.6, x1, y1); c.stroke();
    for (let k = 0; k < 10; k++) { const f = k / 9; c.fillStyle = light(k % 2 ? 0.62 : 0.2); c.beginPath(); c.ellipse(x1 - (x1 - x) * 0.3 * f + (k % 2 ? 8 : -8), y1 + f * 78, 6, 15, k % 2 ? 0.75 : -0.15, 0, 7); c.fill(); }
  }
  return canvas;
}

/* The light a glass ball throws on the ground: rays from a low sun, bent on the way in and out, counted where they land.
   Each colour bends its own amount. */

const CAUSTIC = { side: 256, x: 1.9, from: -0.7, to: 4.6 };
function traceGlass() {
  const { side, x: wide, from, to } = CAUSTIC, out = new Float32Array(side * side * 4), many = 520, low = (27 * Math.PI) / 180, go = [0, Math.cos(low), -Math.sin(low)], up = [0, Math.sin(low), Math.cos(low)];
  const cell = ((2 * wide) / side) * ((to - from) / side), share = ((2 / many) ** 2) / go[2] / cell;
  const bend = (d, n, ratio) => { const k = d[0] * n[0] + d[1] * n[1] + d[2] * n[2], in_ = 1 - ratio * ratio * (1 - k * k); if (in_ < 0) return null; const f = ratio * k + Math.sqrt(in_); return d.map((v, i) => ratio * v - f * n[i]); };
  const chance = dice(2);
  // Straight light, where the ball isn't in the way.
  for (let j = 0; j < side; j++) for (let i = 0; i < side; i++) { const gx = -wide + ((i + 0.5) / side) * 2 * wide, gy = from + ((j + 0.5) / side) * (to - from), rel = [gx, gy, -1], along = rel[1] * go[1] + rel[2] * go[2], off = Math.hypot(rel[0], rel[1] - along * go[1], rel[2] - along * go[2]); const open = Math.max(0, Math.min(1, (off - 0.94) / 0.12)); for (let c = 0; c < 3; c++) out[(j * side + i) * 4 + c] = open; }
  for (const [c, n] of [[0, 1.485], [1, 1.5], [2, 1.518]]) for (let j = 0; j < many; j++) for (let i = 0; i < many; i++) {
    const u = -1 + ((i + chance()) / many) * 2, v = -1 + ((j + chance()) / many) * 2, r2 = u * u + v * v; if (r2 >= 0.985) continue;
    const back = Math.sqrt(1 - r2), p = [u, v * up[1] - back * go[1], v * up[2] - back * go[2]], inside = bend(go, p, 1 / n); if (!inside) continue;
    const t = -2 * (p[0] * inside[0] + p[1] * inside[1] + p[2] * inside[2]), q = p.map((w, k) => w + t * inside[k]), leaves = bend(inside, q.map((w) => -w), n); if (!leaves || leaves[2] > -0.02) continue;
    const s = (-1 - q[2]) / leaves[2]; if (s < 0) continue;
    const gx = q[0] + s * leaves[0], gy = q[1] + s * leaves[1], a = Math.floor(((gx + wide) / (2 * wide)) * side), b = Math.floor(((gy - from) / (to - from)) * side);
    if (a >= 0 && a < side && b >= 0 && b < side) out[(b * side + a) * 4 + c] += -share * 0.9;
  }
  const bytes = new Uint8Array(side * side * 4);
  for (let i = 0; i < bytes.length; i++) bytes[i] = i % 4 === 3 ? 255 : Math.round(255 * Math.sqrt(Math.min(1, out[i] / 9)));
  return bytes;
}

const clamp01 = (v) => Math.max(0, Math.min(1, v));
function blank(width, height) { const canvas = document.createElement('canvas'); canvas.width = width; canvas.height = height; return [canvas, canvas.getContext('2d', { willReadFrequently: true })]; }
// The same numbers every time, so it's always the same valley.
function dice(seed) { let s = seed * 7919 + 1; return () => { s = (s + 0x6d2b79f5) | 0; let t = Math.imul(s ^ (s >>> 15), 1 | s); t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t; return ((t ^ (t >>> 14)) >>> 0) / 4294967296; }; }

let kept = null;
function makeArt(gl) {
  if (kept) return kept;
  const [what, how] = drawTown(), [near, tall] = drawNear();
  return (kept = { land: surveyLand(gl), what, how, near, tall, glass: traceGlass(), close: drawClose() });
}
// Puts them on a graphics card, once for each canvas that draws the valley.
function loadArt(gl, art) {
  const put = (fill, repeat, small = true) => { const t = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, t); fill(); if (small) gl.generateMipmap(gl.TEXTURE_2D); gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, small ? gl.LINEAR_MIPMAP_LINEAR : gl.LINEAR); gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, repeat); gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE); return t; };
  const picture = (canvas) => () => { gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, true); gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, true); gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, canvas); gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false); gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false); };
  return {
    land: put(() => gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, LAND.width, LAND.height, 0, gl.RGBA, gl.UNSIGNED_BYTE, art.land), gl.MIRRORED_REPEAT),
    what: put(picture(art.what), gl.CLAMP_TO_EDGE), how: put(picture(art.how), gl.CLAMP_TO_EDGE), near: put(picture(art.near), gl.REPEAT), close: put(picture(art.close), gl.CLAMP_TO_EDGE),
    tall: put(() => gl.texImage2D(gl.TEXTURE_2D, 0, gl.RG16F, NEAR.width, 1, 0, gl.RG, gl.FLOAT, art.tall), gl.REPEAT, false),
    glass: put(() => gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, CAUSTIC.side, CAUSTIC.side, 0, gl.RGBA, gl.UNSIGNED_BYTE, art.glass), gl.CLAMP_TO_EDGE),
  };
}
