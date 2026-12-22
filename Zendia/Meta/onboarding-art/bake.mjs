// Draws the onboarding's valley once and keeps it as pictures for the app (UI/Freya/src/ui/onboarding/assets).
//
//   node bake.mjs [chrome binary]
//
// art.js and land.js hold the drawings. What they make is never colours: each picture says what a point is made of or
// which way it faces, and the app's shader (ui/onboarding/scene.rs) lights it. Rows are kept top first.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url)), out = path.join(here, '../../UI/Freya/src/ui/onboarding/assets');
const chrome = process.argv[2] ?? 'google-chrome-stable', port = 9377, wait = (ms) => new Promise((done) => setTimeout(done, ms));
const profile = process.env.BAKE_PROFILE ?? fs.mkdtempSync(path.join(os.tmpdir(), 'onboarding-art-'));
const env = { ...process.env };
delete env.WAYLAND_DISPLAY; delete env.DISPLAY;
const browser = spawn(chrome, ['--headless=new', '--no-first-run', '--ignore-gpu-blocklist', '--enable-gpu', '--use-angle=vulkan', '--enable-features=Vulkan', `--user-data-dir=${profile}`, `--remote-debugging-port=${port}`, 'about:blank'], { env, stdio: 'ignore' });
let page;
for (let i = 0; i < 80 && !page; i++) { try { page = (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find((each) => each.type === 'page'); } catch { /* not up yet */ } if (!page) await wait(200); }
const socket = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((done) => { socket.onopen = done; });
let last = 0;
const asked = new Map();
socket.onmessage = (event) => { const message = JSON.parse(event.data); if (message.id) { asked.get(message.id)(message); asked.delete(message.id); } };
const run = async (expression) => {
  const { result } = await new Promise((done) => { asked.set(++last, done); socket.send(JSON.stringify({ id: last, method: 'Runtime.evaluate', params: { expression, awaitPromise: true, returnByValue: true } })); });
  if (result.exceptionDetails) throw new Error(result.exceptionDetails.exception?.description ?? result.exceptionDetails.text);
  return result.result.value;
};
await run(['painter.js', 'land.js', 'art.js'].map((name) => fs.readFileSync(path.join(here, name), 'utf8')).join('\n') + `
globalThis.bake = (() => {
  const gl = document.createElement('canvas').getContext('webgl2'), art = makeArt(gl);
  const sheet = (bytes, width, height, flip) => {
    const canvas = document.createElement('canvas'); canvas.width = width; canvas.height = height;
    const image = new ImageData(width, height);
    for (let y = 0; y < height; y++) image.data.set(bytes.subarray((flip ? height - 1 - y : y) * width * 4, ((flip ? height - 1 - y : y) + 1) * width * 4), y * width * 4);
    canvas.getContext('2d').putImageData(image, 0, 0);
    return canvas;
  };
  const pictures = { mountains: sheet(art.land, LAND.width, LAND.height, true), village: art.what, village_faces: art.how, ground: art.near, grass: art.close, caustic: sheet(art.glass, CAUSTIC.side, CAUSTIC.side, true) };
  return { pictures: Object.fromEntries(Object.entries(pictures).map(([name, canvas]) => [name, canvas.toDataURL('image/png').split(',')[1]])), tall: Array.from(art.tall) };
})(); 0`);
fs.mkdirSync(out, { recursive: true });
for (const name of ['mountains', 'village', 'village_faces', 'ground', 'grass', 'caustic']) {
  const file = path.join(out, `${name}.png`);
  fs.writeFileSync(file, Buffer.from(await run(`bake.pictures.${name}`), 'base64'));
  console.log(file, fs.statSync(file).size);
}
// The outline of the ground: for each column, the turf's edge and how high what stands on it reaches.
const tall = Float32Array.from(await run('bake.tall'));
fs.writeFileSync(path.join(out, 'outline.f32'), Buffer.from(tall.buffer));
console.log('outline', tall.length);
socket.close(); browser.kill();
