// The mountains, as real ground: a range is built from eroded noise and seen once from the valley. What's kept is which
// way each point faces and how far off it is, so the sun can light it from wherever it hangs.

const LAND = { width: 2048, height: 454, x: 1.45, low: -0.2, high: 0.32 };
const LAND_FRAGMENT = `#version 300 es
precision highp float;
uniform vec2 res, from;
uniform vec3 view;
out vec4 shown;
float hash(vec2 p) { vec3 q = fract(vec3(p.xyx) * .1031); q += dot(q, q.yzx + 33.33); return fract((q.x + q.y) * q.z); }
vec3 bumps(vec2 x) {
  vec2 i = floor(x), f = fract(x), u = f * f * f * (f * (f * 6. - 15.) + 10.), du = 30. * f * f * (f * (f - 2.) + 1.);
  float a = hash(i), b = hash(i + vec2(1, 0)), c = hash(i + vec2(0, 1)), d = hash(i + vec2(1, 1));
  return vec3(a + (b - a) * u.x + (c - a) * u.y + (a - b - c + d) * u.x * u.y, du * (vec2(b - a, c - a) + (a - b - c + d) * u.yx));
}
const mat2 turn = mat2(.8, -.6, .6, .8);
// Steep ground gathers less of the finer noise, as rain leaves it.
float ground(vec2 at, int fine) {
  vec2 p = at * .19 + vec2(19.2, 5.8), slope = vec2(0.);
  float sum = 0., share = 1.;
  for (int i = 0; i < fine; i++) { vec3 n = bumps(p); slope += n.yz * .9; sum += share * n.x / (1. + dot(slope, slope)); share *= .47; p = turn * p * 2.03; }
  // Open in the middle, where the sun hangs; closed at both sides.
  float across = at.x / at.y;
  return sum * mix(1.5, 4.4, smoothstep(.05, .95, abs(across))) * smoothstep(2., 13., at.y) * mix(1., 1.35, smoothstep(16., 32., at.y)) - .6;
}
void main() {
  vec2 p = vec2((gl_FragCoord.x + from.x) / res.x * 2. - 1., gl_FragCoord.y / res.y);
  vec4 all = vec4(0.);
  for (int s = 0; s < 4; s++) {
    vec2 o = (vec2(s & 1, s >> 1) - .5) * .5;
    vec2 q = vec2(p.x + o.x * 2. / res.x, p.y + o.y / res.y) * vec2(view.x, view.z - view.y) + vec2(0., view.y);
    vec3 eye = vec3(0., .55, 0.), way = normalize(vec3(q.x, q.y + .075, 1.));
    float t = 3.4, was = 3.4, gap = 0.; bool hit = false;
    for (int i = 0; i < 190; i++) {
      vec3 at = eye + way * t;
      gap = at.y - ground(at.xz, 7);
      if (gap < .0012 * t) { hit = true; break; }
      if (t > 46. || at.y > 6.) break;
      was = t; t += max(.34 * gap, .012 * t * .5);
    }
    if (!hit) continue;
    for (int i = 0; i < 7; i++) { float m = .5 * (was + t); vec3 at = eye + way * m; if (at.y < ground(at.xz, 8)) t = m; else was = m; }
    vec2 at = (eye + way * t).xz; float e = .0016 * t;
    vec3 n = normalize(vec3(ground(at - vec2(e, 0), 9) - ground(at + vec2(e, 0), 9), 2. * e, ground(at - vec2(0, e), 9) - ground(at + vec2(0, e), 9)));
    all += vec4(n.x * .5 + .5, n.y, clamp((t - 3.4) / 34., 0., 1.), 1.);
  }
  shown = vec4(all.rgb / max(all.a, 1.), all.a / 4.);
}`;
// In strips, so no graphics card is held up for long.
function surveyLand(gl) {
  const { width, height, x, low, high } = LAND, out = new Uint8Array(width * height * 4), strip = 256, part = new Uint8Array(strip * height * 4);
  const texture = gl.createTexture(), frame = gl.createFramebuffer();
  gl.bindTexture(gl.TEXTURE_2D, texture); gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, strip, height);
  gl.bindFramebuffer(gl.FRAMEBUFFER, frame); gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, texture, 0);
  const paint = makePainter(gl, LAND_FRAGMENT);
  for (let from = 0; from < width; from += strip) {
    paint(strip, height, { res: [width, height], from: [from, 0], view: [x, low, high] });
    gl.readPixels(0, 0, strip, height, gl.RGBA, gl.UNSIGNED_BYTE, part);
    for (let y = 0; y < height; y++) out.set(part.subarray(y * strip * 4, (y + 1) * strip * 4), (y * width + from) * 4);
  }
  gl.bindFramebuffer(gl.FRAMEBUFFER, null); gl.deleteFramebuffer(frame); gl.deleteTexture(texture);
  return out;
}
